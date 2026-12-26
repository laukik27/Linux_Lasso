//! The Rules menu: importing, exporting and adding starter rules.

use crate::cpu_defaults::{self, CpuDefaults, Role, StarterRule};
use crate::lasso_menu::Outcome;
use crate::rules::Rules;
use crate::theme;
use crate::topology::{Topology, label};
use eframe::egui::{self, Ui};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;

#[derive(Clone, Copy)]
enum Job {
    Import,
    Export,
}

/// A file chosen for import, waiting for the user to say what to do with it.
struct Prompt {
    file: PathBuf,
    rules: Rules,
}

/// The starter rules being offered, each with whether it is ticked.
struct Starters {
    cpu: &'static CpuDefaults,
    rules: Vec<(StarterRule, bool)>,
}

#[derive(Default)]
pub struct ConfigMenu {
    /// The open file dialog. It runs on its own thread so the window keeps
    /// updating, and sends None if it is cancelled.
    dialog: Option<(Job, Receiver<Option<PathBuf>>)>,
    prompt: Option<Prompt>,
    starters: Option<Starters>,
}

impl ConfigMenu {
    /// `cpu` is given only if its defaults can be used.
    pub fn button(&mut self, ui: &mut Ui, cpu: Option<&'static CpuDefaults>, rules_path: &Path) {
        let idle = self.dialog.is_none() && self.prompt.is_none() && self.starters.is_none();
        ui.add_enabled_ui(idle, |ui| {
            theme::dropdown(ui, None, "Rules", |ui| {
                theme::roomy_menu(ui);
                let starters = ui.add_enabled(cpu.is_some(), egui::Button::new("Starter rules…"));
                let starters = starters.on_disabled_hover_text(
                    "Available on the Ryzen 9 7900X3D, 7950X3D, 9900X3D and 9950X3D",
                );
                if let (true, Some(cpu)) = (starters.clicked(), cpu) {
                    let current = Rules::load(rules_path).unwrap_or_default();
                    let rules = cpu_defaults::starter_rules(&current).into_iter();
                    let rules = rules.map(|r| {
                        let ticked = r.found && !r.has_rule;
                        (r, ticked)
                    });
                    let rules = rules.collect();
                    self.starters = Some(Starters { cpu, rules });
                }
                ui.separator();
                if ui.button("Import…").clicked() {
                    self.open_dialog(ui.ctx(), Job::Import);
                }
                if ui.button("Export…").clicked() {
                    self.open_dialog(ui.ctx(), Job::Export);
                }
            });
        });
    }

    fn open_dialog(&mut self, ctx: &egui::Context, job: Job) {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let dialog = rfd::FileDialog::new().add_filter("Linux Lasso rules", &["toml"]);
            let file = match job {
                Job::Import => dialog.set_title("Import rules").pick_file(),
                Job::Export => dialog
                    .set_title("Export rules")
                    .set_file_name("linux-lasso-rules.toml")
                    .save_file(),
            };
            // Fails only if the window has closed meanwhile.
            let _ = sender.send(file);
            ctx.request_repaint();
        });
        self.dialog = Some((job, receiver));
    }

    /// Handles a finished file dialog and shows the import question. Returns
    /// a message when something was done or failed.
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        rules_path: &Path,
        topology: &Topology,
    ) -> Option<Outcome> {
        if let Some((job, receiver)) = &self.dialog {
            let job = *job;
            let chosen = match receiver.try_recv() {
                Ok(file) => file,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => None,
            };
            self.dialog = None;
            if let Some(file) = chosen
                && let Err(outcome) = self.chosen(job, file, rules_path)
            {
                return Some(outcome);
            }
        }
        self.show_starters(ctx, rules_path)
            .or_else(|| self.show_prompt(ctx, rules_path, topology))
    }

    /// Ok means the import question is now open; Err carries a final outcome.
    fn chosen(&mut self, job: Job, file: PathBuf, rules_path: &Path) -> Result<(), Outcome> {
        match job {
            Job::Import => {
                let rules = Rules::read_export(&file).map_err(Err)?;
                self.prompt = Some(Prompt { file, rules });
                Ok(())
            }
            Job::Export => Err(Rules::load(rules_path).and_then(|rules| {
                rules.export(&file)?;
                Ok(format!(
                    "Exported {} to {}",
                    count(rules.rules.len()),
                    file.display()
                ))
            })),
        }
    }

    fn show_starters(&mut self, ctx: &egui::Context, rules_path: &Path) -> Option<Outcome> {
        let starters = self.starters.as_mut()?;
        let cpu = starters.cpu;
        let (mut add, mut cancelled, mut open) = (false, false, true);
        egui::Window::new("Starter rules")
            .id(egui::Id::unique("starter-rules"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        for (role, title) in [
                            (Role::Games, "Game launchers"),
                            (Role::Background, "Everyday apps"),
                        ] {
                            let title = format!("{title}: always on {}", label(cpu.cores(role)));
                            ui.label(theme::bold(title));
                            ui.weak(match role {
                                Role::Games => {
                                    "Games start on the same cores as their launcher, so this \
                                     covers them too, unless they have their own rule."
                                }
                                Role::Background => "Keeps them off the cores your games use.",
                            });
                            starter_list(ui, &mut starters.rules, role);
                            ui.add_space(8.0);
                        }
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let any = starters.rules.iter().any(|(_, ticked)| *ticked);
                    let button = theme::primary(ui, "Add ticked rules");
                    add = ui.add_enabled(any, button).clicked();
                    cancelled = ui.button("Cancel").clicked();
                });
            });
        if add {
            let starters = self.starters.take()?;
            let chosen = starters.rules.iter().filter(|r| r.1).map(|r| &r.0);
            let apps = chosen.clone().count();
            let added = cpu_defaults::to_rules(chosen, cpu).import_into(rules_path, false);
            let what = if apps == 1 { "app" } else { "apps" };
            return Some(added.map(|()| format!("Added starter rules for {apps} {what}")));
        }
        if cancelled || !open {
            self.starters = None;
        }
        None
    }

    fn show_prompt(
        &mut self,
        ctx: &egui::Context,
        rules_path: &Path,
        topology: &Topology,
    ) -> Option<Outcome> {
        let prompt = self.prompt.as_ref()?;
        // None is undecided, otherwise whether to replace the current rules.
        let mut replace = None;
        let mut cancelled = false;
        let mut open = true;
        egui::Window::new("Import rules")
            .id(egui::Id::unique("import-prompt"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                let name = prompt.file.file_name().unwrap_or_default();
                let total = count(prompt.rules.rules.len());
                ui.label(format!("{} contains {total}:", name.to_string_lossy()));
                egui::ScrollArea::vertical()
                    .max_height(200.0)
                    .show(ui, |ui| {
                        egui::Grid::new("imported-rules")
                            .striped(true)
                            .show(ui, |ui| {
                                for rule in &prompt.rules.rules {
                                    ui.label(&rule.app);
                                    ui.label(rule.summary());
                                    if topology.check(rule.cores.as_deref()).is_err() {
                                        let color = ui.visuals().warn_fg_color;
                                        ui.colored_label(color, "Cores not on this CPU");
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                ui.add_space(6.0);
                ui.weak(
                    "Adding keeps your other rules and updates apps that are in both. \
                     Replacing removes all your current rules first. Either way, your \
                     current rules are backed up.",
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add(theme::primary(ui, "Add to my rules")).clicked() {
                        replace = Some(false);
                    }
                    if ui.button("Replace my rules").clicked() {
                        replace = Some(true);
                    }
                    cancelled = ui.button("Cancel").clicked();
                });
            });
        if let Some(replace) = replace {
            let prompt = self.prompt.take()?;
            let total = count(prompt.rules.rules.len());
            return Some(
                prompt
                    .rules
                    .import_into(rules_path, replace)
                    .map(|()| format!("Imported {total}")),
            );
        }
        if cancelled || !open {
            self.prompt = None;
        }
        None
    }
}

fn starter_list(ui: &mut Ui, rules: &mut [(StarterRule, bool)], role: Role) {
    egui::Grid::new(("starter-rules", role == Role::Games))
        .num_columns(2)
        .min_col_width(180.0)
        .show(ui, |ui| {
            for (rule, ticked) in rules.iter_mut().filter(|r| r.0.role == role) {
                let tick = egui::Checkbox::new(ticked, rule.name);
                ui.add_enabled(!rule.has_rule, tick);
                ui.weak(match (rule.has_rule, rule.found) {
                    (true, _) => "You already have a rule",
                    (false, true) => "",
                    (false, false) => "Not found on this PC",
                });
                ui.end_row();
            }
        });
}

pub fn count(rules: usize) -> String {
    match rules {
        1 => "1 rule".to_string(),
        n => format!("{n} rules"),
    }
}
