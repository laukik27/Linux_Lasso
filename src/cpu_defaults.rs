//! Built-in defaults for known AMD CPUs: their expected core layout, which
//! cores suit games, and starter rules for everyday apps.

use crate::process;
use crate::rules::{Rules, same_app};
use crate::topology::{CpuSet, Topology};
use std::path::PathBuf;
use std::{env, fs};

pub struct CpuDefaults {
    /// Model as it appears in the CPU's name.
    pub model: &'static str,
    cores_per_ccd: usize,
    /// L3 size in MB of the CCD with 3D V-Cache, and of the other one.
    l3_mb: (u64, u64),
    /// Core group recommended for games.
    pub games: &'static str,
    /// Core group for everyday apps, which keeps them off the games' cores.
    background: &'static str,
}

/// One CCD with 3D V-Cache and one without, which clocks higher.
const fn dual_ccd_x3d(model: &'static str, cores_per_ccd: usize) -> CpuDefaults {
    CpuDefaults {
        model,
        cores_per_ccd,
        l3_mb: (96, 32),
        games: "3dcache",
        background: "freq",
    }
}

const CPUS: &[CpuDefaults] = &[
    dual_ccd_x3d("7900X3D", 6),
    dual_ccd_x3d("7950X3D", 8),
    dual_ccd_x3d("9900X3D", 6),
    dual_ccd_x3d("9950X3D", 8),
];

impl CpuDefaults {
    pub fn detect() -> Option<&'static Self> {
        let info = fs::read_to_string("/proc/cpuinfo").ok()?;
        let line = info.lines().find(|l| l.starts_with("model name"))?;
        Self::for_name(line.split_once(':')?.1)
    }

    fn for_name(name: &str) -> Option<&'static Self> {
        // Whole words only: a longer model number is a different CPU.
        CPUS.iter()
            .find(|c| name.split_whitespace().any(|word| word == c.model))
    }

    /// Explains how the detected cores differ from this CPU's normal layout.
    /// CPU numbers are never assumed, as firmware and settings can change them.
    pub fn check(&self, topology: &Topology) -> Result<(), String> {
        let groups = &topology.groups;
        let (Some(cache), Some(freq)) = (groups.get("3dcache"), groups.get("freq")) else {
            return Err("no separate 3D Cache and Freq cores were found".to_string());
        };
        for (name, cpus, mb) in [
            ("3D Cache", cache, self.l3_mb.0),
            ("Freq", freq, self.l3_mb.1),
        ] {
            // Half as many when the second thread of each core is turned off.
            let cores = self.cores_per_ccd;
            if cpus.len() != cores && cpus.len() != 2 * cores {
                let (found, normal) = (cpus.len(), 2 * cores);
                return Err(format!("{name} has {found} CPUs instead of {normal}"));
            }
            let is_group = |d: &&(CpuSet, u64)| d.0 == *cpus;
            let found = topology.l3.iter().find(is_group).map_or(0, |d| d.1 / 1024);
            if found != mb {
                return Err(format!(
                    "{name} has {found} MB of L3 cache instead of {mb} MB"
                ));
            }
        }
        Ok(())
    }
}

/// Which of a CPU's two recommended core groups a program belongs on.
#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Games,
    Background,
}
use Role::{Background, Games};

impl CpuDefaults {
    pub fn cores(&self, role: Role) -> &'static str {
        match role {
            Games => self.games,
            Background => self.background,
        }
    }
}

struct App {
    name: &'static str,
    /// Command that shows whether it is installed.
    command: &'static str,
    /// Executables and where each belongs. The names differ between distros,
    /// and the first decides which list the app is shown in.
    executables: &'static [(&'static str, Role)],
}

const fn app(
    name: &'static str,
    command: &'static str,
    executables: &'static [(&'static str, Role)],
) -> App {
    App {
        name,
        command,
        executables,
    }
}

const APPS: &[App] = &[
    // Games inherit the cores of the launcher that starts them, so launchers
    // belong with the games.
    app(
        "Steam",
        "steam",
        &[
            ("steam", Games),
            // Steam runs in a container and starts programs outside it through
            // this helper, which may already exist when `steam` is moved.
            ("x86_64-linux-gnu-srt-launcher-service", Games),
            // The store and library pages, and shader processing.
            ("steamwebhelper", Background),
            ("fossilize_replay", Background),
        ],
    ),
    app("Bottles", "bottles", &[("bottles", Games)]),
    app(
        "Faugus Launcher",
        "faugus-launcher",
        &[("faugus-launcher", Games)],
    ),
    app("Heroic", "heroic", &[("heroic", Games)]),
    app("Lutris", "lutris", &[("lutris", Games)]),
    app(
        "Minecraft Launcher",
        "minecraft-launcher",
        &[("minecraft-launcher", Games)],
    ),
    app(
        "Prism Launcher",
        "prismlauncher",
        &[("prismlauncher", Games)],
    ),
    // Often left open next to a game.
    app("Brave", "brave-browser", &[("brave", Background)]),
    app(
        "Chromium",
        "chromium",
        &[("chromium", Background), ("chromium-browser", Background)],
    ),
    app(
        "Firefox",
        "firefox",
        &[("firefox", Background), ("firefox-bin", Background)],
    ),
    app(
        "Google Chrome",
        "google-chrome-stable",
        &[("chrome", Background)],
    ),
    app("LibreWolf", "librewolf", &[("librewolf", Background)]),
    app(
        "Microsoft Edge",
        "microsoft-edge-stable",
        &[("msedge", Background)],
    ),
    app("Vivaldi", "vivaldi-stable", &[("vivaldi-bin", Background)]),
    app("Discord", "discord", &[("Discord", Background)]),
    app(
        "Vesktop",
        "vesktop",
        &[("vesktop", Background), ("vesktop.bin", Background)],
    ),
    app(
        "Signal",
        "signal-desktop",
        &[("signal-desktop", Background)],
    ),
    app("Slack", "slack", &[("slack", Background)]),
    app(
        "Telegram",
        "telegram-desktop",
        &[("telegram-desktop", Background), ("Telegram", Background)],
    ),
    app("Spotify", "spotify", &[("spotify", Background)]),
    app(
        "Thunderbird",
        "thunderbird",
        &[("thunderbird", Background), ("thunderbird-bin", Background)],
    ),
    app("OBS Studio", "obs", &[("obs", Background)]),
];

/// A suggested rule, and whether it makes sense on this PC.
pub struct StarterRule {
    pub name: &'static str,
    /// Which list it is shown in.
    pub role: Role,
    executables: &'static [(&'static str, Role)],
    /// Installed or running.
    pub found: bool,
    /// The user already has a rule for it, which is left alone.
    pub has_rule: bool,
}

pub fn starter_rules(current: &Rules) -> Vec<StarterRule> {
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = env::split_paths(&path).collect();
    let pids = process::controllable_pids().unwrap_or_default();
    let running: Vec<_> = pids.into_iter().map(process::names).collect();
    let mut rules: Vec<_> = APPS
        .iter()
        .map(|app| {
            let is_running =
                |(exe, _): &(&str, Role)| running.iter().any(|n| process::matches(n, exe));
            let has_rule =
                |(exe, _): &(&str, Role)| current.rules.iter().any(|r| same_app(&r.app, exe));
            StarterRule {
                name: app.name,
                role: app.executables[0].1,
                executables: app.executables,
                found: dirs.iter().any(|d| d.join(app.command).exists())
                    || app.executables.iter().any(is_running),
                has_rule: app.executables.iter().any(has_rule),
            }
        })
        .collect();
    // Those worth adding first, then the rest in their usual order.
    rules.sort_by_key(|r| (!r.found, r.has_rule));
    rules
}

/// The chosen starter rules, ready to be imported.
pub fn to_rules<'a>(chosen: impl Iterator<Item = &'a StarterRule>, cpu: &CpuDefaults) -> Rules {
    let mut rules = Rules::default();
    for (exe, role) in chosen.flat_map(|s| s.executables) {
        rules.set(exe, cpu.cores(*role));
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Rule;
    use crate::topology::parse_list;

    #[test]
    fn finds_exact_models_only() {
        let model = |name| CpuDefaults::for_name(name).map(|c| c.model);
        let found = model("AMD Ryzen 9 9950X3D 16-Core Processor");
        assert_eq!(found, Some("9950X3D"));
        let found = model(" AMD Ryzen 9 7900X3D 12-Core Processor");
        assert_eq!(found, Some("7900X3D"));
        for other in [
            "AMD Ryzen 9 9950X3D2 16-Core Processor",
            "AMD Ryzen 9 9950X",
        ] {
            assert_eq!(model(other), None);
        }
    }

    #[test]
    fn checks_the_layout() {
        let topology = |cache: &str, freq: &str, cache_mb: u64| {
            let (cache, freq) = (parse_list(cache).unwrap(), parse_list(freq).unwrap());
            let online = cache.union(&freq).copied().collect();
            let l3 = vec![(cache, cache_mb * 1024), (freq, 32 * 1024)];
            Topology::build(online, l3, &CpuSet::from([0]), None, None)
        };
        let twelve = CpuDefaults::for_name("7900X3D").unwrap();
        let normal = topology("0-5,12-17", "6-11,18-23", 96);
        assert_eq!(twelve.check(&normal), Ok(()));
        // Second threads turned off, and the CCDs the other way around.
        assert_eq!(twelve.check(&topology("6-11", "0-5", 96)), Ok(()));
        assert!(twelve.check(&topology("0-3", "6-11", 96)).is_err());
        assert!(twelve.check(&topology("0-5", "6-11", 64)).is_err());
        // The 3D Cache CCD is not reported as different from the other.
        assert!(twelve.check(&topology("0-5", "6-11", 32)).is_err());
        assert!(
            CpuDefaults::for_name("9950X3D")
                .unwrap()
                .check(&normal)
                .is_err()
        );
    }

    #[test]
    fn starter_rules_respect_existing_ones() {
        let mut current = Rules::default();
        current.set("discord", "all");
        let starters = starter_rules(&current);
        let discord = starters.iter().find(|s| s.name == "Discord").unwrap();
        assert!(discord.has_rule);
        let cpu = CpuDefaults::for_name("9950X3D").unwrap();
        let rules_for = |name| {
            let chosen = starters.iter().filter(|s| s.name == name);
            to_rules(chosen, cpu).rules
        };
        let rule = |app: &str, cores: &str| Rule {
            app: app.to_string(),
            cores: Some(cores.to_string()),
            ..Default::default()
        };
        let firefox = [rule("firefox", "freq"), rule("firefox-bin", "freq")];
        assert_eq!(rules_for("Firefox"), firefox);
        let steam = rules_for("Steam");
        assert!(steam.contains(&rule("steam", "3dcache")));
        assert!(steam.contains(&rule("steamwebhelper", "freq")));
    }
}
