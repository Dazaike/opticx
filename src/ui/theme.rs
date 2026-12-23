//! A plain Windows dark look, laid out after the DroidCam client.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
};

pub const WINDOW: Color32 = Color32::from_rgb(0x20, 0x20, 0x20);
pub const FACE: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
pub const BORDER: Color32 = Color32::from_rgb(0x55, 0x55, 0x55);
pub const GROUP: Color32 = Color32::from_rgb(0x42, 0x42, 0x42);
pub const HOVER: Color32 = Color32::from_rgb(0x40, 0x40, 0x40);
pub const PRESSED: Color32 = Color32::from_rgb(0x1f, 0x3a, 0x50);
pub const ACCENT: Color32 = Color32::from_rgb(0x4c, 0xc2, 0xff);
pub const TEXT: Color32 = Color32::from_rgb(0xf0, 0xf0, 0xf0);
pub const MUTED: Color32 = Color32::from_rgb(0x9a, 0x9a, 0x9a);
pub const RED: Color32 = Color32::from_rgb(0xff, 0x8a, 0x80);
pub const GREEN: Color32 = Color32::from_rgb(0x6c, 0xcb, 0x5f);
pub const SKY: Color32 = Color32::from_rgb(0x38, 0xbd, 0xf8);

pub fn white(a: f32) -> Color32 {
    Color32::from_white_alpha((a * 255.0).round() as u8)
}

pub fn black(a: f32) -> Color32 {
    Color32::from_black_alpha((a * 255.0).round() as u8)
}

pub fn fade(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a)
}

pub fn sans(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    let mut load = |name: &str, file: &str| {
        let bytes = std::fs::read(format!(r"C:\Windows\Fonts\{file}")).ok()?;
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
        Some(name.to_owned())
    };
    let segoe = load("segoe", "segoeui.ttf");
    let segoe_bold = load("segoe-bold", "segoeuib.ttf");
    let proportional = fonts.families[&FontFamily::Proportional].clone();
    let with = |first: Option<String>, rest: &[String]| -> Vec<String> {
        first.into_iter().chain(rest.iter().cloned()).collect()
    };
    let sans_family = with(segoe, &proportional);
    fonts.families.insert(
        FontFamily::Name("bold".into()),
        with(segoe_bold, &sans_family),
    );
    fonts.families.insert(FontFamily::Proportional, sans_family);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(TextStyle::Body, sans(12.5));
        style.text_styles.insert(TextStyle::Button, sans(12.5));
        style.text_styles.insert(TextStyle::Small, sans(11.0));
        style.interaction.selectable_labels = false;
        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 3.0);
        style.spacing.slider_width = 130.0;
        style.spacing.combo_width = 160.0;
        let v = &mut style.visuals;
        v.panel_fill = WINDOW;
        v.window_fill = Color32::from_rgb(0x2b, 0x2b, 0x2b);
        v.extreme_bg_color = Color32::from_rgb(0x18, 0x18, 0x18);
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = PRESSED;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.slider_trailing_fill = true;
        let radius = CornerRadius::same(2);
        for (w, fill, border) in [
            (&mut v.widgets.inactive, FACE, BORDER),
            (&mut v.widgets.hovered, HOVER, ACCENT),
            (&mut v.widgets.active, PRESSED, ACCENT),
            (&mut v.widgets.open, PRESSED, ACCENT),
        ] {
            w.weak_bg_fill = fill;
            w.bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, border);
            w.fg_stroke = Stroke::new(1.0, TEXT);
            w.corner_radius = radius;
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, GROUP);
        v.widgets.noninteractive.corner_radius = radius;
    });
}
