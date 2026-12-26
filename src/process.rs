//! Finding processes in /proc and changing their CPU affinity.

use crate::rules::same_app;
use crate::topology::CpuSet;
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::{fs, io, mem};

/// PIDs this user can control: all of them for root, otherwise their own.
pub fn controllable_pids() -> io::Result<Vec<i32>> {
    let mut pids = Vec::new();
    for entry in fs::read_dir("/proc")?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse().ok()) else {
            continue;
        };
        if controllable(pid) {
            pids.push(pid);
        }
    }
    Ok(pids)
}

/// Whether this user may move the process.
pub fn controllable(pid: i32) -> bool {
    let uid = unsafe { libc::geteuid() };
    uid == 0 || fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == uid)
}

/// Start time in clock ticks since boot; with the PID it identifies a process.
pub fn start_time(pid: i32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name may contain spaces and ')', so count from the last ')'.
    let fields = stat.rsplit_once(')')?.1;
    fields.split_whitespace().nth(19)?.parse().ok()
}

/// Names a process can be matched by: its executable, argv[0] and comm.
/// Wine runs every program from one loader, so only argv[0] has `game.exe`.
pub fn names(pid: i32) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(exe) = fs::read_link(format!("/proc/{pid}/exe")) {
        let exe = exe.to_string_lossy();
        names.push(base_name(exe.trim_end_matches(" (deleted)")));
    }
    if let Ok(cmdline) = fs::read(format!("/proc/{pid}/cmdline")) {
        let argv0 = cmdline.split(|&b| b == 0).next().unwrap_or_default();
        names.push(base_name(&String::from_utf8_lossy(argv0)));
    }
    if let Ok(comm) = fs::read_to_string(format!("/proc/{pid}/comm")) {
        names.push(comm.trim_end().to_string());
    }
    names.retain(|n| !n.is_empty());
    names
}

/// The most recognisable of a process's `names`.
pub fn display_name(names: &[String]) -> &str {
    let windows_app = |n: &&String| n.to_lowercase().ends_with(".exe");
    let name = names
        .iter()
        .find(windows_app)
        // Some services overwrite argv[0] with a status line; skip those.
        .or_else(|| names.iter().find(|n| !n.contains(' ')))
        .or(names.first());
    name.map_or("?", String::as_str)
}

fn base_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

pub fn matches(names: &[String], app: &str) -> bool {
    names.iter().any(|n| same_app(n, app))
}

pub fn affinity(pid: i32) -> io::Result<CpuSet> {
    unsafe {
        let mut set: libc::cpu_set_t = mem::zeroed();
        if libc::sched_getaffinity(pid, mem::size_of_val(&set), &mut set) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((0..libc::CPU_SETSIZE as usize)
            .filter(|&cpu| libc::CPU_ISSET(cpu, &set))
            .collect())
    }
}

/// Lowers the priority of every thread to at least this `nice` level.
pub fn lower_nice(pid: i32, nice: i32) -> io::Result<()> {
    each_thread(pid, |tid| {
        let current = unsafe { libc::getpriority(libc::PRIO_PROCESS, tid) };
        if current >= nice {
            return Ok(());
        }
        set_nice(tid, nice)
    })
}

/// Usually refused without root, as Linux does not let users raise priorities.
pub fn reset_nice(pid: i32) -> io::Result<()> {
    each_thread(pid, |tid| set_nice(tid, 0))
}

fn set_nice(tid: u32, nice: i32) -> io::Result<()> {
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, tid, nice) } == 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        e if e.raw_os_error() == Some(libc::ESRCH) => Ok(()),
        e => Err(e),
    }
}

fn each_thread(pid: i32, f: impl Fn(u32) -> io::Result<()>) -> io::Result<()> {
    for entry in fs::read_dir(format!("/proc/{pid}/task"))? {
        if let Some(tid) = entry?.file_name().to_str().and_then(|s| s.parse().ok()) {
            f(tid)?;
        }
    }
    Ok(())
}

/// Threads that may run on cores outside `cpus`. An app arranging its threads
/// within them is fine.
pub fn threads_outside(pid: i32, cpus: &CpuSet) -> io::Result<Vec<i32>> {
    let mut outside = Vec::new();
    for entry in fs::read_dir(format!("/proc/{pid}/task"))? {
        let tid = entry?.file_name().to_str().and_then(|s| s.parse().ok());
        // A thread may exit before it is looked at.
        if let Some(tid) = tid
            && affinity(tid).is_ok_and(|a| !a.is_subset(cpus))
        {
            outside.push(tid);
        }
    }
    Ok(outside)
}

fn cpu_mask(cpus: &CpuSet) -> libc::cpu_set_t {
    let mut set: libc::cpu_set_t = unsafe { mem::zeroed() };
    for &cpu in cpus {
        unsafe { libc::CPU_SET(cpu, &mut set) };
    }
    set
}

/// Moves one thread; one that has just exited is not an error.
fn move_thread(tid: i32, set: &libc::cpu_set_t) -> io::Result<()> {
    if unsafe { libc::sched_setaffinity(tid, mem::size_of_val(set), set) } == 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        e if e.raw_os_error() == Some(libc::ESRCH) => Ok(()),
        e => Err(e),
    }
}

pub fn move_threads(tids: &[i32], cpus: &CpuSet) -> io::Result<()> {
    let set = cpu_mask(cpus);
    tids.iter().try_for_each(|tid| move_thread(*tid, &set))
}

/// Moves every thread of a process onto `cpus`.
pub fn set_affinity(pid: i32, cpus: &CpuSet) -> io::Result<()> {
    let set = cpu_mask(cpus);
    // Affinity is per thread and inherited at creation, so repeat until a pass
    // finds no thread that was spawned by one we had not moved yet.
    let mut done = HashSet::new();
    loop {
        let mut found_new = false;
        for entry in fs::read_dir(format!("/proc/{pid}/task"))? {
            let Some(tid) = entry?.file_name().to_str().and_then(|s| s.parse().ok()) else {
                continue;
            };
            if !done.insert(tid) {
                continue;
            }
            found_new = true;
            move_thread(tid, &set)?;
        }
        if !found_new {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_name_handles_unix_and_wine_paths() {
        assert_eq!(base_name("/usr/bin/firefox"), "firefox");
        assert_eq!(base_name(r"Z:\Games\My Game\game.exe"), "game.exe");
        assert_eq!(base_name("bash"), "bash");
    }

    #[test]
    fn display_name_prefers_the_real_app() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let wine = names(&["wine64-preloader", "My Game.exe", "My Game.exe"]);
        assert_eq!(display_name(&wine), "My Game.exe");
        assert_eq!(
            display_name(&names(&["sshd -D [listener]", "sshd"])),
            "sshd"
        );
        assert_eq!(display_name(&[]), "?");
    }

    #[test]
    fn reads_own_process() {
        let pid = std::process::id() as i32;
        assert!(start_time(pid).is_some());
        assert!(!names(pid).is_empty());
        assert!(controllable_pids().unwrap().contains(&pid));
    }
}
