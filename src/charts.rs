//! The charts: total CPU usage over time, the load of each core, and memory.

use crate::stats::Memory;
use crate::theme::{self, Palette};
use eframe::egui::{
    self, Align2, Color32, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextStyle, Ui, lerp, pos2,
    vec2,
};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Time span of the usage graph.
const SPAN: Duration = Duration::from_secs(60);
/// Height of a card's title.
const TITLE: f32 = 18.0;
/// Space for the labels below a plot.
const LABELS: f32 = 17.0;
/// Width of the memory card.
const MEMORY: f32 = 100.0;
/// Space between cards.
pub const GAP: f32 = 8.0;
/// Groups of cores are stacked up to this many before starting a new column.
const MAX_ROWS: usize = 4;

/// Total usage in percent, oldest first.
#[derive(Default)]
pub struct History(VecDeque<(Instant, f32)>);

impl History {
    pub fn push(&mut self, at: Instant, usage: f32) {
        self.0.push_back((at, usage));
        // Keep one point beyond the span, so the line reaches the edge.
        while self.0.get(1).is_some_and(|(t, _)| at - *t > SPAN) {
            self.0.pop_front();
        }
    }

    pub fn latest(&self) -> f32 {
        self.0.back().map_or(0.0, |p| p.1)
    }
}

/// Cores that are shown together.
pub struct CoreGroup {
    /// Name in rules, if it has one there.
    pub spec: Option<String>,
    pub title: String,
    pub cpus: Vec<usize>,
}

fn y_of(plot: Rect, percent: f32) -> f32 {
    lerp(plot.bottom()..=plot.top(), percent / 100.0)
}

/// Total usage on the left, a card for each group of cores next to it, and
/// memory on the right.
/// `compact` makes them lower, to leave a small window room for the apps.
pub fn show(
    ui: &mut Ui,
    history: &History,
    groups: &[CoreGroup],
    core_load: &HashMap<usize, f32>,
    memory: &Memory,
    compact: bool,
) {
    let columns = groups.len().div_ceil(MAX_ROWS).max(1);
    let rows = groups.len().div_ceil(columns).max(1);
    let row_height = match (rows, compact) {
        // One lone row would leave the usage graph too flat to read.
        (1, false) => 180.0,
        (1, true) => 130.0,
        (_, false) => 112.0,
        (_, true) => 82.0,
    };
    let height = row_height * rows as f32 + GAP * (rows - 1) as f32;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let colors = theme::palette(ui);

    let (area, right) = area.split_left_right_at_x(area.right() - MEMORY - GAP);
    memory_bar(ui, colors, right.with_min_x(right.left() + GAP), memory);

    let split = area.left() + area.width() * 0.34;
    let left = Rect::from_min_max(area.min, pos2(split, area.bottom()));
    usage_graph(ui, colors, left, history);

    let width = (area.right() - split) / columns as f32;
    let most = groups.iter().map(|g| g.cpus.len()).max().unwrap_or(1);
    for (i, group) in groups.iter().enumerate() {
        let corner = vec2(
            width * (i / rows) as f32 + GAP,
            (row_height + GAP) * (i % rows) as f32,
        );
        let min = pos2(split, area.top()) + corner;
        let area = Rect::from_min_size(min, vec2(width - GAP, row_height));
        core_bars(ui, colors, area, group, most, core_load);
    }
}

/// Draws a card and its title, and returns the space left inside.
fn card(ui: &Ui, colors: &Palette, area: Rect, dot: Option<Color32>, title: &str) -> Rect {
    let border = Stroke::new(1.0, colors.border);
    ui.painter()
        .rect(area, 10.0, colors.card, border, StrokeKind::Inside);
    let inner = area.shrink2(vec2(12.0, 9.0));
    let mut at = pos2(inner.left(), inner.top() + TITLE / 2.0);
    if let Some(color) = dot {
        ui.painter().circle_filled(at + vec2(4.0, 0.0), 4.0, color);
        at.x += 14.0;
    }
    let font = TextStyle::Body.resolve(ui.style());
    ui.painter()
        .text(at, Align2::LEFT_CENTER, title, font, colors.ink);
    inner.with_min_y(inner.top() + TITLE + 4.0)
}

fn small(ui: &Ui, colors: &Palette, at: Pos2, anchor: Align2, text: impl ToString) {
    let font = TextStyle::Small.resolve(ui.style());
    ui.painter().text(at, anchor, text, font, colors.dim);
}

/// A percentage in the top right corner of a card, above `inside`.
fn value(ui: &Ui, inside: Rect, percent: f32, size: f32, color: Color32) {
    let at = pos2(inside.right(), inside.top() - 4.0 - TITLE / 2.0);
    let text = theme::bold(format!("{percent:.0}%"))
        .size(size)
        .color(color);
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Body,
    );
    let min = Align2::RIGHT_CENTER.anchor_size(at, galley.size()).min;
    ui.painter().galley(min, galley, color);
}

fn usage_graph(ui: &mut Ui, colors: &Palette, area: Rect, history: &History) {
    let inside = card(ui, colors, area, None, "CPU usage");
    value(ui, inside, history.latest(), 20.0, colors.ink);
    let plot = Rect::from_min_max(inside.min + vec2(34.0, 6.0), inside.max - vec2(0.0, LABELS));
    for percent in [0, 50, 100] {
        let y = y_of(plot, percent as f32);
        ui.painter().hline(plot.x_range(), y, (1.0, colors.border));
        let at = pos2(plot.left() - 6.0, y);
        small(ui, colors, at, Align2::RIGHT_CENTER, format!("{percent}%"));
    }
    let below = inside.bottom();
    let seconds = format!("{} s ago", SPAN.as_secs());
    small(
        ui,
        colors,
        pos2(plot.left(), below),
        Align2::LEFT_BOTTOM,
        seconds,
    );
    small(
        ui,
        colors,
        pos2(plot.right(), below),
        Align2::RIGHT_BOTTOM,
        "Now",
    );

    let Some((now, _)) = history.0.back() else {
        return;
    };
    let ago = |t: &Instant| (*now - *t).as_secs_f32();
    let point = |(t, usage): &(Instant, f32)| {
        let x = plot.right() - plot.width() * ago(t) / SPAN.as_secs_f32();
        pos2(x, y_of(plot, *usage))
    };
    let points: Vec<Pos2> = history.0.iter().map(point).collect();

    // Leave room for half the line's width at 0% and 100%.
    let painter = ui.painter_at(plot.expand2(vec2(0.0, 1.0)));
    let mut fill = egui::Mesh::default();
    let fill_color = colors.accent.gamma_multiply(0.15);
    for (i, p) in points.iter().enumerate() {
        fill.colored_vertex(*p, fill_color);
        fill.colored_vertex(pos2(p.x, plot.bottom()), fill_color);
        if i > 0 {
            let n = 2 * i as u32;
            fill.add_triangle(n - 2, n - 1, n);
            fill.add_triangle(n - 1, n, n + 1);
        }
    }
    painter.add(Shape::mesh(fill));
    painter.add(Shape::line(points.clone(), Stroke::new(2.0, colors.accent)));

    let hover = ui.interact(plot, ui.scope_id().with("usage"), Sense::hover());
    let Some(pointer) = hover.hover_pos() else {
        return;
    };
    let distance = |p: &Pos2| (p.x - pointer.x).abs();
    let nearest = (0..points.len())
        .filter(|&i| points[i].x >= plot.left())
        .min_by(|&a, &b| distance(&points[a]).total_cmp(&distance(&points[b])));
    if let Some(i) = nearest {
        let (time, usage) = &history.0[i];
        painter.vline(points[i].x, plot.y_range(), (1.0, colors.dim));
        painter.circle_filled(points[i], 4.0, colors.accent);
        let when = match ago(time).round() as u32 {
            0 => "Now".to_string(),
            s => format!("{s} s ago"),
        };
        hover.on_hover_text_at_pointer(format!("{when}: {usage:.0}%"));
    }
}

/// One bar for all memory, filled up to what is in use.
fn memory_bar(ui: &mut Ui, colors: &Palette, area: Rect, memory: &Memory) {
    let percent = memory.percent(memory.used);
    let inside = card(ui, colors, area, None, "RAM");
    value(ui, inside, percent, 14.0, colors.ink);

    // The amounts take two lines, to fit any size.
    let track = inside.with_max_y(inside.bottom() - 2.0 * LABELS);
    let hover = ui.interact(area, ui.scope_id().with("memory"), Sense::hover());
    let empty = match hover.hovered() {
        true => colors.hovered,
        false => colors.control,
    };
    fill_bar(ui, track, percent, empty, colors.memory);
    let center = |up: f32| pos2(inside.center().x, inside.bottom() - up);
    let (used, total) = (gigabytes(memory.used), gigabytes(memory.total));
    let anchor = Align2::CENTER_BOTTOM;
    small(ui, colors, center(LABELS - 3.0), anchor, &used);
    small(ui, colors, center(0.0), anchor, format!("of {total}"));
    hover.on_hover_text(format!(
        "{used} of {total} in use. Files that Linux only keeps in memory to open them faster \
         are not counted. The total is a little less than what is installed, as the \
         hardware reserves some."
    ));
}

/// With one decimal place where it matters.
pub fn gigabytes(bytes: u64) -> String {
    let gb = bytes as f64 / (1u64 << 30) as f64;
    match bytes >> 20 {
        mb @ ..1000 => format!("{mb} MB"),
        ..102400 => format!("{gb:.1} GB"),
        _ => format!("{gb:.0} GB"),
    }
}

fn fill_bar(ui: &Ui, track: Rect, percent: f32, empty: Color32, color: Color32) {
    ui.painter().rect_filled(track, 3.0, empty);
    let filled = track.with_min_y(y_of(track, percent));
    // A corner larger than the bar itself would bulge out of it.
    let radius = (filled.height() / 2.0).min(3.0);
    ui.painter().rect_filled(filled, radius, color);
}

/// One bar per logical CPU. `slots` is how many the widest group has, so that
/// stacked groups line up.
fn core_bars(
    ui: &mut Ui,
    colors: &Palette,
    area: Rect,
    group: &CoreGroup,
    slots: usize,
    core_load: &HashMap<usize, f32>,
) {
    let load_of = |cpu: &usize| core_load.get(cpu).copied().unwrap_or(0.0);
    let color = group.spec.as_deref().and_then(|s| colors.group(s));
    let inside = card(ui, colors, area, color, &group.title);
    let average = group.cpus.iter().map(load_of).sum::<f32>() / group.cpus.len().max(1) as f32;
    value(ui, inside, average, 14.0, colors.ink);
    let color = color.unwrap_or(colors.cache);

    let plot = inside.with_max_y(inside.bottom() - LABELS);
    let slot = plot.width() / slots as f32;
    let bar = (slot - 4.0).clamp(1.0, 28.0);
    // Thin the core numbers out when there is no room for each.
    let label_every = (18.0 / slot).ceil().max(1.0) as usize;
    for (i, cpu) in group.cpus.iter().enumerate() {
        let x = plot.left() + slot * i as f32;
        let center = x + slot / 2.0;
        let load = load_of(cpu);
        // The whole column reacts to the pointer, not just the bar.
        let column = Rect::from_x_y_ranges(x..=x + slot, plot.y_range());
        let hover = ui.interact(column, ui.scope_id().with(("core", *cpu)), Sense::hover());
        let track = Rect::from_x_y_ranges(center - bar / 2.0..=center + bar / 2.0, plot.y_range());
        let empty = match hover.hovered() {
            true => colors.hovered,
            false => colors.control,
        };
        fill_bar(ui, track, load, empty, color);
        hover.on_hover_text(format!("Core {cpu}: {load:.0}%"));
        if i % label_every == 0 {
            let at = pos2(center, inside.bottom());
            small(ui, colors, at, Align2::CENTER_BOTTOM, cpu);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_amounts() {
        assert_eq!(gigabytes(900 << 20), "900 MB");
        assert_eq!(gigabytes(63361120 << 10), "60.4 GB");
        assert_eq!(gigabytes(256 << 30), "256 GB");
    }

    #[test]
    fn history_keeps_one_point_past_the_span() {
        let start = Instant::now();
        let mut history = History::default();
        for s in 0..100 {
            history.push(start + Duration::from_secs(s), s as f32);
        }
        assert_eq!(history.latest(), 99.0);
        // 39 to 99 is the full span, and 38 is the extra point.
        assert_eq!(history.0.front().unwrap().1, 38.0);
    }
}
