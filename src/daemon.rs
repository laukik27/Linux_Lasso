//! The watcher: applies saved rules to processes as they start.

use crate::moved;
use crate::priority::{self, Priority};
use crate::process;
use crate::rules::Rules;
use crate::topology::{CpuSet, Topology, format_list};
use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use std::{io, thread};

const INTERVAL: Duration = Duration::from_secs(1);
/// A new process may still exec into the real app (shell wrappers, launchers),
/// so it is re-read on this many scans before being considered settled.
const SETTLE_SCANS: u32 = 5;
/// Settled processes are re-read only this often, to keep idle cost low.
const FULL_SCAN_EVERY: u64 = 30;
/// How often enforced apps are checked for having left their cores.
const ENFORCE_EVERY: u64 = 3;

struct Tracked {
    start: u64,
    scans: u32,
    /// Cores we last assigned; None if no rule has applied.
    applied: Option<CpuSet>,
    enforce: bool,
    priority: Option<Priority>,
    /// Whether putting it back was logged, so that it is only once.
    reported: bool,
}

struct ActiveRule {
    app: String,
    /// None if the rule does not limit the cores.
    cpus: Option<CpuSet>,
    enforce: bool,
    priority: Option<Priority>,
}

/// Runs until the process exits. `active` turns true once this watcher is the
/// one applying rules, which may be after waiting for another to stop.
pub fn run(path: &Path, topology: &Topology, active: &AtomicBool) -> Result<(), String> {
    let _lock = acquire_lock()?;
    active.store(true, Ordering::Relaxed);
    let mut tracked: HashMap<i32, Tracked> = HashMap::new();
    let mut rules: Vec<ActiveRule> = Vec::new();
    let mut priorities = priority::Manager::new();
    let mut last_modified: Option<Option<SystemTime>> = None;

    println!("watching for apps, rules in {}", path.display());
    for tick in 0..=u64::MAX {
        let modified = fs::metadata(path).and_then(|m| m.modified()).ok();
        let changed = last_modified != Some(modified);
        if changed {
            last_modified = Some(modified);
            match Rules::load(path) {
                Ok(loaded) => rules = activate(loaded, topology),
                Err(e) => eprintln!("keeping the previous rules: {e}"),
            }
        }
        let full = changed || tick % FULL_SCAN_EVERY == 0;
        if let Err(e) = scan(&mut tracked, &rules, topology, full) {
            eprintln!("cannot scan /proc: {e}");
        }
        if tick % ENFORCE_EVERY == 0 {
            enforce(&mut tracked);
        }
        if changed || tick % ENFORCE_EVERY == 0 {
            let wanted = |(pid, t): (&i32, &Tracked)| {
                Some(priority::Wanted {
                    pid: *pid,
                    start: t.start,
                    priority: t.priority?,
                })
            };
            let wanted: Vec<_> = tracked.iter().filter_map(wanted).collect();
            priorities.apply(&wanted);
        }
        thread::sleep(INTERVAL);
    }
    Ok(())
}

fn activate(rules: Rules, topology: &Topology) -> Vec<ActiveRule> {
    let mut active = Vec::new();
    for rule in rules.rules {
        let cpus = rule.cores.map(|cores| topology.resolve(&cores)).transpose();
        let cpus = cpus.unwrap_or_else(|e| {
            eprintln!("ignoring the cores of the rule for {}: {e}", rule.app);
            None
        });
        active.push(ActiveRule {
            app: rule.app,
            cpus,
            enforce: rule.enforce,
            priority: rule.priority,
        });
    }
    println!("{} rule(s) active", active.len());
    active
}

fn scan(
    tracked: &mut HashMap<i32, Tracked>,
    rules: &[ActiveRule],
    topology: &Topology,
    full: bool,
) -> io::Result<()> {
    let mut alive = HashMap::with_capacity(tracked.len());
    for pid in process::controllable_pids()? {
        let known = tracked.remove(&pid);
        if let Some(t) = known {
            if !full && t.scans >= SETTLE_SCANS {
                alive.insert(pid, t);
                continue;
            }
            if let Some(t) = check(pid, Some(t), rules, topology) {
                alive.insert(pid, t);
            }
        } else if let Some(t) = check(pid, None, rules, topology) {
            alive.insert(pid, t);
        }
    }
    *tracked = alive;
    Ok(())
}

/// Brings one process in line with the rules. Returns None if it has exited.
fn check(
    pid: i32,
    known: Option<Tracked>,
    rules: &[ActiveRule],
    topology: &Topology,
) -> Option<Tracked> {
    let start = process::start_time(pid)?;
    // A different start time means the PID was reused.
    let mut t = known.filter(|t| t.start == start).unwrap_or(Tracked {
        start,
        scans: 0,
        applied: None,
        enforce: false,
        priority: None,
        reported: false,
    });
    t.scans = t.scans.saturating_add(1);

    let names = process::names(pid);
    let rule = rules.iter().find(|r| process::matches(&names, &r.app));
    let wanted = rule.and_then(|r| r.cpus.clone());
    t.priority = rule.and_then(|r| r.priority);
    t.enforce = rule.is_some_and(|r| r.enforce);
    if wanted == t.applied {
        return Some(t);
    }
    // No rule any more: give the process every core back.
    let cpus = wanted.as_ref().unwrap_or(&topology.online);
    let label = rule
        .map(|r| r.app.as_str())
        .or(names.first().map(String::as_str))
        .unwrap_or("?");
    match process::set_affinity(pid, cpus) {
        Ok(()) => println!("{label} (pid {pid}) -> cores {}", format_list(cpus)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => eprintln!("cannot move {label} (pid {pid}): {e}"),
    }
    // Recorded even on failure, so a refusal is reported once and not retried.
    t.applied = wanted;
    Some(t)
}

/// Puts enforced apps back if anything has let them out of their cores.
fn enforce(tracked: &mut HashMap<i32, Tracked>) {
    for (pid, t) in tracked.iter_mut().filter(|(_, t)| t.enforce) {
        let Some(cpus) = &t.applied else { continue };
        let Ok(outside) = process::threads_outside(*pid, cpus) else {
            continue;
        };
        // The user's own moves are read after the threads: they are written
        // before a move, so one that shows in the threads is in the list too.
        if outside.is_empty()
            || process::start_time(*pid) != Some(t.start)
            || moved::load().contains(&(*pid, t.start))
        {
            continue;
        }
        let result = process::move_threads(&outside, cpus);
        if !t.reported {
            t.reported = true;
            let name = process::display_name(&process::names(*pid)).to_string();
            let cores = format_list(cpus);
            match result {
                Ok(()) => println!("{name} (pid {pid}) left its cores, put back on {cores}"),
                Err(e) => eprintln!("cannot keep {name} (pid {pid}) on cores {cores}: {e}"),
            }
        }
    }
}

/// Two watchers would fight over the same processes, so only one per user is
/// active. Others (the window, the service) wait here and take over if it stops.
fn acquire_lock() -> Result<File, String> {
    let uid = unsafe { libc::geteuid() };
    let dir = moved::runtime_dir()?;
    let path = dir.join(format!("linux-lasso-{uid}.lock"));
    let file = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let locked = match file.try_lock() {
        Err(TryLockError::WouldBlock) => {
            println!("another watcher is running, waiting for it to stop");
            file.lock()
        }
        Err(TryLockError::Error(e)) => Err(e),
        Ok(()) => Ok(()),
    };
    locked.map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(file)
}
