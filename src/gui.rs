//! The window: load per core on top, running processes below.

use crate::daemon;
use crate::lasso_menu::{self, Action, Outcome, Picker, PickerResult, Target};
use crate::stats::{self, Sampler, SortKey};
use crate::topology::{self, CpuSet, Topology};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, RichText, Sense, Ui, pos2,
    vec2,
};
use egui_extras::{Column, TableBuilder};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);
const CHART_HEIGHT: f32 = 150.0;

struct App {
    topology: Arc<Topology>,
    sampler: Sampler,
    sampled: Instant,
    sample_error: Option<String>,
    sort_key: SortKey,
    ascending: bool,
    watcher: Arc<Watcher>,
    rules_path: PathBuf,
    /// The process whose right-click menu was opened last.
    target: Option<Target>,
    picker: Option<Picker>,
    /// Result of the last change, shown above the table.
    outcome: Option<Outcome>,
}

/// State shared with the watcher thread.
#[derive(Default)]
struct Watcher {
    active: AtomicBool,
    error: Mutex<Option<String>>,
}

pub fn run(rules_path: PathBuf, topology: Topology) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("linux-lasso")
            .with_inner_size([960.0, 720.0])
            .with_min_inner_size([560.0, 400.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Linux Lasso",
        options,
        Box::new(move |_| Ok(Box::new(App::new(rules_path, topology)))),
    )
    .map_err(|e| format!("cannot open the window: {e} (see `linux-lasso --help` for commands)"))
}

impl App {
    fn new(rules_path: PathBuf, topology: Topology) -> Self {
        let topology = Arc::new(topology);
        let watcher = Arc::new(Watcher::default());
        thread::spawn({
            let (topology, watcher) = (topology.clone(), watcher.clone());
            let rules_path = rules_path.clone();
            move || {
                if let Err(e) = daemon::run(&rules_path, &topology, &watcher.active) {
                    *watcher.error.lock().unwrap() = Some(e);
                }
            }
        });
        let mut app = Self {
            topology,
            sampler: Sampler::default(),
            sampled: Instant::now(),
            sample_error: None,
            sort_key: SortKey::Load,
            ascending: false,
            watcher,
            rules_path,
            target: None,
            picker: None,
            outcome: None,
        };
        // Load needs two samples, so take both now rather than open on zeros.
        app.sample();
        thread::sleep(Duration::from_millis(200));
        app.sample();
        app
    }

    fn sample(&mut self) {
        self.sample_error = self.sampler.sample().err().map(|e| e.to_string());
        self.sampled = Instant::now();
        self.sort();
    }

    fn sort(&mut self) {
        stats::sort(&mut self.sampler.processes, self.sort_key, self.ascending);
    }

    fn sort_header(&mut self, ui: &mut Ui, label: &str, key: SortKey, hint: &str) {
        let selected = self.sort_key == key;
        let button = egui::Button::new(RichText::new(label).strong()).frame(false);
        let clicked = ui.add(button).on_hover_text(hint).clicked();
        if selected {
            sort_arrow(ui, self.ascending);
        }
        if clicked {
            // A new column starts in its useful direction: A to Z, busiest first.
            self.ascending = if selected {
                !self.ascending
            } else {
                key == SortKey::Name
            };
            self.sort_key = key;
            self.sort();
        }
    }

    fn summary(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let loads = &self.sampler.core_load;
            let average = loads.values().sum::<f32>() / loads.len().max(1) as f32;
            ui.heading("Core load");
            ui.weak(format!("{average:.0}% average"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(e) = &*self.watcher.error.lock().unwrap() {
                    ui.colored_label(ui.visuals().error_fg_color, format!("Watcher failed: {e}"));
                } else if self.watcher.active.load(Ordering::Relaxed) {
                    ui.weak("Rules applied by this window");
                } else {
                    ui.weak("Rules applied by the background service");
                }
            });
        });
        if let Some(e) = &self.sample_error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("Cannot read load: {e}"),
            );
        }
    }

    /// Labelled sets of cores that share an L3 cache, or one unlabelled set.
    fn core_groups(&self) -> Vec<(String, Vec<usize>)> {
        if self.topology.l3.len() > 1 {
            let groups = &self.topology.groups;
            let label = |(i, (cpus, kib)): (usize, &(CpuSet, u64))| {
                let within = |g: &str| groups.get(g).is_some_and(|g| cpus.is_subset(g));
                let name = ["3dcache", "freq"].into_iter().find(|g| within(g));
                let name = topology::label(name.unwrap_or(&format!("ccd{i}")));
                let name = format!("{name} ({} MB L3)", kib / 1024);
                (name, cpus.iter().copied().collect())
            };
            self.topology.l3.iter().enumerate().map(label).collect()
        } else {
            vec![(
                String::new(),
                self.topology.online.iter().copied().collect(),
            )]
        }
    }

    /// One bar per logical CPU, with cores that share an L3 cache side by side.
    fn chart(&self, ui: &mut Ui) {
        const AXIS: f32 = 40.0;
        const LABELS: f32 = 18.0;
        const GROUP_GAP: f32 = 20.0;

        let groups = self.core_groups();
        let dark = ui.visuals().dark_mode;
        let pick =
            |light, dark_rgb| Color32::from_hex(if dark { dark_rgb } else { light }).unwrap();
        let bar_color = pick("#257de0", "#338ced");
        let grid = pick("#e7e7e7", "#303030");
        let ink = pick("#666666", "#9c9c9c");
        let font = FontId::proportional(11.0);

        let (area, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), CHART_HEIGHT), Sense::hover());
        let plot = Rect::from_min_max(area.min + vec2(AXIS, LABELS), area.max - vec2(0.0, LABELS));
        let painter = ui.painter_at(area);
        for percent in [0, 50, 100] {
            let y = plot.bottom() - plot.height() * percent as f32 / 100.0;
            painter.hline(plot.x_range(), y, (1.0, grid));
            let at = pos2(plot.left() - 6.0, y);
            painter.text(
                at,
                Align2::RIGHT_CENTER,
                format!("{percent}%"),
                font.clone(),
                ink,
            );
        }

        let count: usize = groups.iter().map(|g| g.1.len()).sum();
        let gaps = GROUP_GAP * (groups.len() - 1) as f32;
        let slot = (plot.width() - gaps) / count.max(1) as f32;
        let bar = (slot - 2.0).clamp(1.0, 24.0);
        // Thin the core numbers out when there is no room for each.
        let label_every = (18.0 / slot).ceil().max(1.0) as usize;

        let mut left = plot.left();
        for (name, cpus) in &groups {
            let at = pos2(left, area.top());
            painter.text(at, Align2::LEFT_TOP, name, font.clone(), ink);
            for (i, cpu) in cpus.iter().enumerate() {
                let x = left + slot * i as f32;
                let center = x + slot / 2.0;
                let load = self.sampler.core_load.get(cpu).copied().unwrap_or(0.0);
                let height = plot.height() * load / 100.0;
                let rect = Rect::from_min_max(
                    pos2(center - bar / 2.0, plot.bottom() - height),
                    pos2(center + bar / 2.0, plot.bottom()),
                );
                let radius = CornerRadius {
                    nw: 4,
                    ne: 4,
                    sw: 0,
                    se: 0,
                };
                // The whole column reacts to the pointer, not just the bar.
                let column = Rect::from_x_y_ranges(x..=x + slot, plot.y_range());
                let hover = ui.interact(column, ui.scope_id().with(("core", *cpu)), Sense::hover());
                if hover.hovered() {
                    painter.rect_filled(column, 0.0, grid);
                }
                painter.rect_filled(rect, radius, bar_color);
                hover.on_hover_text(format!("Core {cpu}: {load:.0}%"));
                if i % label_every == 0 {
                    let at = pos2(center, area.bottom());
                    painter.text(at, Align2::CENTER_BOTTOM, cpu, font.clone(), ink);
                }
            }
            left += slot * cpus.len() as f32 + GROUP_GAP;
        }
    }

    fn process_table(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Running processes");
            ui.weak(self.sampler.processes.len().to_string());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match &self.outcome {
                    None => ui.weak("Right-click a process to lasso it"),
                    Some(Ok(done)) => ui.label(done),
                    Some(Err(e)) => ui.colored_label(ui.visuals().error_fg_color, e),
                };
            });
        });
        let mut action = None;
        let row_ctx = &ui.ctx().clone();
        let right = Layout::right_to_left(Align::Center);
        TableBuilder::new(ui)
            .striped(true)
            .sense(Sense::click())
            .auto_shrink(false)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::remainder().at_least(160.0).clip(true))
            .column(Column::exact(80.0))
            .column(Column::exact(100.0))
            .column(Column::exact(170.0).clip(true))
            .header(24.0, |mut header| {
                header.col(|ui| self.sort_header(ui, "Name", SortKey::Name, "Sort by name"));
                header.col(|ui| {
                    ui.with_layout(right, |ui| ui.strong("PID"));
                });
                header.col(|ui| {
                    let hint = "Sort by load. 100% is one core fully used.";
                    ui.with_layout(right, |ui| {
                        self.sort_header(ui, "Core load", SortKey::Load, hint);
                    });
                });
                header.col(|ui| {
                    ui.add_space(16.0);
                    ui.strong("Allowed cores");
                });
            })
            .body(|body| {
                let rows = &self.sampler.processes;
                let target = &mut self.target;
                // Selectable text would take the clicks meant for the row.
                let text = |s: &str| egui::Label::new(s).selectable(false);
                body.rows(20.0, rows.len(), |mut row| {
                    let p = &rows[row.index()];
                    let menu_open = egui::Popup::is_any_open(row_ctx);
                    row.set_selected(menu_open && target.as_ref().is_some_and(|t| t.pid == p.pid));
                    row.col(|ui| {
                        ui.add(text(&p.name).truncate());
                    });
                    row.col(|ui| {
                        ui.with_layout(right, |ui| ui.add(text(&p.pid.to_string())));
                    });
                    row.col(|ui| {
                        ui.with_layout(right, |ui| ui.add(text(&format!("{:.1}%", p.load))));
                    });
                    row.col(|ui| {
                        ui.add_space(16.0);
                        ui.add(text(&p.cores).truncate());
                    });
                    let response = row.response();
                    if response.secondary_clicked() {
                        *target = Some(Target::new(p.pid, &p.name, &self.rules_path));
                    }
                    response.context_menu(|ui| {
                        if let Some(target) = target {
                            action = lasso_menu::show(ui, target, &self.topology);
                        }
                    });
                });
            });
        if let (Some(action), Some(target)) = (action, self.target.clone()) {
            self.act(target, action);
        }
    }

    fn act(&mut self, target: Target, action: Action) {
        match action {
            Action::Lasso(scope, cores) => {
                let outcome = target.apply(scope, &cores, &self.rules_path, &self.topology);
                self.outcome = Some(outcome);
            }
            Action::OpenPicker(scope) => {
                self.picker = Some(Picker::new(target, scope, &self.topology));
            }
            Action::RemoveRule => self.outcome = Some(target.remove_rule(&self.rules_path)),
        }
    }

    fn core_picker(&mut self, ctx: &egui::Context) {
        let groups = self.core_groups();
        let Some(picker) = &mut self.picker else {
            return;
        };
        match picker.show(ctx, &groups) {
            PickerResult::Open => return,
            PickerResult::Cancelled => {}
            PickerResult::Chosen(cores) => {
                let (target, scope) = (picker.target.clone(), picker.scope);
                self.act(target, Action::Lasso(scope, cores));
            }
        }
        self.picker = None;
    }
}

/// Drawn as a shape because the bundled fonts do not reliably have arrows.
fn sort_arrow(ui: &mut Ui, up: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 6.0), Sense::hover());
    let points = if up {
        vec![rect.left_bottom(), rect.center_top(), rect.right_bottom()]
    } else {
        vec![rect.left_top(), rect.right_top(), rect.center_bottom()]
    };
    let color = ui.visuals().strong_text_color();
    let arrow = egui::Shape::convex_polygon(points, color, egui::Stroke::NONE);
    ui.painter().add(arrow);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // Do not re-sort between the press and release of a click, or it could
        // land on a different process than the one under the pointer.
        let clicking = ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
        if self.sampled.elapsed() >= REFRESH && !clicking {
            self.sample();
        }
        ui.ctx()
            .request_repaint_after(REFRESH.saturating_sub(self.sampled.elapsed()));
        egui::CentralPanel::default().show(ui, |ui| {
            self.summary(ui);
            ui.add_space(6.0);
            self.chart(ui);
            ui.add_space(10.0);
            self.process_table(ui);
        });
        self.core_picker(&ui.ctx().clone());
    }
}
