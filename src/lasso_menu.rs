//! Lassoing a process from the window: the right-click menu and core picker.

use crate::charts::CoreGroup;
use crate::moved;
use crate::priority::Priority;
use crate::process;
use crate::rules::{Rule, Rules};
use crate::theme;
use crate::topology::{CpuSet, Topology, format_list, label};
use eframe::egui::{self, RichText, Ui, vec2};
use std::path::Path;

/// The app or process that was right-clicked. Kept separately from the table, whose
/// rows move while the menu is open.
#[derive(Clone)]
pub struct Target {
    /// The one process to act on, or None for every process of the app.
    pub pid: Option<i32>,
    /// Name it has in the table.
    pub name: String,
    /// Name a rule is saved under.
    app: String,
    names: Vec<String>,
    controllable: bool,
    /// Where the core picker takes its starting selection from.
    cores: Option<CpuSet>,
    /// The saved rule that applies to it, if any.
    rule: Option<Rule>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Scope {
    /// Save a rule, applied by the watcher now and at every launch.
    Always,
    /// Move what is running now, saving nothing.
    Once,
}

pub enum Action {
    Lasso(Scope, String),
    OpenPicker(Scope),
    RemoveRule,
    /// Turn enforcement of the saved rule on or off.
    Enforce(bool),
    Priority(Option<Priority>),
    /// Drop the cores from the saved rule but keep the rest.
    ClearCores,
}

impl Target {
    pub fn process(pid: i32, name: &str, rules_path: &Path) -> Self {
        Self::new(Some(pid), pid, name, rules_path)
    }

    /// `pids` are the app's processes, of which there must be at least one.
    pub fn app(pids: &[i32], name: &str, rules_path: &Path) -> Self {
        // Some may belong to other users; describe one that can be moved.
        let own = pids.iter().find(|p| process::controllable(**p));
        Self::new(None, *own.unwrap_or(&pids[0]), name, rules_path)
    }

    /// The app of a saved rule, which may not be running.
    pub fn saved(rule: &Rule, topology: &Topology) -> Self {
        Self {
            pid: None,
            name: rule.app.clone(),
            app: rule.app.clone(),
            names: vec![rule.app.clone()],
            controllable: true,
            cores: rule.cores.as_ref().and_then(|c| topology.resolve(c).ok()),
            rule: Some(rule.clone()),
        }
    }

    fn new(only: Option<i32>, pid: i32, name: &str, rules_path: &Path) -> Self {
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
            pid: only,
            name: name.to_string(),
            app: rule.as_ref().map_or(name, |r| &r.app).to_string(),
            names,
            controllable: process::controllable(pid),
            cores: process::affinity(pid).ok(),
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
                moved::forget(&self.app)?;
                Ok(format!("{} will always run on cores {list}", self.app))
            }
            Scope::Once => match self.pid {
                Some(pid) => self.move_process(pid, &cpus),
                None => self.move_app(&cpus),
            },
        }
    }

    fn move_process(&self, pid: i32, cpus: &CpuSet) -> Outcome {
        // The PID may have been reused since the menu was opened.
        let names = process::names(pid);
        if !names.iter().any(|n| self.names.contains(n)) {
            return Err(format!("{} has exited", self.name));
        }
        moved::remember(&[pid])?;
        process::set_affinity(pid, cpus).map_err(|e| format!("cannot move {}: {e}", self.name))?;
        let list = format_list(cpus);
        Ok(format!("Moved {} (PID {pid}) to cores {list}", self.name))
    }

    /// Looks the processes up again, as they come and go while the menu is open.
    fn move_app(&self, cpus: &CpuSet) -> Outcome {
        let mut pids =
            process::controllable_pids().map_err(|e| format!("cannot read /proc: {e}"))?;
        pids.retain(|pid| process::display_name(&process::names(*pid)) == self.name);
        moved::remember(&pids)?;
        let mut moved = 0;
        for pid in pids {
            match process::set_affinity(pid, cpus) {
                Ok(()) => moved += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot move {} (PID {pid}): {e}", self.name)),
            }
        }
        if moved == 0 {
            return Err(format!("{} has exited", self.name));
        }
        let list = format_list(cpus);
        Ok(format!(
            "Moved {} ({moved} processes) to cores {list}",
            self.name
        ))
    }

    pub fn set_enforce(&self, enforce: bool, path: &Path) -> Outcome {
        let mut rules = Rules::load(path)?;
        if !rules.set_enforce(&self.app, enforce) {
            return Err(format!("no rule for {}", self.app));
        }
        rules.save(path)?;
        if enforce {
            moved::forget(&self.app)?;
            Ok(format!("{} will be kept on its cores", self.app))
        } else {
            Ok(format!("{} will only be moved when it starts", self.app))
        }
    }

    pub fn set_priority(&self, priority: Option<Priority>, path: &Path) -> Outcome {
        let mut rules = Rules::load(path)?;
        rules.set_priority(&self.app, priority);
        rules.save(path)?;
        let level = Priority::label(priority).to_lowercase();
        Ok(format!("{} will always have {level} priority", self.app))
    }

    pub fn clear_cores(&self, path: &Path) -> Outcome {
        let mut rules = Rules::load(path)?;
        rules.clear_cores(&self.app);
        rules.save(path)?;
        Ok(format!("{} can use any core again", self.app))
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

pub const ENFORCE_HINT: &str = "Keeps checking the app and puts it back if the app itself or \
    another tool, such as GameMode, changes its cores. Moving it for now still works.";

/// `games` is the core group to mark as recommended for games, if any.
pub fn show(
    ui: &mut Ui,
    target: &Target,
    topology: &Topology,
    games: Option<&str>,
) -> Option<Action> {
    let mut action = None;
    let title = match target.pid {
        Some(pid) => format!("{} (PID {pid})", target.name),
        None => target.name.clone(),
    };
    theme::roomy_menu(ui);
    theme::menu_text(ui, theme::bold(title));
    if !target.controllable {
        theme::menu_text(
            ui,
            RichText::new("Belongs to another user or the system").weak(),
        );
        return None;
    }
    if let Some(rule) = &target.rule {
        theme::menu_text(
            ui,
            RichText::new(format!("Rule: {}", rule.summary())).weak(),
        );
    }
    ui.separator();
    for (scope, label) in [
        (Scope::Always, "Always run on"),
        (Scope::Once, "Move for now to"),
    ] {
        ui.menu_button(label, |ui| {
            action = action.take().or(core_choices(ui, topology, games, scope));
        });
    }
    ui.menu_button("Priority", |ui| {
        let current = target.rule.as_ref().and_then(|r| r.priority);
        action = action.take().or(priority_choices(ui, current));
    });
    if let Some(rule) = &target.rule {
        ui.separator();
        let mut enforce = rule.enforce;
        let tick = egui::Checkbox::new(&mut enforce, "Enforce cores");
        let tick = ui.add_enabled(rule.cores.is_some(), tick);
        if tick.on_hover_text(ENFORCE_HINT).changed() {
            action = Some(Action::Enforce(enforce));
        }
        if ui.button("Remove rule").clicked() {
            action = Some(Action::RemoveRule);
        }
    }
    if action.is_some() {
        ui.close();
    }
    action
}

pub fn priority_choices(ui: &mut Ui, current: Option<Priority>) -> Option<Action> {
    theme::roomy_menu(ui);
    let mut action = None;
    for (priority, hint) in [
        (
            Some(Priority::High),
            "Gets most of the CPU time when other apps want the same cores. Programs it \
             started, or was started with, such as a game and Steam, are raised together.",
        ),
        (None, "Shares the CPU equally with other apps."),
        (
            Some(Priority::Low),
            "Steps back when other apps want the same cores, and still runs at full speed \
             when they don't.",
        ),
    ] {
        let choice = ui.selectable_label(current == priority, Priority::label(priority));
        if choice.on_hover_text(hint).clicked() {
            action = Some(Action::Priority(priority));
        }
    }
    action
}

/// The core groups as menu entries, and one for choosing single cores.
pub fn core_choices(
    ui: &mut Ui,
    topology: &Topology,
    games: Option<&str>,
    scope: Scope,
) -> Option<Action> {
    theme::roomy_menu(ui);
    let mut action = None;
    for (spec, label) in choices(topology) {
        let mut button = match theme::palette(ui).group(&spec) {
            Some(color) => egui::Button::new((theme::dot(color), label)),
            None => egui::Button::new(label),
        };
        if games == Some(spec.as_str()) {
            button = button.shortcut_text("Best for games");
        }
        let button = ui.add(button);
        if ["3dcache", "3dcache-nz", "freq"].contains(&spec.as_str()) {
            // Beside the menu, so it does not cover the other choices.
            let mut tip = egui::Tooltip::for_enabled(&button).gap(12.0);
            tip.popup = tip.popup.align(egui::RectAlign::RIGHT_START);
            tip.show(|ui| {
                ui.set_max_width(340.0);
                match spec.as_str() {
                    "3dcache" => explain_cache(ui),
                    "freq" => explain_freq(ui),
                    _ => explain_nz(ui, topology),
                }
            });
        }
        if button.clicked() {
            action = Some(Action::Lasso(scope, spec));
        }
    }
    ui.separator();
    if ui.button("Choose cores…").clicked() {
        action = Some(Action::OpenPicker(scope));
    }
    action
}

fn explain_cache(ui: &mut Ui) {
    ui.label(theme::bold("3D Cache"));
    ui.label(
        "The cores with the extra-large L3 cache. Most games run best here, because \
         they keep reusing more data than a normal cache can hold.",
    );
}

fn explain_freq(ui: &mut Ui) {
    ui.label(theme::bold("Freq"));
    ui.label(
        "The cores that reach higher clock speeds but have a normal-sized cache. Good \
         for browsers, chat, recording and most other work, and for the few games that \
         gain more from speed than from cache.",
    );
}

/// Hover text for the 3D Cache - NZ choice.
fn explain_nz(ui: &mut Ui, topology: &Topology) {
    let (cache, nz) = (&topology.groups["3dcache"], &topology.groups["3dcache-nz"]);
    let skipped: CpuSet = cache.difference(nz).copied().collect();
    ui.label(theme::bold("3D Cache - NZ (non-zero)"));
    ui.label(format!(
        "Every 3D Cache core except the first one. The app runs on CPUs {} and stays off {}.",
        format_list(nz),
        format_list(&skipped)
    ));
    ui.add_space(4.0);
    ui.label(theme::bold("Why it exists"));
    ui.label(
        "Some games have better 1% lows when kept off the first core, where Windows \
         tends to run background work. Windows calls it CPU 0-1.",
    );
    ui.add_space(4.0);
    ui.label(
        "Linux usually spreads that work out, and the game gets one core less, so \
         compare it with plain 3D Cache.",
    );
}

/// Core groups as (spec, label), without different names for the same cores.
fn choices(topology: &Topology) -> Vec<(String, String)> {
    let mut seen: Vec<&CpuSet> = Vec::new();
    let mut choices = Vec::new();
    let others = topology.groups.keys().map(String::as_str);
    let others = others.filter(|n| !["3dcache", "3dcache-nz", "freq", "all"].contains(n));
    let first = ["3dcache", "3dcache-nz", "freq"];
    for name in first.into_iter().chain(others).chain(["all"]) {
        let Some(cpus) = topology.groups.get(name) else {
            continue;
        };
        if seen.contains(&cpus) {
            continue;
        }
        seen.push(cpus);
        choices.push((
            name.to_string(),
            format!("{} ({})", label(name), format_list(cpus)),
        ));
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
        let cores = target
            .cores
            .clone()
            .filter(|c| *c != topology.online)
            .unwrap_or_default();
        Self {
            target,
            scope,
            cores,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, groups: &[CoreGroup]) -> PickerResult {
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
                for group in groups {
                    ui.horizontal(|ui| {
                        ui.label(theme::bold(&group.title));
                        let all = group.cpus.iter().all(|c| self.cores.contains(c));
                        let toggle = if all { "Clear" } else { "Select all" };
                        if ui.small_button(toggle).clicked() {
                            for cpu in &group.cpus {
                                match all {
                                    true => self.cores.remove(cpu),
                                    false => self.cores.insert(*cpu),
                                };
                            }
                        }
                    });
                    core_tiles(ui, group, &mut self.cores);
                    ui.add_space(8.0);
                }
                ui.horizontal(|ui| {
                    let apply = theme::primary(ui, "Apply");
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

/// A button for each core, filled in when it is selected.
fn core_tiles(ui: &mut Ui, group: &CoreGroup, cores: &mut CpuSet) {
    let colors = theme::palette(ui);
    let color = group.spec.as_deref().and_then(|s| colors.group(s));
    let fill = color.unwrap_or(colors.cache).gamma_multiply(0.45);
    egui::Grid::new(&group.cpus)
        .spacing(vec2(5.0, 5.0))
        .show(ui, |ui| {
            for (i, cpu) in group.cpus.iter().enumerate() {
                let on = cores.contains(cpu);
                let mut tile = egui::Button::new(cpu.to_string()).min_size(vec2(40.0, 30.0));
                if on {
                    tile = tile.fill(fill);
                }
                let tile = ui.add(tile);
                tile.widget_info(|| {
                    let name = format!("Core {cpu}");
                    egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, name)
                });
                if tile.clicked() {
                    match on {
                        true => cores.remove(cpu),
                        false => cores.insert(*cpu),
                    };
                }
                if i % 8 == 7 {
                    ui.end_row();
                }
            }
        });
}
