//! The window: load per core and memory on top, running processes below.

use crate::appearance;
use crate::charts::{self, CoreGroup, GAP, History};
use crate::config_menu::ConfigMenu;
use crate::cpu_defaults::CpuDefaults;
use crate::daemon;
use crate::icons::{self, Icons};
use crate::lasso_menu::{self, Action, Outcome, Picker, PickerResult, Target};
use crate::process;
use crate::rules::{Rule, Rules};
use crate::rules_view;
use crate::stats::{self, AppGroup, Sampler, SortKey};
use crate::theme::{self, CoreNames, triangle};
use crate::topology::{self, CpuSet, Topology};
use eframe::egui::{self, Align, Direction, Layout, Margin, Rect, RichText, Sense, Ui, vec2};
use egui_extras::{Column, TableBuilder};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);
/// How long a message about a finished change stays.
const MESSAGE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Running,
    Saved,
}

struct App {
    topology: Arc<Topology>,
    cpu_name: String,
    core_names: CoreNames,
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
    icons: Icons,
    config_menu: ConfigMenu,
    /// Result of the last change, and when it was made.
    outcome: Option<(Outcome, Instant)>,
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
            .with_icon(icons::window_icon())
            .with_inner_size([960.0, 720.0])
            .with_min_inner_size([640.0, 440.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Linux Lasso",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            appearance::start(&cc.egui_ctx, &rules_path);
            Ok(Box::new(App::new(rules_path, topology)))
        }),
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
            cpu_name: cpu_name(),
            core_names: CoreNames::new(&topology),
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
            icons: Icons::default(),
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
        self.outcome = Some((outcome, Instant::now()));
        self.reload_rules();
    }

    fn sort(&mut self) {
        stats::sort(&mut self.apps, self.sort_key, self.ascending);
    }

    fn sort_header(&mut self, ui: &mut Ui, label: &str, key: SortKey, hint: &str) {
        let selected = self.sort_key == key;
        let button = egui::Button::new(theme::bold(label)).frame(false);
        let clicked = ui.add(button).on_hover_text(hint).clicked();
        if selected {
            let direction = match self.ascending {
                true => Direction::BottomUp,
                false => Direction::TopDown,
            };
            arrow(ui, direction);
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

    fn header(&mut self, ui: &mut Ui) {
        let mut theme_error = None;
        ui.horizontal(|ui| {
            self.icons.show(ui, "linux-lasso", &[], None);
            ui.heading(&self.cpu_name);
            ui.weak(format!("{} threads", self.topology.online.len()));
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
                theme_error = appearance::menu(ui, &self.rules_path);
                ui.add_space(4.0);
                let colors = theme::palette(ui);
                let (color, text, hint) = if let Some(e) = &*self.watcher.error.lock().unwrap() {
                    let text = "Rules are not applied";
                    (colors.error, text, format!("The watcher failed: {e}"))
                } else if self.watcher.active.load(Ordering::Relaxed) {
                    let hint = "The background service is not running, so your rules stop \
                                applying to new apps when you close this window.";
                    (colors.warn, "Rules active in this window", hint.to_string())
                } else {
                    let hint = "The background service applies your rules, even when this \
                                window is closed.";
                    (colors.accent, "Rules active", hint.to_string())
                };
                let status = ui.add(egui::Label::new(RichText::new(text).weak()).selectable(false));
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color);
                status.on_hover_text(hint);
            });
        });
        if let Some(e) = theme_error {
            self.finish(Err(e));
        }
        if let Some(e) = &self.sample_error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("Cannot read load: {e}"),
            );
        }
    }

    /// Sets of cores that share an L3 cache, or one set of all cores.
    fn core_groups(&self) -> Vec<CoreGroup> {
        if self.topology.l3.len() < 2 {
            return vec![CoreGroup {
                spec: None,
                title: "Cores".to_string(),
                cpus: self.topology.online.iter().copied().collect(),
            }];
        }
        let groups = &self.topology.groups;
        let group = |(i, (cpus, kib)): (usize, &(CpuSet, u64))| {
            let within = |g: &&str| groups.get(*g).is_some_and(|g| cpus.is_subset(g));
            let name = ["3dcache", "freq"].into_iter().find(within);
            let spec = name.map_or(format!("ccd{i}"), String::from);
            CoreGroup {
                title: format!("{} ({} MB L3)", topology::label(&spec), kib / 1024),
                spec: Some(spec),
                cpus: cpus.iter().copied().collect(),
            }
        };
        self.topology.l3.iter().enumerate().map(group).collect()
    }

    /// The two tabs with the search box they share, and a hint.
    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let rules = self.rules.as_ref().map_or(0, |r| r.rules.len());
            let colors = theme::palette(ui);
            let group = egui::Frame::new()
                .fill(colors.background)
                .corner_radius(8)
                .inner_margin(Margin::same(3));
            group.show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (tab, title, count) in [
                    (Tab::Running, "Running apps", self.apps.len()),
                    (Tab::Saved, "Saved rules", rules),
                ] {
                    let selected = self.tab == tab;
                    let (title, fill) = match selected {
                        true => (theme::bold(title), colors.hovered),
                        false => (RichText::new(title), egui::Color32::TRANSPARENT),
                    };
                    let count = RichText::new(count.to_string()).color(colors.dim);
                    let button = egui::Button::new((title, count)).fill(fill).selected(false);
                    if ui.add(button).clicked() {
                        self.tab = tab;
                    }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let find = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F);
                let find = ui.input_mut(|i| i.consume_shortcut(&find));
                let hint = match self.tab {
                    Tab::Running => "Search name or PID",
                    Tab::Saved => "Search app or cores",
                };
                let search = egui::TextEdit::singleline(&mut self.search)
                    .hint_text(hint)
                    .desired_width(180.0)
                    .margin(Margin {
                        left: 8,
                        right: CLEAR as i8,
                        top: 5,
                        bottom: 5,
                    });
                let search = ui.add(search);
                // Inside the box, and after it: a button that comes and goes
                // before it would make the box lose the focus.
                let corner = search.rect.with_min_x(search.rect.right() - CLEAR);
                let inside = egui::UiBuilder::new()
                    .max_rect(corner)
                    .layout(Layout::centered_and_justified(Direction::LeftToRight));
                if !self.search.is_empty()
                    && ui
                        .scope_builder(inside, |ui| close_button(ui, "Clear the search"))
                        .inner
                {
                    self.search.clear();
                }
                if find {
                    search.request_focus();
                }
                // Escape also takes the focus away from the box.
                if search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.search.clear();
                }
            });
        });
        ui.weak(match self.tab {
            Tab::Running => "Right-click an app to lasso it",
            Tab::Saved => "Click an app's cores or priority to change them",
        });
        ui.add_space(2.0);
    }

    /// What the last change did. Errors stay until they are closed.
    fn message(&mut self, ctx: &egui::Context) {
        let Some((outcome, since)) = &self.outcome else {
            return;
        };
        let left = MESSAGE.saturating_sub(since.elapsed());
        if outcome.is_ok() && left.is_zero() {
            self.outcome = None;
            return;
        }
        let mut close = false;
        egui::Area::new(egui::Id::unique("message"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -20.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.set_max_width((ctx.content_rect().width() - 80.0).min(560.0));
                        ui.horizontal(|ui| {
                            let colors = theme::palette(ui);
                            let (color, text) = match outcome {
                                Ok(done) => (colors.accent, done),
                                Err(e) => (colors.error, e),
                            };
                            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 4.0, color);
                            // Leaves room for the close button.
                            let width = ui.available_width() - 34.0;
                            ui.scope(|ui| {
                                ui.set_max_width(width);
                                ui.add(egui::Label::new(text).wrap());
                            });
                            close = close_button(ui, "Close");
                        });
                    });
            });
        if close {
            self.outcome = None;
        }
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
            let hint = "Right-click an app under Running apps, or add some from \
                        Rules > Starter rules.";
            empty(ui, "No rules yet", hint);
            return;
        }
        let mut shown: Vec<&Rule> = rules.iter().filter(|r| r.found_by(&self.search)).collect();
        shown.sort_by_key(|r| r.app.to_lowercase());
        if shown.is_empty() {
            no_match(ui, &self.search);
            return;
        }
        let games = self.usable_cpu().map(|c| c.games);
        let icons = &mut self.icons;
        let change = rules_view::show(ui, &shown, &self.apps, &self.topology, games, icons);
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
        let colors = theme::palette(ui);
        let row_ctx = &ui.ctx().clone();
        let right = Layout::right_to_left(Align::Center);
        TableBuilder::new(ui)
            .sense(Sense::click())
            .auto_shrink(false)
            .min_scrolled_height(0.0)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::remainder().at_least(130.0).clip(true))
            .column(Column::exact(64.0))
            .column(Column::exact(84.0))
            .column(Column::exact(96.0))
            .column(Column::exact(140.0).clip(true))
            .header(28.0, |mut header| {
                header.col(|ui| self.sort_header(ui, "Name", SortKey::Name, "Sort by name"));
                header.col(|ui| {
                    ui.with_layout(right, |ui| ui.label(theme::bold("PID")));
                });
                header.col(|ui| {
                    let hint =
                        "Sort by CPU use. 100% is the whole CPU, with every core fully used.";
                    ui.with_layout(right, |ui| {
                        self.sort_header(ui, "CPU %", SortKey::Load, hint);
                    });
                });
                header.col(|ui| {
                    let hint = "Sort by memory. 100% is all of this PC's memory. What a process \
                                shares with others is left out.";
                    ui.with_layout(right, |ui| {
                        self.sort_header(ui, "Memory %", SortKey::Memory, hint);
                    });
                });
                header.col(|ui| {
                    ui.add_space(12.0);
                    ui.label(theme::bold("Allowed cores"));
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
                let icons = &mut self.icons;
                let memory = self.sampler.memory;
                let rules = self.rules.as_ref().map_or(&[][..], |r| &r.rules);
                // Selectable text would take the clicks meant for the row.
                let text = |s: RichText| egui::Label::new(s).selectable(false);
                body.rows(27.0, rows.len(), |mut row| {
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
                            arrow(ui, direction);
                            let first = &app.processes[0];
                            icons.show(ui, &app.name, &first.names, Some(first.pid));
                            ui.add(text(RichText::new(&app.name)).truncate());
                            ui.add(text(RichText::new(count.to_string()).weak()));
                        } else {
                            // Line names up with those that have a triangle.
                            ui.add_space(TRIANGLE + ui.spacing().item_spacing.x);
                            let name = RichText::new(&app.name);
                            match (child, process) {
                                (None, Some(p)) => {
                                    icons.show(ui, &app.name, &p.names, Some(p.pid));
                                }
                                // Line child names up with that of their app.
                                _ => {
                                    ui.add_space(icons::SIZE + ui.spacing().item_spacing.x);
                                }
                            }
                            let name = if child.is_some() { name.weak() } else { name };
                            ui.add(text(name).truncate());
                        }
                        let names = &process.unwrap_or(&app.processes[0]).names;
                        let rule = rules.iter().find(|r| process::matches(names, &r.app));
                        if let (None, Some(rule)) = (child, rule) {
                            let chip = RichText::new(" Rule ")
                                .small()
                                .color(colors.accent)
                                .background_color(colors.accent.gamma_multiply(0.15));
                            ui.add(text(chip)).on_hover_text(rule.summary());
                        }
                    });
                    row.col(|ui| {
                        let pid = pid.map_or(String::new(), |p| p.to_string());
                        ui.with_layout(right, |ui| ui.add(text(RichText::new(pid).weak())));
                    });
                    row.col(|ui| {
                        let load = process.map_or(app.load, |p| p.load);
                        // Idle apps fade back, so the busy ones stand out.
                        let load_text = RichText::new(format!("{load:.2}%"));
                        let load_text = match load < 0.05 {
                            true => load_text.weak(),
                            false => load_text,
                        };
                        ui.with_layout(right, |ui| ui.add(text(load_text)));
                    });
                    row.col(|ui| {
                        let bytes = process.map_or(app.memory, |p| p.memory);
                        let percent = memory.percent(bytes);
                        let amount = RichText::new(format!("{percent:.1}%"));
                        let amount = match percent < 0.05 {
                            true => amount.weak(),
                            false => amount,
                        };
                        ui.with_layout(right, |ui| {
                            ui.add(text(amount)).on_hover_text(charts::gigabytes(bytes));
                        });
                    });
                    row.col(|ui| {
                        let cores = process.map(|p| p.cores.as_str());
                        let cores = cores.or(app.cores.as_deref());
                        ui.add_space(12.0);
                        // Every app has a dot's worth of space, to line them up.
                        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                        let Some(cores) = cores else {
                            ui.add(text(RichText::new("Mixed").weak())).on_hover_text(
                                "Its processes run on different cores. Click the app to see them.",
                            );
                            return;
                        };
                        let (group, name) = self.core_names.describe(cores);
                        if let Some(color) = group.and_then(|g| colors.group(g)) {
                            ui.painter().circle_filled(dot.center(), 4.0, color);
                        }
                        let name = match group {
                            Some("all") => RichText::new(name).weak(),
                            _ => RichText::new(name),
                        };
                        ui.add(text(name).truncate())
                            .on_hover_text(format!("Cores {cores}"));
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

/// Shown in place of a table without rows.
fn empty(ui: &mut Ui, title: &str, hint: &str) {
    ui.add_space((ui.available_height() * 0.3).min(90.0));
    ui.vertical_centered(|ui| {
        ui.heading(title);
        ui.weak(hint);
    });
    ui.allocate_space(ui.available_size());
}

fn no_match(ui: &mut Ui, search: &str) {
    let title = format!("Nothing matches \"{}\"", search.trim());
    empty(ui, &title, "Press Esc in the search box to clear it.");
}

/// A small cross. `name` also describes it to screen readers.
pub fn close_button(ui: &mut Ui, name: &str) -> bool {
    let cross = egui::Atom::paint(vec2(9.0, 9.0), |ui, args| {
        let stroke = (1.5, args.fallback_text_color);
        let area = args.rect;
        ui.painter()
            .line_segment([area.left_top(), area.right_bottom()], stroke);
        ui.painter()
            .line_segment([area.right_top(), area.left_bottom()], stroke);
    });
    let button = ui.scope(|ui| {
        // Quiet until it is pointed at, as a table can have many.
        ui.visuals_mut().widgets.inactive.fg_stroke.color = theme::palette(ui).dim;
        ui.add(egui::Button::new(cross).frame_when_inactive(false))
    });
    let button = button.inner;
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    button.on_hover_text(name).clicked()
}

/// The CPU's name without the parts that every CPU has.
fn cpu_name() -> String {
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let line = info.lines().find(|l| l.starts_with("model name"));
    let name = line.and_then(|l| l.split_once(':')).map_or("", |l| l.1);
    short_cpu_name(name)
}

fn short_cpu_name(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "");
    let keep =
        |word: &&str| !["AMD", "CPU", "Processor"].contains(word) && !word.ends_with("-Core");
    let words: Vec<_> = name.split_whitespace().filter(keep).collect();
    match words.is_empty() {
        true => "CPU".to_string(),
        false => words.join(" "),
    }
}

const TRIANGLE: f32 = 8.0;
/// Space for the cross at the end of the search box.
const CLEAR: f32 = 28.0;

fn arrow(ui: &mut Ui, points_to: Direction) {
    let (area, _) = ui.allocate_exact_size(vec2(TRIANGLE, TRIANGLE), Sense::hover());
    let size = match points_to {
        Direction::BottomUp | Direction::TopDown => vec2(TRIANGLE, 5.0),
        _ => vec2(5.0, TRIANGLE),
    };
    let area = Rect::from_center_size(area.center(), size);
    let color = theme::palette(ui).dim;
    ui.painter().add(triangle(area, points_to, color));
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
        self.icons.update(ui.ctx());
        let margin = Margin::same(GAP as i8 + 4);
        let panel = egui::Frame::central_panel(ui.style()).inner_margin(margin);
        egui::CentralPanel::default().frame(panel).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = GAP;
            let compact = ui.available_height() < 600.0;
            self.header(ui);
            let groups = self.core_groups();
            let load = &self.sampler.core_load;
            let memory = &self.sampler.memory;
            charts::show(ui, &self.history, &groups, load, memory, compact);
            theme::card(ui).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                self.tabs(ui);
                match self.tab {
                    Tab::Running => self.process_table(ui),
                    Tab::Saved => self.rules_table(ui),
                }
            });
        });
        let ctx = ui.ctx().clone();
        self.message(&ctx);
        self.core_picker(&ctx);
        let config = &mut self.config_menu;
        if let Some(outcome) = config.update(&ctx, &self.rules_path, &self.topology) {
            self.finish(outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_cpu_names() {
        let short = short_cpu_name;
        assert_eq!(
            short(" AMD Ryzen 9 9950X3D 16-Core Processor"),
            "Ryzen 9 9950X3D"
        );
        assert_eq!(short("Intel(R) Core(TM) i5-9400 CPU"), "Intel Core i5-9400");
        assert_eq!(short(""), "CPU");
    }
}
