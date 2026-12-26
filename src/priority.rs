//! CPU priority: who gets more time when apps compete for the same cores.
//!
//! Desktops give every app its own systemd group, and `nice` only counts within
//! a group. So priority is the CPU weight of the app's whole group, which can
//! also be raised and undone without root. `nice` is used only to lower a
//! process that shares its group with the app that started it.

use crate::moved::runtime_dir;
use crate::process;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Command;
use std::{fs, io};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    High,
    Low,
}

impl Priority {
    pub fn label(priority: Option<Self>) -> &'static str {
        match priority {
            Some(Self::High) => "High",
            Some(Self::Low) => "Low",
            None => "Normal",
        }
    }

    /// The default is 100, and KDE gives the focused window's app 300.
    fn weight(self) -> u32 {
        match self {
            Self::High => 1000,
            Self::Low => 20,
        }
    }
}

/// For low-priority processes in a shared group. Out of 19.
const LOW_NICE: i32 = 10;
const SHELLS: &[&str] = &["bash", "dash", "fish", "sh", "zsh"];

/// A process with a priority rule, by PID and start time.
pub struct Wanted {
    pub pid: i32,
    pub start: u64,
    pub priority: Priority,
}

#[derive(Default)]
pub struct Manager {
    /// Groups whose weight we changed.
    weighted: HashSet<String>,
    /// Processes we lowered with `nice`.
    niced: HashMap<i32, u64>,
    /// Problems already logged, so that each is only logged once.
    reported: HashSet<String>,
}

impl Manager {
    /// Picks up what an earlier watcher changed, so that it can be undone.
    pub fn new() -> Self {
        let text = state_file().and_then(|f| fs::read_to_string(f).ok());
        let weighted = text.unwrap_or_default().lines().map(String::from).collect();
        Self {
            weighted,
            ..Default::default()
        }
    }

    /// Brings all priorities in line. Called regularly, as the desktop also
    /// changes weights when another window gets the focus.
    pub fn apply(&mut self, wanted: &[Wanted]) {
        let (weights, nice) = self.plan(wanted);

        let before = self.weighted.clone();
        for (group, priority) in &weights {
            let weight = priority.weight();
            if read_weight(group) == Some(weight) {
                self.weighted.insert(group.clone());
                continue;
            }
            match set_weight(group, Some(weight)) {
                Ok(()) => {
                    if self.weighted.insert(group.clone()) {
                        let level = Priority::label(Some(*priority));
                        println!("{} -> {level} priority", unit(group));
                    }
                }
                Err(e) => self.report(format!("cannot set the priority of {}: {e}", unit(group))),
            }
        }
        let ended = |g: &&String| !weights.contains_key(*g);
        for group in before.iter().filter(ended) {
            self.weighted.remove(group);
            // Nothing to undo if the app has closed.
            if read_weight(group).is_some() {
                match set_weight(group, None) {
                    Ok(()) => println!("{} -> Normal priority", unit(group)),
                    Err(e) => eprintln!("cannot reset the priority of {}: {e}", unit(group)),
                }
            }
        }
        if self.weighted != before {
            self.save();
        }

        for (pid, start) in &nice {
            // Each round, as new threads may have come from ones not yet lowered.
            if let Err(e) = process::lower_nice(*pid, LOW_NICE) {
                self.report(format!("cannot lower the priority of pid {pid}: {e}"));
            } else if self.niced.insert(*pid, *start).is_none() {
                println!("pid {pid} -> Low priority within its group");
            }
        }
        let ended = |(pid, _): &(&i32, &u64)| !nice.contains_key(*pid);
        for (pid, start) in self.niced.iter().filter(ended) {
            if process::start_time(*pid) == Some(*start) && process::reset_nice(*pid).is_err() {
                println!("pid {pid} keeps its low priority until it restarts");
            }
        }
        self.niced.retain(|pid, _| nice.contains_key(pid));
    }

    /// Decides which groups get a weight and which processes need `nice`.
    fn plan(&mut self, wanted: &[Wanted]) -> (HashMap<String, Priority>, HashMap<i32, u64>) {
        let mut groups: HashMap<Option<String>, Vec<&Wanted>> = HashMap::new();
        for w in wanted {
            groups.entry(group_of(w.pid)).or_default().push(w);
        }
        let mut weights = HashMap::new();
        let mut nice = HashMap::new();
        for (group, members) in groups {
            let any_high = members.iter().any(|w| w.priority == Priority::High);
            let Some(group) = group else {
                if any_high {
                    self.report("some apps have no group of their own to raise".to_string());
                }
                nice.extend(low(&members));
                continue;
            };
            let owner = || owner(&group).is_some_and(|o| members.iter().any(|w| w.pid == o));
            if any_high {
                // Low ones in the same group still step back behind the others.
                weights.insert(group, Priority::High);
                nice.extend(low(&members));
            } else if owner() {
                weights.insert(group, Priority::Low);
            } else {
                // Lowering the group would also slow the app that owns it, for
                // example a game next to Steam's web pages.
                nice.extend(low(&members));
            }
        }
        (weights, nice)
    }

    fn report(&mut self, problem: String) {
        if !self.reported.contains(&problem) {
            eprintln!("{problem}");
            self.reported.insert(problem);
        }
    }

    fn save(&self) {
        let lines: Vec<_> = self.weighted.iter().map(|g| format!("{g}\n")).collect();
        if let Some(file) = state_file()
            && let Err(e) = fs::write(&file, lines.concat())
        {
            eprintln!("cannot write {}: {e}", file.display());
        }
    }
}

fn low(members: &[&Wanted]) -> Vec<(i32, u64)> {
    let low = members.iter().filter(|w| w.priority == Priority::Low);
    low.map(|w| (w.pid, w.start)).collect()
}

fn state_file() -> Option<PathBuf> {
    let uid = unsafe { libc::geteuid() };
    Some(
        runtime_dir()
            .ok()?
            .join(format!("linux-lasso-{uid}.weights")),
    )
}

/// The systemd scope or service a process belongs to, if it can have a weight.
fn group_of(pid: i32) -> Option<String> {
    let text = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let path = text.lines().find_map(|l| l.strip_prefix("0::"))?;
    let group = app_group(path)?;
    read_weight(&group).map(|_| group)
}

/// Cuts a cgroup path down to the innermost scope or service.
fn app_group(path: &str) -> Option<String> {
    // Groups outside the user's own systemd are not ours to change.
    if !path.contains("/user@") {
        return None;
    }
    let mut path = path;
    loop {
        let name = unit(path);
        // These hold the whole session rather than one app.
        if name.starts_with("user@") || name.starts_with("session-") || name == "init.scope" {
            return None;
        }
        if name.ends_with(".scope") || name.ends_with(".service") {
            return Some(path.to_string());
        }
        path = path.rsplit_once('/')?.0;
    }
}

fn unit(group: &str) -> &str {
    group.rsplit('/').next().unwrap_or(group)
}

/// The app a group was made for: its oldest process, not counting the shell
/// scripts that many apps are started through.
fn owner(group: &str) -> Option<i32> {
    let pids = fs::read_to_string(format!("/sys/fs/cgroup{group}/cgroup.procs")).ok()?;
    let pids = pids.lines().filter_map(|l| l.parse::<i32>().ok());
    let is_shell = |pid: &i32| {
        let names = process::names(*pid);
        SHELLS.contains(&names.first().map_or("", String::as_str))
    };
    pids.filter(|pid| !is_shell(pid))
        .min_by_key(|pid| (process::start_time(*pid).unwrap_or(u64::MAX), *pid))
}

fn read_weight(group: &str) -> Option<u32> {
    let text = fs::read_to_string(format!("/sys/fs/cgroup{group}/cpu.weight")).ok()?;
    text.trim().parse().ok()
}

/// None resets it to the default.
fn set_weight(group: &str, weight: Option<u32>) -> io::Result<()> {
    let value = weight.map_or(String::new(), |w| w.to_string());
    let output = Command::new("systemctl")
        .args(["--user", "set-property", "--runtime", "--", unit(group)])
        .arg(format!("CPUWeight={value}"))
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(io::Error::other(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_app_group() {
        let user = "/user.slice/user-1000.slice/user@1000.service";
        let group = |path: &str| app_group(&format!("{user}{path}"));
        let expected = |path: &str| Some(format!("{user}{path}"));
        let scope = "/app.slice/app-brave-1.scope";
        assert_eq!(group(scope), expected(scope));
        assert_eq!(group(&format!("{scope}/inner")), expected(scope));
        for none in ["", "/init.scope", "/app.slice"] {
            assert_eq!(group(none), None, "{none:?}");
        }
        assert_eq!(
            app_group("/user.slice/user-1000.slice/session-2.scope"),
            None
        );
        assert_eq!(app_group("/system.slice/sshd.service"), None);
        assert_eq!(app_group("/"), None);
    }
}
