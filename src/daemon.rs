//! The watcher: applies saved rules to processes as they start.

use crate::process;
use crate::rules::Rules;
use crate::topology::{CpuSet, Topology, format_list};
use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use std::{env, io, thread};

const INTERVAL: Duration = Duration::from_secs(1);
/// A new process may still exec into the real app (shell wrappers, launchers),
/// so it is re-read on this many scans before being considered settled.
const SETTLE_SCANS: u32 = 5;
/// Settled processes are re-read only this often, to keep idle cost low.
const FULL_SCAN_EVERY: u64 = 30;

struct Tracked {
    start: u64,
    scans: u32,
    /// Cores we last assigned; None if no rule has applied.
    applied: Option<CpuSet>,
}

struct ActiveRule {
    app: String,
    cpus: CpuSet,
}

/// Runs until the process exits. `active` turns true once this watcher is the
/// one applying rules, which may be after waiting for another to stop.
pub fn run(path: &Path, topology: &Topology, active: &AtomicBool) -> Result<(), String> {
    let _lock = acquire_lock()?;
    active.store(true, Ordering::Relaxed);
    let mut tracked: HashMap<i32, Tracked> = HashMap::new();
    let mut rules: Vec<ActiveRule> = Vec::new();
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
        thread::sleep(INTERVAL);
    }
    Ok(())
}

fn activate(rules: Rules, topology: &Topology) -> Vec<ActiveRule> {
    let mut active = Vec::new();
    for rule in rules.rules {
        match topology.resolve(&rule.cores) {
            Ok(cpus) => active.push(ActiveRule {
                app: rule.app,
                cpus,
            }),
            Err(e) => eprintln!("skipping the rule for {}: {e}", rule.app),
        }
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
    });
    t.scans = t.scans.saturating_add(1);

    let names = process::names(pid);
    let rule = rules.iter().find(|r| process::matches(&names, &r.app));
    let wanted = rule.map(|r| r.cpus.clone());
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

/// Two watchers would fight over the same processes, so only one per user is
/// active. Others (the window, the service) wait here and take over if it stops.
fn acquire_lock() -> Result<File, String> {
    let uid = unsafe { libc::geteuid() };
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .map_or_else(|| Rules::path().map(|p| p.with_file_name("")), Ok)?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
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
