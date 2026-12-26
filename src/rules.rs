//! Saved rules, stored as TOML in the user's config directory.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Executable name, matched case-insensitively.
    pub app: String,
    /// Core list as typed, so group names survive a move to other hardware.
    pub cores: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    #[serde(default, rename = "rule")]
    pub rules: Vec<Rule>,
}

impl Rules {
    pub fn path() -> Result<PathBuf, String> {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
            .map(|p| p.join("linux-lasso/rules.toml"))
            .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_string())
    }

    /// Loads the rules; a missing file means no rules.
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Writes through a temporary file so the watcher never sees a partial one.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("toml.tmp");
        let write = || {
            fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            fs::write(&tmp, text)?;
            fs::rename(&tmp, path)
        };
        write().map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Adds a rule, replacing any existing one for the same app.
    pub fn set(&mut self, app: &str, cores: &str) {
        let rule = Rule {
            app: app.to_string(),
            cores: cores.to_string(),
        };
        match self.rules.iter_mut().find(|r| same_app(&r.app, app)) {
            Some(existing) => *existing = rule,
            None => self.rules.push(rule),
        }
    }

    /// Returns whether a rule was removed.
    pub fn remove(&mut self, app: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|r| !same_app(&r.app, app));
        self.rules.len() != before
    }
}

pub fn same_app(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_replaces_and_remove_ignores_case() {
        let mut r = Rules::default();
        r.set("Game.exe", "vcache");
        r.set("game.exe", "0-3");
        assert_eq!(r.rules.len(), 1);
        assert_eq!(r.rules[0].cores, "0-3");
        assert!(r.remove("GAME.EXE"));
        assert!(!r.remove("game.exe"));
    }

    #[test]
    fn toml_round_trips() {
        let mut r = Rules::default();
        r.set("game.exe", "vcache");
        let back: Rules = toml::from_str(&toml::to_string(&r).unwrap()).unwrap();
        assert_eq!(back.rules, r.rules);
        assert!(toml::from_str::<Rules>("[[rule]]\napp='x'\ncpus='1'").is_err());
    }
}
