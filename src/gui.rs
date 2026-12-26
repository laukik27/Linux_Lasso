//! The window: load per core on top, running processes below.

use crate::charts::{self, History};
use crate::config_menu::ConfigMenu;
use crate::cpu_defaults::CpuDefaults;
use crate::daemon;
use crate::lasso_menu::{self, Action, Outcome, Picker, PickerResult, Target};
use crate::rules::{Rule, Rules};
use crate::rules_view;
use crate::stats::{self, AppGroup, Sampler, SortKey};
use crate::topology::{self, CpuSet, Topology};
use eframe::egui::{self, Align, Direction, Layout, Rect, RichText, Sense, Ui, vec2};
use egui_extras::{Column, TableBuilder};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Running,
    Saved,
}

struct App {
    topology: Arc<Topology>,
    cpu: Option<&'static CpuDefaults>,
    /// How the cores differ from what this CPU normally has. Its defaults are
    /// not offered then, as they may not fit.
    cpu_problem: Option<String>,
    sampler: Sampler,
    history: History,
    apps: Vec<AppGroup>,
    /// Names of the apps whose processes are shown.
    expanded: HashSet<String>,
    sampled: Instant,
    sample_error: Option<String>,
    sort_key: SortKey,
    ascending: bool,
    watcher: Arc<Watcher>,
    rules_path: PathBuf,
    /// The saved rules as last read, or why they cannot be read.
    rules: Result<Rules, String>,
    tab: Tab,
    search: String,
    /// The process whose right-click menu was opened last.
    target: Option<Target>,
    picker: Option<Picker>,
    config_menu: ConfigMenu,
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
        let cpu = CpuDefaults::detect();
        let mut app = Self {
            cpu,
            cpu_problem: cpu.and_then(|c| c.check(&topology).err()),
            topology,
            sampler: Sampler::default(),
            history: History::default(),
            apps: Vec::new(),
            expanded: HashSet::new(),
            sampled: Instant::now(),
            sample_error: None,
            sort_key: SortKey::Load,
            ascending: false,
            watcher,
            rules: Rules::load(&rules_path),
            rules_path,
            tab: Tab::Running,
            search: String::new(),
            target: None,
            picker: None,
            config_menu: ConfigMenu::default(),
            outcome: None,
        };
        // Load needs two samples, so take both now rather than open on zeros.
        app.sample();
        app.history = History::default();
        thread::sleep(Duration::from_millis(200));
        app.sample();
        app
    }

    fn sample(&mut self) {
        self.sample_error = self.sampler.sample().err().map(|e| e.to_string());
        self.sampled = Instant::now();
        let loads = &self.sampler.core_load;
        let usage = loads.values().sum::<f32>() / loads.len().max(1) as f32;
        self.history.push(self.sampled, usage);
        self.apps = stats::group(std::mem::take(&mut self.sampler.processes));
        self.sort();
        self.reload_rules();
    }

    /// The file may also be changed by commands or by hand.
    fn reload_rules(&mut self) {
        self.rules = Rules::load(&self.rules_path);
    }

    fn finish(&mut self, outcome: Outcome) {
        self.outcome = Some(outcome);
        self.reload_rules();
    }

    fn sort(&mut self) {
        stats::sort(&mut self.apps, self.sort_key, self.ascending);
    }

    fn sort_header(&mut self, ui: &mut Ui, label: &str, key: SortKey, hint: &str) {
        let selected = self.sort_key == key;
        let button = egui::Button::new(RichText::new(label).strong()).frame(false);
        let clicked = ui.add(button).on_hover_text(hint).clicked();
        if selected {
            let direction = match self.ascending {
                true => Direction::BottomUp,
                false => Direction::TopDown,
            };
            triangle(ui, direction);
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

    fn usable_cpu(&self) -> Option<&'static CpuDefaults> {
        self.cpu.filter(|_| self.cpu_problem.is_none())
    }

    fn summary(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("CPU usage");
            ui.weak(format!("{:.0}%", self.history.latest()));
            if let (Some(cpu), Some(problem)) = (self.cpu, &self.cpu_problem) {
                let color = ui.visuals().warn_fg_color;
                ui.colored_label(color, "Unusual core layout")
                    .on_hover_text(format!(
                        "On this {}, {problem}. Cores may be turned off in the BIOS, or \
                         Linux may not be reporting them correctly.",
                        cpu.model
                    ));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let cpu = self.usable_cpu();
                self.config_menu.button(ui, cpu, &self.rules_path);
                ui.separator();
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

    /// The two tabs with the search box they share, and a line for messages.
    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let rules = self.rules.as_ref().map_or(0, |r| r.rules.len());
            for (tab, title) in [
                (Tab::Running, format!("Running apps ({})", self.apps.len())),
                (Tab::Saved, format!("Saved rules ({rules})")),
            ] {
                let title = RichText::new(title).size(16.0);
                ui.selectable_value(&mut self.tab, tab, title);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let find = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F);
                let find = ui.input_mut(|i| i.consume_shortcut(&find));
                let hint = match self.tab {
                    Tab::Running => "Search name or PID",
                    Tab::Saved => "Search app or cores",
                };
                let clear = egui::Button::new("Clear");
                if ui.add_enabled(!self.search.is_empty(), clear).clicked() {
                    self.search.clear();
                }
                let search = egui::TextEdit::singleline(&mut self.search)
                    .hint_text(hint)
                    .desired_width(170.0);
                let search = ui.add(search);
                if find {
                    search.request_focus();
                }
                // Escape also takes the focus away from the box.
                if search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.search.clear();
                }
            });
        });
        match (&self.outcome, self.tab) {
            (Some(Ok(done)), _) => ui.label(done),
            (Some(Err(e)), _) => ui.colored_label(ui.visuals().error_fg_color, e),
            (None, Tab::Running) => ui.weak("Right-click an app to lasso it"),
            (None, Tab::Saved) => ui.weak("Click an app's cores or priority to change them"),
        };
    }

    fn rules_table(&mut self, ui: &mut Ui) {
        let rules = match &self.rules {
            Ok(rules) => &rules.rules,
            Err(e) => {
                let color = ui.visuals().error_fg_color;
                ui.colored_label(color, format!("Cannot read the saved rules: {e}"));
                return;
            }
        };
        if rules.is_empty() {
            ui.label(
                "No rules yet. Right-click an app under Running apps, or add some from \
                 Rules > Starter rules.",
            );
            return;
        }
        let mut shown: Vec<&Rule> = rules.iter().filter(|r| r.found_by(&self.search)).collect();
        shown.sort_by_key(|r| r.app.to_lowercase());
        if shown.is_empty() {
            no_match(ui, &self.search);
            return;
        }
        let games = self.usable_cpu().map(|c| c.games);
        let change = rules_view::show(ui, &shown, &self.apps, &self.topology, games);
        if let Some((target, action)) = change {
            self.act(target, action);
        }
    }

    fn process_table(&mut self, ui: &mut Ui) {
        if !self.apps.iter().any(|a| a.found_by(&self.search)) {
            no_match(ui, &self.search);
            return;
        }
        let mut action = None;
        let games = self.usable_cpu().map(|c| c.games);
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
                    let hint =
                        "Sort by CPU use. 100% is the whole CPU, with every core fully used.";
                    ui.with_layout(right, |ui| {
                        self.sort_header(ui, "CPU %", SortKey::Load, hint);
                    });
                });
                header.col(|ui| {
                    ui.add_space(16.0);
                    ui.strong("Allowed cores");
                });
            })
            .body(|body| {
                // Each app, followed by its processes if it is expanded.
                let mut rows = Vec::new();
                for app in self.apps.iter().filter(|a| a.found_by(&self.search)) {
                    rows.push((app, None));
                    if app.processes.len() > 1 && self.expanded.contains(&app.name) {
                        rows.extend(app.processes.iter().map(|p| (app, Some(p))));
                    }
                }
                let target = &mut self.target;
                let expanded = &mut self.expanded;
                // Selectable text would take the clicks meant for the row.
                let text = |s: &str| egui::Label::new(s).selectable(false);
                body.rows(20.0, rows.len(), |mut row| {
                    let (app, child) = rows[row.index()];
                    let count = app.processes.len();
                    // An app with one process is shown as just that process.
                    let process = child.or((count == 1).then(|| &app.processes[0]));
                    let pid = process.map(|p| p.pid);
                    let menu_open = egui::Popup::is_any_open(row_ctx);
                    let is_target = |t: &Target| t.pid == pid && t.name == app.name;
                    row.set_selected(menu_open && target.as_ref().is_some_and(is_target));
                    row.col(|ui| {
                        if process.is_none() {
                            let direction = match expanded.contains(&app.name) {
                                true => Direction::TopDown,
                                false => Direction::LeftToRight,
                            };
                            triangle(ui, direction);
                            ui.add(text(&format!("{} ({count})", app.name)).truncate());
                        } else {
                            // Line names up with those that have a triangle.
                            let indent = if child.is_some() { 2.0 } else { 1.0 };
                            ui.add_space(indent * (TRIANGLE + ui.spacing().item_spacing.x));
                            ui.add(text(&app.name).truncate());
                        }
                    });
                    row.col(|ui| {
                        let pid = pid.map_or(String::new(), |p| p.to_string());
                        ui.with_layout(right, |ui| ui.add(text(&pid)));
                    });
                    row.col(|ui| {
                        let load = process.map_or(app.load, |p| p.load);
                        ui.with_layout(right, |ui| ui.add(text(&format!("{load:.2}%"))));
                    });
                    row.col(|ui| {
                        let cores = process.map(|p| p.cores.as_str());
                        let cores = cores.or(app.cores.as_deref()).unwrap_or("Mixed");
                        ui.add_space(16.0);
                        ui.add(text(cores).truncate());
                    });
                    let response = row.response();
                    if response.clicked() && process.is_none() && !expanded.remove(&app.name) {
                        expanded.insert(app.name.clone());
                    }
                    if response.secondary_clicked() {
                        *target = Some(match pid {
                            Some(pid) => Target::process(pid, &app.name, &self.rules_path),
                            None => {
                                let pids: Vec<_> = app.processes.iter().map(|p| p.pid).collect();
                                Target::app(&pids, &app.name, &self.rules_path)
                            }
                        });
                    }
                    response.context_menu(|ui| {
                        if let Some(target) = target {
                            action = lasso_menu::show(ui, target, &self.topology, games);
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
                self.finish(outcome);
            }
            Action::OpenPicker(scope) => {
                self.picker = Some(Picker::new(target, scope, &self.topology));
            }
            Action::Enforce(on) => self.finish(target.set_enforce(on, &self.rules_path)),
            Action::Priority(p) => self.finish(target.set_priority(p, &self.rules_path)),
            Action::ClearCores => self.finish(target.clear_cores(&self.rules_path)),
            Action::RemoveRule => self.finish(target.remove_rule(&self.rules_path)),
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

fn no_match(ui: &mut Ui, search: &str) {
    ui.label(format!("Nothing matches \"{}\"", search.trim()));
}

const TRIANGLE: f32 = 8.0;

/// Drawn as a shape because the bundled fonts do not reliably have arrows.
fn triangle(ui: &mut Ui, points_to: Direction) {
    let (area, _) = ui.allocate_exact_size(vec2(TRIANGLE, TRIANGLE), Sense::hover());
    let flat = Rect::from_center_size(area.center(), vec2(TRIANGLE, 6.0));
    let tall = Rect::from_center_size(area.center(), vec2(6.0, TRIANGLE));
    let points = match points_to {
        Direction::BottomUp => [flat.left_bottom(), flat.center_top(), flat.right_bottom()],
        Direction::TopDown => [flat.left_top(), flat.right_top(), flat.center_bottom()],
        Direction::LeftToRight => [tall.left_top(), tall.right_center(), tall.left_bottom()],
        Direction::RightToLeft => [tall.right_top(), tall.right_bottom(), tall.left_center()],
    };
    let color = ui.visuals().strong_text_color();
    let shape = egui::Shape::convex_polygon(points.to_vec(), color, egui::Stroke::NONE);
    ui.painter().add(shape);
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
            let groups = self.core_groups();
            charts::show(ui, &self.history, &groups, &self.sampler.core_load);
            ui.add_space(10.0);
            self.tabs(ui);
            match self.tab {
                Tab::Running => self.process_table(ui),
                Tab::Saved => self.rules_table(ui),
            }
        });
        let ctx = ui.ctx().clone();
        self.core_picker(&ctx);
        let config = &mut self.config_menu;
        if let Some(outcome) = config.update(&ctx, &self.rules_path, &self.topology) {
            self.finish(outcome);
        }
    }
}
