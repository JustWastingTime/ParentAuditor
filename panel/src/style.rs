//! Look and feel: a dark theme with soft cards and an uma-pink accent.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Response, RichText, Stroke, TextStyle, Ui};

pub const BG: Color32 = Color32::from_rgb(20, 21, 28);
pub const BG_BAR: Color32 = Color32::from_rgb(27, 29, 38);
pub const CARD: Color32 = Color32::from_rgb(33, 35, 46);
pub const CARD_2: Color32 = Color32::from_rgb(40, 43, 56);
pub const LINE: Color32 = Color32::from_rgb(52, 55, 70);
pub const TEXT: Color32 = Color32::from_rgb(232, 233, 240);
pub const MUTED: Color32 = Color32::from_rgb(150, 154, 172);
pub const FAINT: Color32 = Color32::from_rgb(98, 102, 120);
pub const ACCENT: Color32 = Color32::from_rgb(232, 92, 140);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(150, 50, 90);
pub const GOOD: Color32 = Color32::from_rgb(90, 200, 120);
pub const WARN: Color32 = Color32::from_rgb(245, 170, 60);
pub const BAD: Color32 = Color32::from_rgb(240, 80, 80);
pub const SPARK_BLUE: Color32 = Color32::from_rgb(80, 150, 255);
pub const SPARK_PINK: Color32 = Color32::from_rgb(255, 110, 170);
pub const SPARK_GREEN: Color32 = Color32::from_rgb(90, 210, 120);
pub const SPARK_WHITE: Color32 = Color32::from_rgb(200, 203, 215);
pub const SPARK_RACE: Color32 = Color32::from_rgb(130, 134, 150);
/// Bonus, Nice to have, Essential (`scoring::SKILL_LEVELS`), on every tab.
pub const LEVEL_COLORS: [Color32; 3] = [SPARK_BLUE, WARN, ACCENT];
/// Text on a chip filled with a level's colour.
pub const ON_LEVEL: Color32 = Color32::from_rgb(20, 20, 26);

/// Add system fonts that have the symbols we use (★ etc.) as fallbacks.
fn add_fallback_fonts(ctx: &egui::Context) {
    let candidates = [
        "C:\\Windows\\Fonts\\seguisym.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    let mut fonts = egui::FontDefinitions::default();
    let mut added = false;
    for (i, path) in candidates.iter().enumerate() {
        if let Ok(bytes) = std::fs::read(path) {
            let name = format!("fallback{i}");
            fonts.font_data.insert(name.clone(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            for fam in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push(name.clone());
            }
            added = true;
        }
    }
    if added {
        ctx.set_fonts(fonts);
    }
}

pub fn apply_style(ctx: &egui::Context) {
    add_fallback_fonts(ctx);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = Color32::from_rgb(16, 17, 23);
    v.faint_bg_color = CARD;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = ACCENT_DARK;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;
    let r = CornerRadius::same(8);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    // Slider rails and checkbox boxes use bg_fill; buttons use weak_bg_fill.
    v.widgets.inactive.bg_fill = Color32::from_rgb(72, 76, 98);
    v.widgets.inactive.weak_bg_fill = CARD_2;
    v.widgets.hovered.bg_fill = Color32::from_rgb(56, 60, 78);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(56, 60, 78);
    v.widgets.active.bg_fill = ACCENT_DARK;
    v.widgets.active.weak_bg_fill = ACCENT_DARK;
    v.window_corner_radius = CornerRadius::same(12);
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 7.0);
        s.spacing.button_padding = egui::vec2(12.0, 5.0);
        s.spacing.slider_width = 200.0;
        s.spacing.interact_size.y = 24.0;
        s.text_styles = [
            (TextStyle::Heading, FontId::new(18.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
    });
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(CornerRadius::same(10))
        .stroke(Stroke::new(1.0, LINE))
        .inner_margin(Margin::symmetric(14, 10))
}

pub fn sub_card() -> egui::Frame {
    egui::Frame::new().fill(CARD_2).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(10))
}

pub fn heading(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(s).heading().strong().color(TEXT));
    ui.add_space(2.0);
}

/// A titled card that folds open/closed.
pub fn section(ui: &mut Ui, title: &str, open: bool, add: impl FnOnce(&mut Ui)) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::CollapsingHeader::new(RichText::new(title).size(15.0).strong().color(TEXT))
            .default_open(open)
            .show(ui, add);
    });
    ui.add_space(8.0);
}

pub fn weight(ui: &mut Ui, label: &str, v: &mut f32, lo: f32, hi: f32) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(150.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(150.0);
            ui.add(egui::Label::new(RichText::new(label).color(TEXT)).truncate());
        });
        ui.add(egui::Slider::new(v, lo..=hi).step_by(0.05).max_decimals(2).trailing_fill(true));
    });
}

pub fn pill(ui: &mut Ui, s: &str, col: Color32) {
    egui::Frame::new()
        .fill(col.gamma_multiply(0.18))
        .stroke(Stroke::new(1.0, col.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| ui.label(RichText::new(s).small().strong().color(col)));
}

pub fn grade_chip(ui: &mut Ui, s: &str, col: Color32) {
    egui::Frame::new()
        .fill(col)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| ui.label(RichText::new(s).small().strong().color(Color32::from_rgb(20, 20, 24))));
}

/// A clickable "● Red 4" pill for the results summary.
pub fn count_pill(ui: &mut Ui, title: &str, n: usize, col: Color32, selected: bool) -> Response {
    let r = egui::Frame::new()
        .fill(if selected { col.gamma_multiply(0.22) } else { CARD })
        .stroke(Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { col } else { LINE }))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(n.to_string()).strong().color(col));
                ui.label(RichText::new(title).color(TEXT));
            });
        })
        .response;
    r.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A pushpin: upright and pink when `on`, tilted and grey when off.
pub fn pin_button(ui: &mut Ui, on: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(egui::Vec2::splat(30.0), egui::Sense::click());
    let fill = if on {
        ACCENT_DARK
    } else if r.hovered() {
        LINE
    } else {
        CARD_2
    };
    let col = if on { Color32::WHITE } else { MUTED };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), fill);
    let rot = egui::emath::Rot2::from_angle(if on { 0.0 } else { 0.7 });
    let at = |x: f32, y: f32| rect.center() + rot * egui::vec2(x, y);
    let shape = |pts: Vec<egui::Pos2>| egui::Shape::convex_polygon(pts, col, Stroke::NONE);
    p.add(shape(vec![at(-4.5, -9.0), at(4.5, -9.0), at(4.5, -6.5), at(-4.5, -6.5)])); // cap
    p.add(shape(vec![at(-2.8, -6.5), at(2.8, -6.5), at(3.4, -0.5), at(-3.4, -0.5)])); // body
    p.add(shape(vec![at(-6.0, -0.5), at(6.0, -0.5), at(6.0, 2.0), at(-6.0, 2.0)])); // collar
    p.line_segment([at(0.0, 2.0), at(0.0, 9.5)], Stroke::new(1.6, col)); // needle
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn empty_state(ui: &mut Ui, s: &str) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| ui.label(RichText::new(s).size(15.0).color(MUTED)));
}
