//! Saved rules, stored as TOML in the user's config directory.

use crate::priority::Priority;
use crate::topology::label;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Executable name, matched case-insensitively.
    pub app: String,
    /// Core list as typed, so group names survive a move to other hardware.
    /// None leaves the cores alone, for a rule that only sets the priority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<String>,
    /// Put the app back whenever it ends up outside these cores.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enforce: bool,
    /// None is normal priority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
}

impl Rule {
    fn does_nothing(&self) -> bool {
        self.cores.is_none() && self.priority.is_none()
    }

    pub fn cores_label(&self) -> String {
        self.cores.as_deref().map_or("Any".to_string(), label)
    }

    /// What it does, in a few words.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        parts.extend(self.cores.as_deref().map(label));
        parts.extend(self.enforce.then(|| "enforced".to_string()));
        let priority = |p| format!("{} priority", Priority::label(Some(p)));
        parts.extend(self.priority.map(priority));
        parts.join(", ")
    }

    /// Whether a search finds it, by part of its app, cores or priority.
    pub fn found_by(&self, search: &str) -> bool {
        let search = search.trim().to_lowercase();
        let cores = self.cores.clone().unwrap_or_default();
        let texts = [&self.app, &cores, &self.summary()];
        texts.iter().any(|t| t.to_lowercase().contains(&search))
    }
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

    /// Reads a file made by `export`. Unlike `load`, it must exist and have rules.
    pub fn read_export(file: &Path) -> Result<Self, String> {
        let error = |e: &dyn std::fmt::Display| format!("cannot import {}: {e}", file.display());
        let text = fs::read_to_string(file).map_err(|e| error(&e))?;
        let read: Self = toml::from_str(&text)
            .map_err(|e| error(&format!("not a valid rules file ({})", e.message())))?;
        let mut rules = Self::default();
        for rule in &read.rules {
            let mut rule = rule.clone();
            rule.app = rule.app.trim().to_string();
            rule.cores = rule.cores.filter(|c| !c.trim().is_empty());
            if rule.app.is_empty() || rule.does_nothing() {
                return Err(error(&"a rule has no app, or neither cores nor a priority"));
            }
            rules.put(rule);
        }
        if rules.rules.is_empty() {
            return Err(error(&"it contains no rules"));
        }
        Ok(rules)
    }

    /// Writes the rules to a file that `read_export` accepts.
    pub fn export(&self, file: &Path) -> Result<(), String> {
        if self.rules.is_empty() {
            return Err("there are no rules to export".to_string());
        }
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        fs::write(file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))
    }

    /// Adds these rules to the ones saved at `path`, or replaces them all. The
    /// previous file is kept next to it as `rules.toml.bak`.
    pub fn import_into(self, path: &Path, replace: bool) -> Result<(), String> {
        let rules = if replace {
            self
        } else {
            let mut current = Self::load(path)?;
            for rule in self.rules {
                current.put(rule);
            }
            current
        };
        let backup = path.with_extension("toml.bak");
        match fs::copy(path, &backup) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(format!("cannot back up to {}: {e}", backup.display()))
            }
            _ => rules.save(path),
        }
    }

    fn find_mut(&mut self, app: &str) -> Option<&mut Rule> {
        self.rules.iter_mut().find(|r| same_app(&r.app, app))
    }

    /// Adds a rule, replacing any existing one for the same app.
    fn put(&mut self, rule: Rule) {
        match self.find_mut(&rule.app) {
            Some(existing) => *existing = rule,
            None => self.rules.push(rule),
        }
    }

    /// Changes the app's rule, adding one if needed and dropping it if there
    /// is nothing left in it.
    fn change(&mut self, app: &str, change: impl FnOnce(&mut Rule)) {
        let existing = self.find_mut(app).cloned();
        let mut rule = existing.unwrap_or_default();
        rule.app = app.to_string();
        change(&mut rule);
        self.put(rule);
        self.rules.retain(|r| !r.does_nothing());
    }

    /// Sets the app's cores, keeping the rest of its rule.
    pub fn set(&mut self, app: &str, cores: &str) {
        self.change(app, |r| r.cores = Some(cores.to_string()));
    }

    pub fn clear_cores(&mut self, app: &str) {
        self.change(app, |r| (r.cores, r.enforce) = (None, false));
    }

    pub fn set_priority(&mut self, app: &str, priority: Option<Priority>) {
        self.change(app, |r| r.priority = priority);
    }

    /// Returns whether there is a rule for the app.
    pub fn set_enforce(&mut self, app: &str, enforce: bool) -> bool {
        let rule = self.find_mut(app);
        rule.map(|r| r.enforce = enforce).is_some()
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
        assert_eq!(r.rules[0].cores.as_deref(), Some("0-3"));
        assert!(r.remove("GAME.EXE"));
        assert!(!r.remove("game.exe"));
    }

    #[test]
    fn export_and_import() {
        let dir = env::temp_dir().join(format!("linux-lasso-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (saved, file) = (dir.join("rules.toml"), dir.join("export.toml"));
        let rules = |list: &[(&str, &str)]| {
            let mut r = Rules::default();
            list.iter().for_each(|(app, cores)| r.set(app, cores));
            r
        };

        assert!(Rules::default().export(&file).is_err());
        assert!(Rules::read_export(&file).is_err());
        rules(&[("a", "freq"), ("b", "0-3")]).export(&file).unwrap();

        let old = rules(&[("A", "3dcache"), ("c", "1")]);
        old.save(&saved).unwrap();
        let import = |replace| {
            let read = Rules::read_export(&file).unwrap();
            read.import_into(&saved, replace).unwrap();
            Rules::load(&saved).unwrap().rules
        };
        let merged = rules(&[("a", "freq"), ("c", "1"), ("b", "0-3")]).rules;
        assert_eq!(import(false), merged);
        let backup = Rules::load(&dir.join("rules.toml.bak")).unwrap();
        assert_eq!(backup.rules, old.rules);
        assert_eq!(import(true), rules(&[("a", "freq"), ("b", "0-3")]).rules);

        for bad in [
            "",
            "nonsense[",
            "[[rule]]\napp=' '\ncores='1'",
            "[[rule]]\napp='a'",
        ] {
            fs::write(&file, bad).unwrap();
            assert!(Rules::read_export(&file).is_err(), "{bad:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn search_covers_app_and_cores() {
        let rule = Rule {
            app: "Game.exe".to_string(),
            cores: Some("3dcache".to_string()),
            priority: Some(Priority::High),
            ..Default::default()
        };
        for search in ["", "game", "3D Cache", "3dcache", "high"] {
            assert!(rule.found_by(search), "{search:?}");
        }
        assert!(!rule.found_by("freq"));
    }

    #[test]
    fn enforce_is_kept_and_optional() {
        let mut r: Rules = toml::from_str("[[rule]]\napp='a'\ncores='1'").unwrap();
        assert!(!r.rules[0].enforce);
        assert!(!toml::to_string(&r).unwrap().contains("enforce"));
        assert!(r.set_enforce("A", true));
        assert!(!r.set_enforce("other", true));
        r.set("a", "2");
        assert!(r.rules[0].enforce);
        let back: Rules = toml::from_str(&toml::to_string(&r).unwrap()).unwrap();
        assert_eq!(back.rules, r.rules);
    }

    #[test]
    fn cores_and_priority_are_independent() {
        let mut r = Rules::default();
        r.set_priority("a", Some(Priority::Low));
        assert_eq!(r.rules[0].cores, None);
        r.set("A", "1");
        assert_eq!(r.rules[0].priority, Some(Priority::Low));
        let text = toml::to_string(&r).unwrap();
        assert!(text.contains("priority = \"low\""), "{text}");
        assert_eq!(toml::from_str::<Rules>(&text).unwrap().rules, r.rules);
        r.clear_cores("a");
        assert_eq!(r.rules.len(), 1);
        r.set_priority("a", None);
        assert!(r.rules.is_empty());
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
