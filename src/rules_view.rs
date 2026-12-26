//! The Saved rules tab: every rule, whether or not its app is running.

use crate::lasso_menu::{self, Action, Scope, Target};
use crate::priority::Priority;
use crate::process;
use crate::rules::Rule;
use crate::stats::AppGroup;
use crate::topology::Topology;
use eframe::egui::{self, Align, Layout, Ui};
use egui_extras::{Column, TableBuilder};

/// Returns the change the user asked for, if any.
pub fn show(
    ui: &mut Ui,
    rules: &[&Rule],
    apps: &[AppGroup],
    topology: &Topology,
    games: Option<&str>,
) -> Option<(Target, Action)> {
    let mut change = None;
    TableBuilder::new(ui)
        .id_salt("saved-rules")
        .striped(true)
        .auto_shrink(false)
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::remainder().at_least(90.0).clip(true))
        .column(Column::exact(115.0).clip(true))
        .column(Column::exact(60.0))
        .column(Column::exact(75.0))
        .column(Column::exact(100.0).clip(true))
        .column(Column::exact(70.0))
        .header(24.0, |mut header| {
            for title in ["App", "Always runs on", "Enforce", "Priority", "Now", ""] {
                header.col(|ui| {
                    ui.strong(title);
                });
            }
        })
        .body(|body| {
            body.rows(26.0, rules.len(), |mut row| {
                let rule = rules[row.index()];
                let mut act = |action| {
                    change = Some((Target::saved(rule, topology), action));
                };
                row.col(|ui| {
                    ui.add(egui::Label::new(&rule.app).truncate());
                });
                row.col(|ui| {
                    let menu = ui.menu_button(rule.cores_label(), |ui| {
                        let chosen = lasso_menu::core_choices(ui, topology, games, Scope::Always);
                        if let Some(action) = chosen {
                            act(action);
                            ui.close();
                        }
                        // Without a priority, this would be removing the rule.
                        if rule.cores.is_some() && rule.priority.is_some() {
                            ui.separator();
                            if ui.button("Any (no limit)").clicked() {
                                act(Action::ClearCores);
                                ui.close();
                            }
                        }
                    });
                    menu.response.on_hover_text("Change the cores");
                });
                row.col(|ui| {
                    let mut enforce = rule.enforce;
                    let tick = egui::Checkbox::without_text(&mut enforce);
                    let tick = ui.add_enabled(rule.cores.is_some(), tick);
                    if tick.on_hover_text(lasso_menu::ENFORCE_HINT).changed() {
                        act(Action::Enforce(enforce));
                    }
                });
                row.col(|ui| {
                    ui.menu_button(Priority::label(rule.priority), |ui| {
                        if let Some(action) = lasso_menu::priority_choices(ui, rule.priority) {
                            act(action);
                            ui.close();
                        }
                    });
                });
                row.col(|ui| {
                    if topology.check(rule.cores.as_deref()).is_err() {
                        let color = ui.visuals().warn_fg_color;
                        ui.colored_label(color, "Not on this CPU").on_hover_text(
                            "This CPU does not have these cores, so that part of the rule does nothing here.",
                        );
                        return;
                    }
                    ui.weak(match running(rule, apps) {
                        0 => "Not running".to_string(),
                        1 => "1 process".to_string(),
                        n => format!("{n} processes"),
                    });
                });
                row.col(|ui| {
                    if ui.button("Remove").clicked() {
                        act(Action::RemoveRule);
                    }
                });
            });
        });
    change
}

fn running(rule: &Rule, apps: &[AppGroup]) -> usize {
    let processes = apps.iter().flat_map(|a| &a.processes);
    processes
        .filter(|p| process::matches(&p.names, &rule.app))
        .count()
}
