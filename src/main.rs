mod appearance;
mod charts;
mod config_menu;
mod cpu_defaults;
mod daemon;
mod gui;
mod icons;
mod lasso_menu;
mod moved;
mod priority;
mod process;
mod rules;
mod rules_view;
mod stats;
mod theme;
mod topology;

use clap::{Parser, Subcommand, ValueEnum};
use cpu_defaults::CpuDefaults;
use priority::Priority;
use rules::Rules;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use topology::{Topology, format_list};

/// Linux Lasso: keep apps on the CPU cores you choose. Opens the window when run without a command.
#[derive(Parser)]
#[command(name = "linux-lasso", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Show this machine's cores and the group names you can use
    Topology,
    /// Save a rule, e.g. `linux-lasso add game.exe 3dcache`
    Add {
        /// Executable name, e.g. firefox or game.exe
        app: String,
        /// Cores, ranges or groups, e.g. 0-7,16-23 or 3dcache
        cores: String,
    },
    /// Delete the rule for an app
    Remove { app: String },
    /// Keep putting an app back if something changes its cores
    Enforce { app: String, state: Switch },
    /// Give an app more or less CPU time when others want the same cores
    Priority { app: String, level: Level },
    /// Show saved rules and the running processes they match
    List,
    /// Move a running app now, without saving a rule
    Pin {
        /// Executable name or PID
        target: String,
        /// Cores, ranges or groups
        cores: String,
    },
    /// Write the saved rules to a file, to back up or share
    Export {
        file: PathBuf,
        /// Overwrite the file if it exists
        #[arg(long)]
        force: bool,
    },
    /// Add the rules from an exported file to the saved ones
    Import {
        file: PathBuf,
        /// Remove all current rules first
        #[arg(long)]
        replace: bool,
    },
    /// Show the built-in defaults for this CPU
    Defaults {
        /// Save the starter rules for apps found on this PC
        #[arg(long)]
        apply: bool,
    },
    /// Watch for apps and apply the saved rules
    Daemon,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Switch {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
enum Level {
    High,
    Normal,
    Low,
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Option<Command>) -> Result<(), String> {
    let topology = Topology::detect()?;
    let path = Rules::path()?;
    let Some(command) = command else {
        return gui::run(path, topology);
    };
    match command {
        Command::Topology => {
            for (name, cpus) in &topology.groups {
                let l3 = topology.l3.iter().find(|(c, _)| c == cpus);
                let note = l3.map_or(String::new(), |(_, kib)| format!("  {} MB L3", kib / 1024));
                println!("{name:<8} {}{note}", format_list(cpus));
            }
        }
        Command::Add { app, cores } => {
            let app = app_name(&app)?;
            let cpus = topology.resolve(&cores)?;
            let mut rules = Rules::load(&path)?;
            rules.set(app, &cores);
            rules.save(&path)?;
            moved::forget(app)?;
            println!("{app} -> cores {}", format_list(&cpus));
        }
        Command::Remove { app } => {
            let mut rules = Rules::load(&path)?;
            if !rules.remove(&app) {
                return Err(format!("no rule for {app}"));
            }
            rules.save(&path)?;
            println!("removed the rule for {app}");
        }
        Command::Enforce { app, state } => {
            let mut rules = Rules::load(&path)?;
            if !rules.set_enforce(&app, state == Switch::On) {
                return Err(format!("no rule for {app}"));
            }
            rules.save(&path)?;
            match state {
                Switch::On => {
                    moved::forget(&app)?;
                    println!("{app} will be kept on its cores");
                }
                Switch::Off => println!("{app} will only be moved when it starts"),
            }
        }
        Command::Priority { app, level } => {
            let mut rules = Rules::load(&path)?;
            let priority = match level {
                Level::High => Some(Priority::High),
                Level::Normal => None,
                Level::Low => Some(Priority::Low),
            };
            let app = app_name(&app)?;
            rules.set_priority(app, priority);
            rules.save(&path)?;
            let level = Priority::label(priority).to_lowercase();
            println!("{app} -> {level} priority");
        }
        Command::List => list(&Rules::load(&path)?)?,
        Command::Pin { target, cores } => pin(&target, &topology.resolve(&cores)?)?,
        Command::Export { file, force } => {
            if file.exists() && !force {
                let file = file.display();
                return Err(format!(
                    "{file} already exists; use --force to overwrite it"
                ));
            }
            let rules = Rules::load(&path)?;
            rules.export(&file)?;
            let total = config_menu::count(rules.rules.len());
            println!("exported {total} to {}", file.display());
        }
        Command::Import { file, replace } => {
            let rules = Rules::read_export(&file)?;
            let total = config_menu::count(rules.rules.len());
            for rule in &rules.rules {
                if let Err(e) = topology.check(rule.cores.as_deref()) {
                    eprintln!(
                        "warning: the cores for {} will not apply here: {e}",
                        rule.app
                    );
                }
            }
            rules.import_into(&path, replace)?;
            println!("imported {total}");
        }
        Command::Defaults { apply } => defaults(&path, &topology, apply)?,
        Command::Daemon => daemon::run(&path, &topology, &AtomicBool::new(false))?,
    }
    Ok(())
}

fn defaults(path: &Path, topology: &Topology, apply: bool) -> Result<(), String> {
    let cpu = CpuDefaults::detect().ok_or("there are no defaults for this CPU yet")?;
    cpu.check(topology)
        .map_err(|e| format!("the {} defaults do not fit: {e}", cpu.model))?;
    let starters = cpu_defaults::starter_rules(&Rules::load(path)?);
    println!("{}", cpu.model);
    println!("games: {}", cpu.games);
    println!("starter rules:");
    for rule in &starters {
        let note = match (rule.has_rule, rule.found) {
            (true, _) => "already has a rule",
            (false, true) => "found",
            (false, false) => "not found",
        };
        println!("  {:<20} {:<8} {note}", rule.name, cpu.cores(rule.role));
    }
    if apply {
        let chosen = starters.iter().filter(|r| r.found && !r.has_rule);
        let rules = cpu_defaults::to_rules(chosen, cpu);
        let total = config_menu::count(rules.rules.len());
        if !rules.rules.is_empty() {
            rules.import_into(path, false)?;
        }
        println!("added {total}");
    }
    Ok(())
}

fn app_name(app: &str) -> Result<&str, String> {
    let app = app.trim();
    if app.is_empty() || app.contains('/') {
        return Err("give the executable's name, not a path".to_string());
    }
    Ok(app)
}

fn list(rules: &Rules) -> Result<(), String> {
    if rules.rules.is_empty() {
        println!("no rules yet; add one with `linux-lasso add <app> <cores>`");
        return Ok(());
    }
    let running = running()?;
    for rule in &rules.rules {
        println!("{} -> {}", rule.app, rule.summary());
        for (pid, _) in running
            .iter()
            .filter(|(_, n)| process::matches(n, &rule.app))
        {
            if let Ok(cpus) = process::affinity(*pid) {
                println!("  pid {pid} on cores {}", format_list(&cpus));
            }
        }
    }
    Ok(())
}

fn pin(target: &str, cpus: &topology::CpuSet) -> Result<(), String> {
    let pids: Vec<i32> = match target.parse() {
        Ok(pid) => vec![pid],
        Err(_) => running()?
            .into_iter()
            .filter(|(_, names)| process::matches(names, target))
            .map(|(pid, _)| pid)
            .collect(),
    };
    if pids.is_empty() {
        return Err(format!("{target} is not running"));
    }
    moved::remember(&pids)?;
    for pid in pids {
        process::set_affinity(pid, cpus).map_err(|e| format!("cannot move pid {pid}: {e}"))?;
        println!("pid {pid} -> cores {}", format_list(cpus));
    }
    Ok(())
}

fn running() -> Result<Vec<(i32, Vec<String>)>, String> {
    let pids = process::controllable_pids().map_err(|e| format!("cannot read /proc: {e}"))?;
    Ok(pids.into_iter().map(|p| (p, process::names(p))).collect())
}
