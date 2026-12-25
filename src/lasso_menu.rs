//! Lassoing a process from the window: the right-click menu and core picker.

use crate::process;
use crate::rules::{Rule, Rules};
use crate::topology::{CpuSet, Topology, format_list};
use eframe::egui::{self, RichText, Ui};
use std::path::Path;

/// The process that was right-clicked. Kept separately from the table, whose
/// rows move while the menu is open.
#[derive(Clone)]
pub struct Target {
    pub pid: i32,
    /// Name a rule is saved under.
    app: String,
    names: Vec<String>,
    controllable: bool,
    /// The saved rule that applies to it, if any.
    rule: Option<Rule>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Scope {
    /// Save a rule, applied by the watcher now and at every launch.
    Always,
    /// Move this one process, saving nothing.
    Once,
}

pub enum Action {
    Lasso(Scope, String),
    OpenPicker(Scope),
    RemoveRule,
}

impl Target {
    pub fn new(pid: i32, name: &str, rules_path: &Path) -> Self {
        let mut names = process::names(pid);
        if names.is_empty() {
            names.push(name.to_string());
        }
        // The first matching rule wins, so that is the one to edit, even if it
        // was saved under another of the process's names.
        let rule = Rules::load(rules_path).ok().and_then(|r| {
            r.rules
                .into_iter()
                .find(|r| process::matches(&names, &r.app))
        });
        Self {
            pid,
            app: rule.as_ref().map_or(name, |r| &r.app).to_string(),
            names,
            controllable: process::controllable(pid),
            rule,
        }
    }

    pub fn apply(&self, scope: Scope, cores: &str, path: &Path, topology: &Topology) -> Outcome {
        let cpus = topology.resolve(cores)?;
        let list = format_list(&cpus);
        match scope {
            Scope::Always => {
                let mut rules = Rules::load(path)?;
                rules.set(&self.app, cores);
                rules.save(path)?;
                Ok(format!("{} will always run on cores {list}", self.app))
            }
            Scope::Once => {
                // The PID may have been reused since the menu was opened.
                if !process::names(self.pid)
                    .iter()
                    .any(|n| self.names.contains(n))
                {
                    return Err(format!("{} has exited", self.app));
                }
                process::set_affinity(self.pid, &cpus)
                    .map_err(|e| format!("cannot move {}: {e}", self.app))?;
                Ok(format!(
                    "Moved {} (PID {}) to cores {list}",
                    self.app, self.pid
                ))
            }
        }
    }

    pub fn remove_rule(&self, path: &Path) -> Outcome {
        let mut rules = Rules::load(path)?;
        rules.remove(&self.app);
        rules.save(path)?;
        Ok(format!("Removed the rule for {}", self.app))
    }
}

/// A message for the user: what was done, or why it failed.
pub type Outcome = Result<String, String>;

pub fn show(ui: &mut Ui, target: &Target, topology: &Topology) -> Option<Action> {
    let mut action = None;
    ui.label(RichText::new(&target.app).strong());
    if !target.controllable {
        ui.weak("Belongs to another user or the system");
        return None;
    }
    if let Some(rule) = &target.rule {
        ui.weak(format!("Always runs on {}", rule.cores));
    }
    ui.separator();
    for (scope, label) in [
        (Scope::Always, "Always run on"),
        (Scope::Once, "Move for now to"),
    ] {
        ui.menu_button(label, |ui| {
            for (spec, label) in choices(topology) {
                if ui.button(label).clicked() {
                    action = Some(Action::Lasso(scope, spec));
                }
            }
            ui.separator();
            if ui.button("Choose cores…").clicked() {
                action = Some(Action::OpenPicker(scope));
            }
        });
    }
    if target.rule.is_some() {
        ui.separator();
        if ui.button("Remove rule").clicked() {
            action = Some(Action::RemoveRule);
        }
    }
    if action.is_some() {
        ui.close();
    }
    action
}

/// Core groups as (spec, label), without different names for the same cores.
fn choices(topology: &Topology) -> Vec<(String, String)> {
    let mut seen: Vec<&CpuSet> = Vec::new();
    let mut choices = Vec::new();
    let others = topology.groups.keys().map(String::as_str);
    let others = others.filter(|n| !["vcache", "all"].contains(n));
    for name in ["vcache"].into_iter().chain(others).chain(["all"]) {
        let Some(cpus) = topology.groups.get(name) else {
            continue;
        };
        if seen.contains(&cpus) {
            continue;
        }
        seen.push(cpus);
        let label = match name {
            "vcache" => "V-Cache cores".to_string(),
            "all" => "All cores".to_string(),
            "pcores" => "P-cores".to_string(),
            "ecores" => "E-cores".to_string(),
            other => other.to_uppercase(),
        };
        choices.push((name.to_string(), format!("{label} ({})", format_list(cpus))));
    }
    choices
}

/// The window for picking individual cores.
pub struct Picker {
    pub target: Target,
    pub scope: Scope,
    cores: CpuSet,
}

pub enum PickerResult {
    Open,
    Cancelled,
    Chosen(String),
}

impl Picker {
    pub fn new(target: Target, scope: Scope, topology: &Topology) -> Self {
        // Start from the current cores, or from none if it is not restricted.
        let cores = process::affinity(target.pid)
            .ok()
            .filter(|c| *c != topology.online)
            .unwrap_or_default();
        Self {
            target,
            scope,
            cores,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, groups: &[(String, Vec<usize>)]) -> PickerResult {
        let mut result = PickerResult::Open;
        let mut open = true;
        let title = match self.scope {
            Scope::Always => format!("Always run {} on", self.target.app),
            Scope::Once => format!("Move {} for now to", self.target.app),
        };
        egui::Window::new(title)
            .id(egui::Id::unique("core-picker"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                for (name, cpus) in groups {
                    if !name.is_empty() {
                        ui.label(name);
                    }
                    egui::Grid::new(name).show(ui, |ui| {
                        for (i, cpu) in cpus.iter().enumerate() {
                            let mut on = self.cores.contains(cpu);
                            if ui.checkbox(&mut on, cpu.to_string()).changed() {
                                if on {
                                    self.cores.insert(*cpu);
                                } else {
                                    self.cores.remove(cpu);
                                }
                            }
                            if i % 8 == 7 {
                                ui.end_row();
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    let apply = egui::Button::new("Apply");
                    if ui.add_enabled(!self.cores.is_empty(), apply).clicked() {
                        result = PickerResult::Chosen(format_list(&self.cores));
                    }
                    if ui.button("Cancel").clicked() {
                        result = PickerResult::Cancelled;
                    }
                });
            });
        if !open {
            result = PickerResult::Cancelled;
        }
        result
    }
}
