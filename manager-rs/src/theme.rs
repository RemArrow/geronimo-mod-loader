//! The WPF manager's dark theme (manager/Theme.xaml) in egui.
use eframe::egui::{self, Color32 as C, FontFamily, FontId, Frame, Margin, RichText, Stroke, TextStyle, Ui};

pub const BG: C = C::from_rgb(0x17, 0x19, 0x1D);
pub const PANEL: C = C::from_rgb(0x20, 0x23, 0x29);
pub const HI: C = C::from_rgb(0x29, 0x2D, 0x34);
pub const LINE: C = C::from_rgb(0x39, 0x3E, 0x47);
pub const FG: C = C::from_rgb(0xEC, 0xEE, 0xF1);
pub const DIM: C = C::from_rgb(0xA9, 0xB0, 0xBB);
pub const ACCENT: C = C::from_rgb(0xA6, 0xC6, 0xEE);
pub const ON_ACCENT: C = C::from_rgb(0x14, 0x1D, 0x2A);
pub const GOOD: C = C::from_rgb(0x5C, 0xC4, 0x88);
pub const BAD: C = C::from_rgb(0xFF, 0x8F, 0x8C);
pub const RAIL: C = C::from_rgb(0x1C, 0x1F, 0x24);
pub const SELECTED: C = C::from_rgb(0x2A, 0x34, 0x42);
pub const WARN: C = C::from_rgb(0xFF, 0xD2, 0x8A);
const WARN_BG: C = C::from_rgb(0x30, 0x27, 0x1B);

pub fn apply(ctx: &egui::Context) {
    // Segoe UI from Windows itself; egui's font is the fallback elsewhere
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), egui::FontData::from_owned(bytes).into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    ctx.set_fonts(fonts);
    let mut st = (*ctx.style()).clone();
    for (style, size) in [(TextStyle::Heading, 20.0), (TextStyle::Body, 14.0), (TextStyle::Button, 13.5), (TextStyle::Small, 12.0)] {
        st.text_styles.insert(style, FontId::proportional(size));
    }
    st.spacing.item_spacing = egui::vec2(8.0, 7.0);
    st.spacing.button_padding = egui::vec2(12.0, 6.0);
    let v = &mut st.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0_f32, LINE);
    v.extreme_bg_color = RAIL;
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = SELECTED;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke.color = FG;
    w.noninteractive.bg_stroke.color = LINE;
    for (s, edge) in [(&mut w.inactive, LINE), (&mut w.hovered, DIM), (&mut w.active, ACCENT), (&mut w.open, DIM)] {
        s.weak_bg_fill = HI;
        s.bg_fill = HI;
        s.bg_stroke = Stroke::new(1.0_f32, edge);
        s.fg_stroke.color = FG;
        s.corner_radius = 4.into();
        s.expansion = 0.0;
    }
    v.override_text_color = None;
    ctx.set_style(st);
}

pub fn bar(fill: C, x: i8, y: i8) -> Frame { Frame::new().fill(fill).inner_margin(Margin::symmetric(x, y)) }

pub fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    bar(PANEL, 16, 12).stroke(Stroke::new(1.0_f32, LINE)).corner_radius(6).show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
}

pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(ON_ACCENT).strong()).fill(ACCENT)
}

pub fn badge(ui: &mut Ui, text: &str, color: C) {
    bar(color.gamma_multiply(0.15), 6, 1).corner_radius(3).show(ui, |ui| ui.label(RichText::new(text).small().color(color)));
}

pub fn warning(ui: &mut Ui, text: &str) {
    bar(WARN_BG, 10, 6).corner_radius(4).show(ui, |ui| ui.label(RichText::new(text).color(WARN)));
}

pub fn dim(text: impl Into<String>) -> RichText { RichText::new(text.into()).color(DIM) }

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).heading().color(FG));
    ui.add_space(4.0);
}

/// An on/off switch.
pub fn switch(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let (rect, mut r) = ui.allocate_exact_size(egui::vec2(34.0, 18.0), egui::Sense::click());
    if r.clicked() { *on = !*on; r.mark_changed(); }
    let t = ui.ctx().animate_bool(r.id, *on);
    let p = ui.painter();
    p.rect_filled(rect, 9, if *on { ACCENT } else { LINE });
    p.circle_filled(egui::pos2(egui::lerp(rect.left() + 9.0..=rect.right() - 9.0, t), rect.center().y), 6.5, if *on { ON_ACCENT } else { DIM });
    if r.has_focus() { p.rect_stroke(rect.expand(2.0), 11, Stroke::new(1.0_f32, FG), egui::StrokeKind::Outside); }
    r
}
