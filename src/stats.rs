//! CPU usage per core and per process, measured between two samples of /proc,
//! and memory use.

use crate::process;
use crate::topology::format_list;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use std::{fs, io};

/// Flag the kernel sets on its own threads, which are not apps.
const PF_KTHREAD: u64 = 0x0020_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SortKey {
    Name,
    Load,
    Memory,
}

pub struct ProcessRow {
    pub pid: i32,
    pub name: String,
    /// Every name a rule could match it by.
    pub names: Arc<Vec<String>>,
    /// Percent of the whole CPU, so 100 means every core is fully used.
    pub load: f32,
    /// Bytes of memory that only this process uses.
    pub memory: u64,
    /// Cores the process may run on.
    pub cores: String,
}

/// The whole system's memory in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    /// What Linux can use, which is a little less than what is installed.
    pub total: u64,
    /// Without what Linux would free up when needed, such as cached files.
    pub used: u64,
}

impl Memory {
    pub fn percent(&self, bytes: u64) -> f32 {
        (100.0 * bytes as f64 / self.total.max(1) as f64) as f32
    }
}

#[derive(Clone, Copy, Default)]
struct CpuTimes {
    busy: u64,
    total: u64,
}

struct Known {
    start: u64,
    comm: String,
    ticks: u64,
    names: Arc<Vec<String>>,
}

#[derive(Default)]
pub struct Sampler {
    cpus: HashMap<usize, CpuTimes>,
    /// When the last sample was taken.
    taken: Option<Instant>,
    known: HashMap<i32, Known>,
    /// Load per CPU, 0 to 100.
    pub core_load: HashMap<usize, f32>,
    pub memory: Memory,
    pub processes: Vec<ProcessRow>,
}

impl Sampler {
    /// Takes a sample. Loads cover the time since the previous one.
    pub fn sample(&mut self) -> io::Result<()> {
        let cpus = parse_cpu_times(&fs::read_to_string("/proc/stat")?);
        self.core_load = cpus
            .iter()
            .map(|(&cpu, now)| {
                let old = self.cpus.get(&cpu).copied().unwrap_or(*now);
                let total = now.total.saturating_sub(old.total);
                let busy = now.busy.saturating_sub(old.busy);
                let load = 100.0 * busy as f32 / total.max(1) as f32;
                (cpu, load.min(100.0))
            })
            .collect();
        self.cpus = cpus;
        // Read every time, as virtual machines can gain or lose memory.
        self.memory = parse_memory(&fs::read_to_string("/proc/meminfo")?)
            .ok_or_else(|| io::Error::other("unexpected contents in /proc/meminfo"))?;
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;

        let now = Instant::now();
        let elapsed = self
            .taken
            .replace(now)
            .map_or(1.0, |t| (now - t).as_secs_f64());
        let ticks_per_sec = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
        // What all cores together could have used since the last sample.
        let capacity = elapsed * ticks_per_sec * self.cpus.len().max(1) as f64;

        let mut known = HashMap::with_capacity(self.known.len());
        self.processes.clear();
        for entry in fs::read_dir("/proc")?.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse().ok()) else {
                continue;
            };
            // Processes may exit at any point while being read.
            let Some(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|s| Stat::parse(&s))
            else {
                continue;
            };
            if stat.flags & PF_KTHREAD != 0 {
                continue;
            }
            let old = self.known.remove(&pid).filter(|k| k.start == stat.start);
            let used = old
                .as_ref()
                .map_or(0, |k| stat.ticks.saturating_sub(k.ticks));
            // Names are only looked up again when an exec has changed them.
            let names = match old {
                Some(k) if k.comm == stat.comm => k.names,
                _ => Arc::new(process::names(pid)),
            };
            self.processes.push(ProcessRow {
                pid,
                name: process::display_name(&names).to_string(),
                names: names.clone(),
                load: (100.0 * used as f64 / capacity) as f32,
                memory: fs::read_to_string(format!("/proc/{pid}/statm"))
                    .ok()
                    .and_then(|s| own_pages(&s))
                    .map_or(0, |pages| pages * page_size),
                cores: process::affinity(pid).map_or("?".to_string(), |c| format_list(&c)),
            });
            known.insert(
                pid,
                Known {
                    start: stat.start,
                    comm: stat.comm,
                    ticks: stat.ticks,
                    names,
                },
            );
        }
        self.known = known;
        Ok(())
    }
}

/// Processes with the same name, listed as one app.
pub struct AppGroup {
    pub name: String,
    pub load: f32,
    pub memory: u64,
    /// Cores its processes may run on, or None if they differ.
    pub cores: Option<String>,
    pub processes: Vec<ProcessRow>,
}

impl AppGroup {
    /// Whether a search finds it, by part of a name or by an exact PID.
    pub fn found_by(&self, search: &str) -> bool {
        let search = search.trim().to_lowercase();
        self.processes.iter().any(|p| {
            p.pid.to_string() == search
                || p.names.iter().any(|n| n.to_lowercase().contains(&search))
        })
    }
}

pub fn group(rows: Vec<ProcessRow>) -> Vec<AppGroup> {
    let mut apps: HashMap<String, Vec<ProcessRow>> = HashMap::new();
    for row in rows {
        apps.entry(row.name.clone()).or_default().push(row);
    }
    let build = |(name, processes): (String, Vec<ProcessRow>)| {
        let cores = &processes[0].cores;
        let same = processes.iter().all(|p| p.cores == *cores);
        AppGroup {
            name,
            load: processes.iter().map(|p| p.load).sum(),
            memory: processes.iter().map(|p| p.memory).sum(),
            cores: same.then(|| cores.clone()),
            processes,
        }
    };
    apps.into_iter().map(build).collect()
}

/// Sorts the apps, and the processes within each.
pub fn sort(apps: &mut [AppGroup], key: SortKey, ascending: bool) {
    // Sorting by load on top of name order keeps ties in name order.
    apps.sort_by_cached_key(|a| (a.name.to_lowercase(), a.name.clone()));
    for app in apps.iter_mut() {
        app.processes.sort_by_key(|p| p.pid);
    }
    let directed = |o: Ordering| if ascending { o } else { o.reverse() };
    match key {
        SortKey::Name if ascending => {}
        SortKey::Name => apps.reverse(),
        SortKey::Load => {
            apps.sort_by(|a, b| directed(a.load.total_cmp(&b.load)));
            for app in apps {
                app.processes
                    .sort_by(|a, b| directed(a.load.total_cmp(&b.load)));
            }
        }
        SortKey::Memory => {
            apps.sort_by(|a, b| directed(a.memory.cmp(&b.memory)));
            for app in apps {
                app.processes
                    .sort_by(|a, b| directed(a.memory.cmp(&b.memory)));
            }
        }
    }
}

struct Stat {
    comm: String,
    flags: u64,
    ticks: u64,
    start: u64,
}

impl Stat {
    fn parse(stat: &str) -> Option<Self> {
        // The name may itself contain spaces and parentheses.
        let (head, tail) = stat.rsplit_once(')')?;
        let fields: Vec<&str> = tail.split_whitespace().collect();
        let field = |i: usize| fields.get(i)?.parse::<u64>().ok();
        Some(Self {
            comm: head.split_once('(')?.1.to_string(),
            flags: field(6)?,
            ticks: field(11)? + field(12)?,
            start: field(19)?,
        })
    }
}

/// Resident pages, without those shared with other processes, which would be
/// counted several times for apps with many processes.
fn own_pages(statm: &str) -> Option<u64> {
    let mut fields = statm.split_whitespace().skip(1).map(|f| f.parse().ok());
    let (resident, shared): (u64, u64) = (fields.next()??, fields.next()??);
    Some(resident.saturating_sub(shared))
}

fn parse_memory(meminfo: &str) -> Option<Memory> {
    let bytes = |name: &str| {
        let line = meminfo.lines().find_map(|l| l.strip_prefix(name))?;
        let kib: u64 = line.split_whitespace().next()?.parse().ok()?;
        Some(kib * 1024)
    };
    let total = bytes("MemTotal:")?;
    let used = total.saturating_sub(bytes("MemAvailable:")?);
    Some(Memory { total, used })
}

fn parse_cpu_times(stat: &str) -> HashMap<usize, CpuTimes> {
    let mut cpus = HashMap::new();
    for line in stat.lines() {
        let mut fields = line.split_whitespace();
        // The first line, plain "cpu", is the sum of all cores.
        let Some(cpu) = fields
            .next()
            .and_then(|f| f.strip_prefix("cpu")?.parse().ok())
        else {
            continue;
        };
        // user nice system idle iowait irq softirq steal; guest time is
        // already included in user.
        let t: Vec<u64> = fields.take(8).filter_map(|f| f.parse().ok()).collect();
        let total: u64 = t.iter().sum();
        let idle: u64 = t.iter().skip(3).take(2).sum();
        let busy = total - idle;
        cpus.insert(cpu, CpuTimes { busy, total });
    }
    cpus
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: i32, name: &str, load: f32) -> ProcessRow {
        ProcessRow {
            pid,
            name: name.to_string(),
            names: Arc::new(vec![name.to_string()]),
            load,
            memory: 0,
            cores: String::new(),
        }
    }

    #[test]
    fn sorts_by_name_and_load_both_ways() {
        let mut apps = group(vec![
            row(1, "Zed", 5.0),
            row(2, "bash", 0.0),
            row(3, "App", 0.0),
        ]);
        let mut order = |key, asc| {
            sort(&mut apps, key, asc);
            apps.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(order(SortKey::Name, true), ["App", "bash", "Zed"]);
        assert_eq!(order(SortKey::Name, false), ["Zed", "bash", "App"]);
        assert_eq!(order(SortKey::Load, true), ["App", "bash", "Zed"]);
        assert_eq!(order(SortKey::Load, false), ["Zed", "App", "bash"]);
    }

    #[test]
    fn sums_and_sorts_memory() {
        let with = |pid, name, memory| ProcessRow {
            memory,
            ..row(pid, name, 0.0)
        };
        let mut apps = group(vec![with(1, "a", 5), with(2, "b", 3), with(3, "b", 4)]);
        sort(&mut apps, SortKey::Memory, false);
        assert_eq!((apps[0].name.as_str(), apps[0].memory), ("b", 7));
        assert_eq!(apps[0].processes[0].pid, 3);
        sort(&mut apps, SortKey::Memory, true);
        assert_eq!(apps[0].name, "a");
    }

    #[test]
    fn parses_memory() {
        let text = "MemTotal:  1000 kB\nMemFree: 100 kB\nMemAvailable:  750 kB\n";
        let memory = parse_memory(text).unwrap();
        assert_eq!((memory.total, memory.used), (1_024_000, 256_000));
        assert_eq!(memory.percent(memory.used), 25.0);
        assert_eq!(parse_memory("MemTotal: 1 kB"), None);
        assert_eq!(own_pages("900 50 20 1 0 30 0"), Some(30));
        assert_eq!(own_pages(""), None);
    }

    #[test]
    fn groups_processes_by_name() {
        let mut other_cores = row(3, "brave", 4.0);
        other_cores.cores = "0-3".to_string();
        let rows = vec![row(1, "brave", 1.0), row(2, "game", 3.0), other_cores];
        let mut apps = group(rows);
        sort(&mut apps, SortKey::Load, false);
        assert_eq!((apps[0].name.as_str(), apps[0].load), ("brave", 5.0));
        assert_eq!(apps[0].cores, None);
        let pids: Vec<_> = apps[0].processes.iter().map(|p| p.pid).collect();
        assert_eq!(pids, [3, 1]);
        assert_eq!(apps[1].cores.as_deref(), Some(""));
    }

    #[test]
    fn search_covers_every_name_and_pid() {
        let mut lutris = row(1234, "python3.14", 0.0);
        lutris.names = Arc::new(vec!["python3.14".to_string(), "lutris".to_string()]);
        let app = &group(vec![lutris])[0];
        for search in ["", "LUT", " python ", "1234"] {
            assert!(app.found_by(search), "{search:?}");
        }
        for search in ["brave", "123"] {
            assert!(!app.found_by(search), "{search:?}");
        }
    }

    #[test]
    fn parses_stat_with_awkward_name() {
        let s = "42 (a (b) c) S 1 42 42 0 -1 4194304 9 9 9 9 70 30 0 0 20 0 1 0 555 0";
        let stat = Stat::parse(s).unwrap();
        assert_eq!(stat.comm, "a (b) c");
        assert_eq!((stat.flags, stat.ticks, stat.start), (4194304, 100, 555));
    }

    #[test]
    fn parses_cpu_times() {
        let t = parse_cpu_times("cpu  9 9 9 9 9 9 9 9 0 0\ncpu3 10 0 5 80 5 0 0 0 7 0\nintr 1");
        assert_eq!(t.len(), 1);
        assert_eq!((t[&3].busy, t[&3].total), (15, 100));
    }
}
