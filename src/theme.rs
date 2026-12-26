//! The window's look: colors, spacing, fonts and a few shared widgets.

use crate::topology::{Topology, format_list, label};
use eframe::egui::containers::menu::MenuButton;
use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::{
    self, Atom, Color32, Context, CornerRadius, Direction, FontData, FontDefinitions, FontFamily,
    FontId, Frame, InnerResponse, Margin, Rect, RichText, Shape, Stroke, TextStyle, Theme, Ui,
    Visuals, vec2,
};
use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;

const BOLD: &str = "bold";

pub struct Palette {
    pub background: Color32,
    pub card: Color32,
    pub border: Color32,
    /// Fill of buttons and of the empty part of bars.
    pub control: Color32,
    pub hovered: Color32,
    /// Fill of checkboxes, which are small and need to stand out more.
    pub checkbox: Color32,
    pub ink: Color32,
    pub dim: Color32,
    /// Total usage, the selected tab and the main button of a dialog.
    pub accent: Color32,
    pub on_accent: Color32,
    /// 3D Cache cores, or all cores when there is only one kind.
    pub cache: Color32,
    pub freq: Color32,
    pub memory: Color32,
    pub warn: Color32,
    pub error: Color32,
}

// Blue and orange stay apart for people with any kind of color blindness.
const DARK: Palette = Palette {
    background: Color32::from_rgb(0x15, 0x17, 0x1a),
    card: Color32::from_rgb(0x1e, 0x21, 0x26),
    border: Color32::from_rgb(0x2d, 0x31, 0x38),
    control: Color32::from_rgb(0x2b, 0x2f, 0x36),
    hovered: Color32::from_rgb(0x38, 0x3d, 0x46),
    checkbox: Color32::from_rgb(0x4d, 0x54, 0x5f),
    ink: Color32::from_rgb(0xe6, 0xe8, 0xeb),
    dim: Color32::from_rgb(0x9a, 0xa1, 0xab),
    accent: Color32::from_rgb(0x2f, 0xb3, 0x9a),
    on_accent: Color32::from_rgb(0x08, 0x1c, 0x18),
    cache: Color32::from_rgb(0x3d, 0x8f, 0xec),
    freq: Color32::from_rgb(0xe0, 0x7f, 0x35),
    memory: Color32::from_rgb(0xa3, 0x86, 0xf0),
    warn: Color32::from_rgb(0xe3, 0xb3, 0x41),
    error: Color32::from_rgb(0xf2, 0x77, 0x7a),
};

const LIGHT: Palette = Palette {
    background: Color32::from_rgb(0xf1, 0xf3, 0xf5),
    card: Color32::from_rgb(0xff, 0xff, 0xff),
    border: Color32::from_rgb(0xdd, 0xe1, 0xe6),
    control: Color32::from_rgb(0xe9, 0xec, 0xf0),
    hovered: Color32::from_rgb(0xdb, 0xe0, 0xe6),
    checkbox: Color32::from_rgb(0xc2, 0xc9, 0xd1),
    ink: Color32::from_rgb(0x1c, 0x20, 0x24),
    dim: Color32::from_rgb(0x5f, 0x68, 0x73),
    accent: Color32::from_rgb(0x0d, 0x7d, 0x68),
    on_accent: Color32::from_rgb(0xff, 0xff, 0xff),
    cache: Color32::from_rgb(0x25, 0x7d, 0xe0),
    freq: Color32::from_rgb(0xcf, 0x64, 0x16),
    memory: Color32::from_rgb(0x7a, 0x56, 0xd0),
    warn: Color32::from_rgb(0x8a, 0x61, 0x00),
    error: Color32::from_rgb(0xc4, 0x31, 0x3a),
};

pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

impl Palette {
    /// The color of a core group, if it has one of its own.
    pub fn group(&self, spec: &str) -> Option<Color32> {
        match spec {
            "3dcache" | "3dcache-nz" => Some(self.cache),
            "freq" => Some(self.freq),
            _ => None,
        }
    }
}

pub fn apply(ctx: &Context) {
    ctx.set_fonts(fonts());
    for (theme, colors) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.set_visuals_of(theme, visuals(theme, colors));
    }
    ctx.all_styles_mut(|style| {
        let proportional = |size| FontId::proportional(size);
        style.text_styles.extend([
            (TextStyle::Small, proportional(11.5)),
            (TextStyle::Body, proportional(13.5)),
            (TextStyle::Button, proportional(13.5)),
            (TextStyle::Heading, FontId::new(17.0, bold_family())),
        ]);
        let spacing = &mut style.spacing;
        spacing.item_spacing = vec2(8.0, 5.0);
        spacing.button_padding = vec2(10.0, 4.0);
        spacing.interact_size.y = 26.0;
        spacing.menu_margin = Margin::same(6);
        spacing.window_margin = Margin::same(16);
    });
}

fn visuals(theme: Theme, colors: &Palette) -> Visuals {
    let mut v = theme.default_visuals();
    v.panel_fill = colors.background;
    v.window_fill = colors.card;
    v.window_stroke = Stroke::new(1.0, colors.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = colors.background;
    v.faint_bg_color = colors.background;
    v.weak_text_color = Some(colors.dim);
    v.warn_fg_color = colors.warn;
    v.error_fg_color = colors.error;
    v.selection.bg_fill = colors.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, colors.ink);

    let w = &mut v.widgets;
    for (state, fill, border) in [
        (&mut w.noninteractive, colors.card, colors.border),
        (&mut w.inactive, colors.control, Color32::TRANSPARENT),
        (&mut w.hovered, colors.hovered, Color32::TRANSPARENT),
        (&mut w.active, colors.hovered, colors.accent),
        (&mut w.open, colors.control, Color32::TRANSPARENT),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, border);
        state.fg_stroke = Stroke::new(1.0, colors.ink);
        state.corner_radius = CornerRadius::same(6);
        state.expansion = 0.0;
    }

    w.inactive.bg_fill = colors.checkbox;
    w.hovered.bg_fill = colors.checkbox;

    v.table.striped = false;
    v.table.header_stroke = Stroke::new(1.0, colors.border);
    v.table.hovered_row_fill = Some(colors.control);
    v.table.selected_row_fill = Some(colors.accent.gamma_multiply(0.25));
    v.table.cell_margin = Margin::symmetric(6, 2);
    v
}

/// The desktop's own font, with the bundled one as fallback.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let bundled = fonts.families[&FontFamily::Proportional].clone();
    for (family, name, pattern, weight) in [
        (FontFamily::Proportional, "system", "sans-serif", 400.0),
        (bold_family(), "system-bold", "sans-serif:semibold", 600.0),
    ] {
        let mut names = bundled.clone();
        if let Some(font) = system_font(pattern, weight) {
            fonts.font_data.insert(name.to_string(), Arc::new(font));
            names.insert(0, name.to_string());
        }
        fonts.families.insert(family, names);
    }
    fonts
}

fn system_font(pattern: &str, weight: f32) -> Option<FontData> {
    let output = Command::new("fc-match")
        .args(["-f", "%{index}\n%{file}", pattern])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let (index, file) = text.split_once('\n')?;
    // Other formats cannot be drawn, and a broken font would stop the window.
    if ![".ttf", ".otf", ".ttc"].iter().any(|e| file.ends_with(e)) {
        return None;
    }
    let mut font = FontData::from_owned(std::fs::read(file).ok()?);
    // The upper half numbers the named styles of a variable font.
    font.index = index.parse::<u32>().ok()? & 0xffff;
    let axes = font.variation_axes();
    if axes.iter().any(|a| a.tag == "wght") {
        font.tweak.coords = VariationCoords::new([(b"wght", weight)]);
    }
    Some(font)
}

fn bold_family() -> FontFamily {
    FontFamily::Name(BOLD.into())
}

pub fn bold(text: impl Into<String>) -> RichText {
    RichText::new(text).family(bold_family())
}

/// A raised box that holds one part of the window.
pub fn card(ui: &Ui) -> Frame {
    let colors = palette(ui);
    Frame::new()
        .fill(colors.card)
        .stroke(Stroke::new(1.0, colors.border))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(12, 10))
}

/// The button that does what a dialog is for.
pub fn primary(ui: &Ui, text: &str) -> egui::Button<'static> {
    let colors = palette(ui);
    egui::Button::new(bold(text).color(colors.on_accent)).fill(colors.accent)
}

pub fn dot(color: Color32) -> Atom<'static> {
    Atom::paint(vec2(8.0, 8.0), move |ui, args| {
        ui.painter().circle_filled(args.rect.center(), 4.0, color);
    })
}

/// A button that opens a menu, marked with a small arrow.
pub fn dropdown<R>(
    ui: &mut Ui,
    color: Option<Color32>,
    text: impl Into<RichText>,
    content: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<Option<R>> {
    let dim = palette(ui).dim;
    let arrow = Atom::paint(vec2(8.0, 5.0), move |ui, args| {
        ui.painter()
            .add(triangle(args.rect, Direction::TopDown, dim));
    });
    let text = text.into();
    let button = match color {
        Some(color) => egui::Button::new((dot(color), text, arrow)),
        None => egui::Button::new((text, arrow)),
    };
    let (response, inner) = MenuButton::from_button(button.gap(7.0)).ui(ui, content);
    InnerResponse::new(inner.map(|i| i.inner), response)
}

/// Gives the entries of a menu more room than egui does.
pub fn roomy_menu(ui: &mut Ui) {
    ui.spacing_mut().button_padding = vec2(8.0, 4.0);
}

/// Text in a menu, in line with that of its entries.
pub fn menu_text(ui: &mut Ui, text: RichText) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(text);
        ui.add_space(8.0);
    });
}

/// Drawn as a shape because the bundled fonts do not reliably have arrows.
pub fn triangle(area: Rect, points_to: Direction, color: Color32) -> Shape {
    let points = match points_to {
        Direction::BottomUp => [area.left_bottom(), area.center_top(), area.right_bottom()],
        Direction::TopDown => [area.left_top(), area.right_top(), area.center_bottom()],
        Direction::LeftToRight => [area.left_top(), area.right_center(), area.left_bottom()],
        Direction::RightToLeft => [area.right_top(), area.right_bottom(), area.left_center()],
    };
    Shape::convex_polygon(points.to_vec(), color, Stroke::NONE)
}

/// Names for lists of cores, so that the tables can say "3D Cache" instead of
/// "0-7,16-23".
pub struct CoreNames(HashMap<String, String>);

impl CoreNames {
    pub fn new(topology: &Topology) -> Self {
        let mut names = HashMap::new();
        let others = topology.groups.keys().map(String::as_str);
        for name in ["all", "3dcache", "3dcache-nz", "freq"]
            .into_iter()
            .chain(others)
        {
            if let Some(cpus) = topology.groups.get(name) {
                names.entry(format_list(cpus)).or_insert(name.to_string());
            }
        }
        Self(names)
    }

    /// The group these cores make up, and the text to show for them.
    pub fn describe(&self, cores: &str) -> (Option<&str>, String) {
        match self.0.get(cores) {
            Some(name) => (Some(name), label(name)),
            None => (None, cores.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::parse_list;

    #[test]
    fn names_known_cores() {
        let set = |s| parse_list(s).unwrap();
        let l3 = vec![(set("0-3"), 96 * 1024), (set("4-7"), 32 * 1024)];
        let topology = Topology::build(set("0-7"), l3, &set("0"), None, None);
        let names = CoreNames::new(&topology);
        let describe = |cores| names.describe(cores);
        assert_eq!(describe("0-3"), (Some("3dcache"), "3D Cache".to_string()));
        assert_eq!(describe("4-7").0, Some("freq"));
        assert_eq!(describe("0-7").0, Some("all"));
        assert_eq!(describe("2,5"), (None, "2,5".to_string()));
    }
}
