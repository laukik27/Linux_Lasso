//! Processes the user moved "for now", which enforcement must leave alone.
//! The window, the commands and the service are separate programs, so the list
//! is a small file, kept where it disappears at logout.

use crate::process;
use crate::rules::Rules;
use std::collections::HashSet;
use std::path::PathBuf;
use std::{env, fs};

/// PID and start time, which together identify a process.
type Id = (i32, u64);

/// Directory for files that only matter while the user is logged in.
pub fn runtime_dir() -> Result<PathBuf, String> {
    let dir = match env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Rules::path()?.with_file_name(""),
    };
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

fn file() -> Result<PathBuf, String> {
    let uid = unsafe { libc::geteuid() };
    Ok(runtime_dir()?.join(format!("linux-lasso-{uid}.moved")))
}

/// The processes that were moved. An unreadable list counts as empty.
pub fn load() -> HashSet<Id> {
    let text = file().ok().and_then(|f| fs::read_to_string(f).ok());
    parse(&text.unwrap_or_default())
}

fn parse(text: &str) -> HashSet<Id> {
    let id = |line: &str| {
        let (pid, start) = line.split_once(' ')?;
        Some((pid.parse().ok()?, start.parse().ok()?))
    };
    text.lines().filter_map(id).collect()
}

fn save(mut moved: HashSet<Id>) -> Result<(), String> {
    moved.retain(|(pid, start)| process::start_time(*pid) == Some(*start));
    let lines: Vec<_> = moved.iter().map(|(p, s)| format!("{p} {s}\n")).collect();
    let file = file()?;
    let tmp = file.with_extension("moved.tmp");
    let write = || {
        fs::write(&tmp, lines.concat())?;
        fs::rename(&tmp, &file)
    };
    write().map_err(|e: std::io::Error| format!("{}: {e}", file.display()))
}

/// Call before moving the processes, so that enforcement cannot come between.
pub fn remember(pids: &[i32]) -> Result<(), String> {
    let mut moved = load();
    let id = |pid: &i32| Some((*pid, process::start_time(*pid)?));
    moved.extend(pids.iter().filter_map(id));
    save(moved)
}

/// Ends the exception for an app, as its rule was just set or enforced.
pub fn forget(app: &str) -> Result<(), String> {
    let mut moved = load();
    moved.retain(|(pid, _)| !process::matches(&process::names(*pid), app));
    save(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_skips_bad_lines() {
        let expected = HashSet::from([(12, 345), (6, 7)]);
        assert_eq!(parse("12 345\nnonsense\n1\n6 7\n"), expected);
    }
}
