//! The CPU charts: total usage over time, and the load of each core.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, lerp, pos2,
    vec2,
};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Time span of the usage graph.
const SPAN: Duration = Duration::from_secs(60);
/// Space for the percentages left of a plot.
const AXIS: f32 = 40.0;
/// Space for the labels above and below a plot.
const LABELS: f32 = 18.0;
const ROW_HEIGHT: f32 = 100.0;
const GAP: f32 = 20.0;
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

struct Style {
    series: Color32,
    grid: Color32,
    ink: Color32,
    font: FontId,
}

impl Style {
    fn new(ui: &Ui) -> Self {
        let dark = ui.visuals().dark_mode;
        let pick = |light, dark_hex| Color32::from_hex(if dark { dark_hex } else { light });
        Self {
            series: pick("#257de0", "#338ced").unwrap(),
            grid: pick("#e7e7e7", "#303030").unwrap(),
            ink: pick("#666666", "#9c9c9c").unwrap(),
            font: FontId::proportional(11.0),
        }
    }

    fn text(&self, ui: &Ui, at: Pos2, anchor: Align2, text: impl ToString) {
        ui.painter()
            .text(at, anchor, text, self.font.clone(), self.ink);
    }

    /// Draws a title and percentage grid, and returns the plot inside them.
    fn frame(&self, ui: &Ui, area: Rect, title: &str) -> Rect {
        let plot = Rect::from_min_max(area.min + vec2(AXIS, LABELS), area.max - vec2(0.0, LABELS));
        self.text(ui, pos2(plot.left(), area.top()), Align2::LEFT_TOP, title);
        for percent in [0, 50, 100] {
            let y = y_of(plot, percent as f32);
            ui.painter().hline(plot.x_range(), y, (1.0, self.grid));
            let at = pos2(plot.left() - 6.0, y);
            self.text(ui, at, Align2::RIGHT_CENTER, format!("{percent}%"));
        }
        plot
    }
}

fn y_of(plot: Rect, percent: f32) -> f32 {
    lerp(plot.bottom()..=plot.top(), percent / 100.0)
}

/// Total usage on the left, and each group of cores stacked on the right.
pub fn show(
    ui: &mut Ui,
    history: &History,
    groups: &[(String, Vec<usize>)],
    core_load: &HashMap<usize, f32>,
) {
    let columns = groups.len().div_ceil(MAX_ROWS).max(1);
    let rows = groups.len().div_ceil(columns).max(1);
    // One lone row would leave the usage graph too flat to read.
    let row_height = if rows == 1 { 150.0 } else { ROW_HEIGHT };
    let size = vec2(ui.available_width(), row_height * rows as f32);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let style = Style::new(ui);

    let (left, right) = area.split_left_right_at_fraction(0.36);
    usage_graph(ui, &style, left, history);

    let width = right.width() / columns as f32;
    let most = groups.iter().map(|g| g.1.len()).max().unwrap_or(1);
    for (i, (name, cpus)) in groups.iter().enumerate() {
        let corner = vec2(
            width * (i / rows) as f32 + GAP,
            row_height * (i % rows) as f32,
        );
        let area = Rect::from_min_size(right.min + corner, vec2(width - GAP, row_height));
        core_bars(ui, &style, area, name, cpus, most, core_load);
    }
}

fn usage_graph(ui: &mut Ui, style: &Style, area: Rect, history: &History) {
    let plot = style.frame(ui, area, "Total usage");
    let below = area.bottom();
    let seconds = format!("{} s ago", SPAN.as_secs());
    style.text(ui, pos2(plot.left(), below), Align2::LEFT_BOTTOM, seconds);
    style.text(ui, pos2(plot.right(), below), Align2::RIGHT_BOTTOM, "Now");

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
    let fill_color = style.series.gamma_multiply(0.15);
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
    painter.add(Shape::line(points.clone(), Stroke::new(2.0, style.series)));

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
        painter.vline(points[i].x, plot.y_range(), (1.0, style.ink));
        painter.circle_filled(points[i], 4.0, style.series);
        let when = match ago(time).round() as u32 {
            0 => "Now".to_string(),
            s => format!("{s} s ago"),
        };
        hover.on_hover_text_at_pointer(format!("{when}: {usage:.0}%"));
    }
}

/// One bar per logical CPU. `slots` is how many the widest group has, so that
/// stacked groups line up.
fn core_bars(
    ui: &mut Ui,
    style: &Style,
    area: Rect,
    title: &str,
    cpus: &[usize],
    slots: usize,
    core_load: &HashMap<usize, f32>,
) {
    let plot = style.frame(ui, area, title);
    let slot = plot.width() / slots as f32;
    let bar = (slot - 2.0).clamp(1.0, 24.0);
    // Thin the core numbers out when there is no room for each.
    let label_every = (18.0 / slot).ceil().max(1.0) as usize;
    for (i, cpu) in cpus.iter().enumerate() {
        let x = plot.left() + slot * i as f32;
        let center = x + slot / 2.0;
        let load = core_load.get(cpu).copied().unwrap_or(0.0);
        // The whole column reacts to the pointer, not just the bar.
        let column = Rect::from_x_y_ranges(x..=x + slot, plot.y_range());
        let hover = ui.interact(column, ui.scope_id().with(("core", *cpu)), Sense::hover());
        if hover.hovered() {
            ui.painter().rect_filled(column, 0.0, style.grid);
        }
        let rect = Rect::from_min_max(
            pos2(center - bar / 2.0, y_of(plot, load)),
            pos2(center + bar / 2.0, plot.bottom()),
        );
        let radius = CornerRadius {
            nw: 4,
            ne: 4,
            sw: 0,
            se: 0,
        };
        ui.painter().rect_filled(rect, radius, style.series);
        hover.on_hover_text(format!("Core {cpu}: {load:.0}%"));
        if i % label_every == 0 {
            let at = pos2(center, area.bottom());
            style.text(ui, at, Align2::CENTER_BOTTOM, cpu);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
