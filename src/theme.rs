//! Colour palette, typography and global egui styling.

use std::fs;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, RichText,
    Stroke, TextStyle, Visuals,
};

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

pub const BG: Color32 = Color32::from_rgb(15, 18, 23);
pub const PANEL: Color32 = Color32::from_rgb(20, 25, 32);
pub const PANEL_ALT: Color32 = Color32::from_rgb(24, 30, 38);
pub const SURFACE: Color32 = Color32::from_rgb(28, 35, 45);
pub const ELEVATED: Color32 = Color32::from_rgb(35, 43, 55);
pub const OVERLAY: Color32 = Color32::from_rgb(38, 47, 60);
pub const BORDER: Color32 = Color32::from_rgb(43, 52, 65);
pub const BORDER_SOFT: Color32 = Color32::from_rgb(33, 41, 52);
pub const TEXT: Color32 = Color32::from_rgb(232, 236, 242);
pub const TEXT_DIM: Color32 = Color32::from_rgb(160, 170, 184);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(108, 119, 134);
pub const ACCENT: Color32 = Color32::from_rgb(241, 178, 88);
pub const ACCENT_BRIGHT: Color32 = Color32::from_rgb(255, 211, 143);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(27, 20, 9);
pub const ACCENT_TINT: Color32 = Color32::from_rgb(52, 42, 27);
pub const DANGER: Color32 = Color32::from_rgb(255, 123, 114);
pub const DANGER_TINT: Color32 = Color32::from_rgb(55, 31, 33);
pub const SUCCESS: Color32 = Color32::from_rgb(111, 208, 140);

pub const ROLL_BG: Color32 = Color32::from_rgb(12, 15, 20);
pub const ROW_WHITE: Color32 = Color32::from_rgb(19, 26, 35);
pub const ROW_BLACK: Color32 = Color32::from_rgb(12, 16, 21);
pub const ROW_C_SEPARATOR: Color32 = Color32::from_rgb(45, 55, 69);
pub const GRID_BAR: Color32 = Color32::from_rgb(42, 52, 66);
pub const GRID_BEAT: Color32 = Color32::from_rgb(26, 33, 43);
pub const GRID_SUB: Color32 = Color32::from_rgb(19, 25, 33);
pub const RULER_BG: Color32 = Color32::from_rgb(18, 23, 30);
pub const KEY_WHITE: Color32 = Color32::from_rgb(219, 225, 233);
pub const KEY_WHITE_EDGE: Color32 = Color32::from_rgb(159, 169, 182);
pub const KEY_BLACK: Color32 = Color32::from_rgb(27, 33, 42);
pub const KEY_LABEL: Color32 = Color32::from_rgb(38, 45, 56);
pub const KEY_LABEL_DIM: Color32 = Color32::from_rgb(88, 99, 114);

pub const TRACK_COLORS: [Color32; 16] = [
    Color32::from_rgb(242, 166, 90),  // orange
    Color32::from_rgb(91, 192, 235),  // sky
    Color32::from_rgb(155, 197, 61),  // lime
    Color32::from_rgb(229, 89, 52),   // red-orange
    Color32::from_rgb(199, 146, 234), // lavender
    Color32::from_rgb(67, 214, 181),  // mint
    Color32::from_rgb(244, 211, 94),  // yellow
    Color32::from_rgb(255, 122, 162), // pink
    Color32::from_rgb(108, 140, 255), // indigo
    Color32::from_rgb(122, 223, 187), // seafoam
    Color32::from_rgb(224, 164, 88),  // amber
    Color32::from_rgb(184, 184, 255), // periwinkle
    Color32::from_rgb(212, 225, 87),  // chartreuse
    Color32::from_rgb(255, 138, 101), // salmon
    Color32::from_rgb(77, 208, 225),  // cyan
    Color32::from_rgb(206, 147, 216), // orchid
];

pub fn track_color(index: usize) -> Color32 {
    TRACK_COLORS[index % TRACK_COLORS.len()]
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

pub fn alpha(color: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

/// Notes get slightly darker and more transparent at low velocities, while
/// still staying legible in a dense arrangement.
pub fn note_fill(base: Color32, velocity: u8) -> Color32 {
    let v = (velocity.min(127) as f32 / 127.0).clamp(0.0, 1.0);
    let shaded = mix(base, Color32::from_rgb(20, 24, 31), (1.0 - v) * 0.22);
    alpha(shaded, 215 + (v * 35.0) as u8)
}

// ---------------------------------------------------------------------------
// Typography
// ---------------------------------------------------------------------------

pub const FAMILY_SEMIBOLD: &str = "mv-semibold";
pub const FAMILY_BOLD: &str = "mv-bold";

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(Arc::from(FAMILY_SEMIBOLD)))
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(Arc::from(FAMILY_BOLD)))
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn text(text: impl Into<String>, font: FontId, color: Color32) -> RichText {
    RichText::new(text).font(font).color(color)
}

/// Load modern Windows UI fonts at runtime, with graceful fallbacks. Nothing
/// is bundled or redistributed; if a font is missing egui's defaults remain.
pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    let ui_regular = load_font(&mut fonts, "mv-ui", "segoeui.ttf");
    let ui_semibold = load_font(&mut fonts, "mv-ui-semibold", "seguisb.ttf");
    let ui_bold = load_font(&mut fonts, "mv-ui-bold", "segoeuib.ttf");
    let ui_mono = load_font(&mut fonts, "mv-mono", "consola.ttf");

    let mut cjk = Vec::new();
    for (name, file, index) in [
        ("mv-cjk", "msyh.ttc", 0u32),
        ("mv-cjk-jp", "msgothic.ttc", 0),
        ("mv-cjk-kr", "malgun.ttf", 0),
    ] {
        let path = std::env::var_os("WINDIR")
            .map(|w| std::path::PathBuf::from(w).join("Fonts").join(file))
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows\Fonts").join(file));
        if let Ok(bytes) = fs::read(path) {
            fonts.font_data.insert(
                name.to_string(),
                Arc::new(FontData::from_blob(Arc::new(bytes), index)),
            );
            cjk.push(name.to_string());
            break; // one broad East-Asian fallback is enough
        }
    }

    let defaults = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let default_mono = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    let mut proportional = Vec::new();
    if ui_regular {
        proportional.push("mv-ui".to_string());
    }
    proportional.extend(defaults.iter().cloned());
    proportional.extend(cjk.iter().cloned());

    let mut semibold = Vec::new();
    if ui_semibold {
        semibold.push("mv-ui-semibold".to_string());
    } else if ui_regular {
        semibold.push("mv-ui".to_string());
    }
    semibold.extend(defaults.iter().cloned());
    semibold.extend(cjk.iter().cloned());

    let mut bold_family = Vec::new();
    if ui_bold {
        bold_family.push("mv-ui-bold".to_string());
    } else if ui_semibold {
        bold_family.push("mv-ui-semibold".to_string());
    } else if ui_regular {
        bold_family.push("mv-ui".to_string());
    }
    bold_family.extend(defaults.iter().cloned());
    bold_family.extend(cjk.iter().cloned());

    let mut monospace = Vec::new();
    if ui_mono {
        monospace.push("mv-mono".to_string());
    }
    monospace.extend(default_mono);
    monospace.extend(cjk.iter().cloned());

    fonts
        .families
        .insert(FontFamily::Proportional, proportional);
    fonts.families.insert(
        FontFamily::Name(Arc::from(FAMILY_SEMIBOLD)),
        semibold,
    );
    fonts
        .families
        .insert(FontFamily::Name(Arc::from(FAMILY_BOLD)), bold_family);
    fonts.families.insert(FontFamily::Monospace, monospace);

    ctx.set_fonts(fonts);
}

fn load_font(fonts: &mut FontDefinitions, key: &str, file: &str) -> bool {
    let path = std::env::var_os("WINDIR")
        .map(|w| std::path::PathBuf::from(w).join("Fonts").join(file))
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows\Fonts").join(file));
    match fs::read(path) {
        Ok(bytes) => {
            fonts.font_data.insert(
                key.to_string(),
                Arc::new(FontData::from_owned(bytes)),
            );
            true
        }
        Err(_) => false,
    }
}

pub fn install_style(ctx: &Context) {
    ctx.all_styles_mut(|style| {
    style.text_styles.insert(TextStyle::Body, regular(13.5));
    style.text_styles.insert(TextStyle::Button, regular(13.0));
    style.text_styles.insert(TextStyle::Small, regular(11.5));
    style.text_styles.insert(TextStyle::Monospace, mono(12.5));
    style.text_styles.insert(TextStyle::Heading, semi(22.0));

    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.interact_size = egui::vec2(32.0, 32.0);
    style.spacing.menu_margin = egui::Margin::same(8);
    style.spacing.tooltip_width = 360.0;
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.floating = true;

    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = BG;
    visuals.window_fill = ELEVATED;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.extreme_bg_color = ROLL_BG;
    visuals.faint_bg_color = PANEL_ALT;
    visuals.code.bg_color = PANEL_ALT;
    visuals.hyperlink_color = ACCENT;
    visuals.warn_fg_color = ACCENT;
    visuals.error_fg_color = DANGER;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(241, 178, 88, 48);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SOFT);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);
    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.weak_bg_fill = SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.bg_fill = ELEVATED;
    visuals.widgets.hovered.weak_bg_fill = ELEVATED;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(63, 75, 92));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.bg_fill = OVERLAY;
    visuals.widgets.active.weak_bg_fill = OVERLAY;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, Color32::from_rgb(83, 97, 117));
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.widgets.open.bg_fill = ELEVATED;
    visuals.widgets.open.weak_bg_fill = ELEVATED;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 12],
        blur: 36,
        spread: 0,
        color: Color32::from_black_alpha(150),
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };

    style.visuals = visuals;
    });
}
