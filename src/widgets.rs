//! Small custom-painted controls and icons. Drawing the toolbar buttons and
//! chips ourselves keeps the chrome compact and consistent with the dark DAW
//! palette, and avoids depending on platform emoji glyphs.

use eframe::egui::{
    Color32, CornerRadius, CursorIcon, FontId, Id, Painter, Pos2, Rect, Response, RichText, Sense,
    Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::theme::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Stop,
    Open,
    Follow,
    Fit,
    Tracks,
    Pin,
    Fullscreen,
    Help,
    Eye,
    EyeOff,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Toggle(bool),
}

/// Paint a vector icon centred in a square of side `size` at `center`.
pub fn paint_icon(painter: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let s = size;
    let c = center;
    let p = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    let solid = |pts: Vec<Pos2>| Shape::convex_polygon(pts, color, Stroke::NONE);
    let line = |a: Pos2, b: Pos2, w: f32| Shape::line_segment([a, b], Stroke::new(w, color));

    match icon {
        Icon::Play => {
            painter.add(solid(vec![p(-0.26, -0.40), p(0.44, 0.0), p(-0.26, 0.40)]));
        }
        Icon::Pause => {
            let w = 0.25 * s;
            let h = 0.78 * s;
            let top = c.y - h * 0.5;
            let gap = 0.10 * s;
            let left = Rect::from_min_size(pos2(c.x - gap * 0.5 - w, top), vec2(w, h));
            let right = Rect::from_min_size(pos2(c.x + gap * 0.5, top), vec2(w, h));
            painter.rect_filled(left, CornerRadius::same(1), color);
            painter.rect_filled(right, CornerRadius::same(1), color);
        }
        Icon::Stop => {
            let half = 0.31 * s;
            painter.rect_filled(
                Rect::from_center_size(c, vec2(half * 2.0, half * 2.0)),
                CornerRadius::same(2),
                color,
            );
        }
        Icon::Open => {
            // Folder with a tab.
            let tab = Rect::from_min_max(p(-0.45, -0.36), p(-0.06, -0.14));
            let body = Rect::from_min_max(p(-0.45, -0.24), p(0.45, 0.36));
            painter.rect_filled(tab, CornerRadius::same(1), color);
            painter.rect_filled(body, CornerRadius::same(2), color);
        }
        Icon::Follow => {
            // Target / locate symbol.
            painter.circle_stroke(c, 0.29 * s, Stroke::new(1.6, color));
            painter.circle_filled(c, 0.09 * s, color);
            for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                painter.add(line(
                    p(dx * 0.36, dy * 0.36),
                    p(dx * 0.47, dy * 0.47),
                    1.6,
                ));
            }
        }
        Icon::Fit => {
            // Double-headed horizontal arrow between two side bars.
            painter.add(line(p(-0.44, -0.34), p(-0.44, 0.34), 1.6));
            painter.add(line(p(0.44, -0.34), p(0.44, 0.34), 1.6));
            painter.add(line(p(-0.26, 0.0), p(0.26, 0.0), 1.6));
            painter.add(Shape::line(
                vec![p(-0.12, -0.14), p(-0.27, 0.0), p(-0.12, 0.14)],
                Stroke::new(1.6, color),
            ));
            painter.add(Shape::line(
                vec![p(0.12, -0.14), p(0.27, 0.0), p(0.12, 0.14)],
                Stroke::new(1.6, color),
            ));
        }
        Icon::Tracks => {
            // Three-row list.
            for (i, y) in [-0.27f32, 0.0, 0.27].into_iter().enumerate() {
                let right = match i {
                    0 => 0.40,
                    1 => 0.40,
                    _ => 0.28,
                };
                painter.circle_filled(p(-0.38, y), 0.075 * s, color);
                painter.add(line(p(-0.20, y), p(right, y), 1.7));
            }
        }
        Icon::Pin => {
            // Pushpin: head bar, ring and stem.
            painter.add(line(p(-0.17, -0.38), p(0.17, -0.38), 1.7));
            painter.circle_stroke(p(0.0, -0.09), 0.24 * s, Stroke::new(1.7, color));
            painter.add(line(p(0.0, 0.16), p(0.0, 0.44), 1.8));
        }
        Icon::Fullscreen => {
            // Four outward-facing corner brackets.
            let e = 0.38;
            let l = 0.16;
            for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let cx = sx * e;
                let cy = sy * e;
                painter.add(line(p(cx, cy), p(cx - sx * l, cy), 1.7));
                painter.add(line(p(cx, cy), p(cx, cy - sy * l), 1.7));
            }
        }
        Icon::Help => {
            let g = painter.layout_no_wrap("?".to_string(), bold(15.0), color);
            painter.galley(
                pos2(c.x - g.size().x * 0.5, c.y - g.size().y * 0.5 - 0.5),
                g,
                color,
            );
        }
        Icon::Eye | Icon::EyeOff => {
            let w = 0.43 * s;
            let h = 0.26 * s;
            let stroke = Stroke::new(1.5, color);
            let mut top = Vec::with_capacity(9);
            let mut bottom = Vec::with_capacity(9);
            for i in 0..=8 {
                let t = i as f32 / 8.0;
                let x = c.x - w + 2.0 * w * t;
                let bulge = 4.0 * t * (1.0 - t) * h;
                top.push(pos2(x, c.y - bulge));
                bottom.push(pos2(x, c.y + bulge));
            }
            painter.add(Shape::line(top, stroke));
            painter.add(Shape::line(bottom, stroke));
            painter.circle_filled(c, 0.115 * s, color);
            if icon == Icon::EyeOff {
                painter.add(line(p(-0.36, -0.36), p(0.36, 0.36), 1.7));
            }
        }
        Icon::Close => {
            painter.add(line(p(-0.32, -0.32), p(0.32, 0.32), 1.7));
            painter.add(line(p(0.32, -0.32), p(-0.32, 0.32), 1.7));
        }
    }
}

fn button_colors(
    kind: ButtonKind,
    enabled: bool,
    hovered: bool,
    pressed: bool,
) -> (Color32, Color32, Color32) {
    let transparent = Color32::TRANSPARENT;
    match kind {
        ButtonKind::Primary => {
            if !enabled {
                (mix(SURFACE, PANEL, 0.5), BORDER_SOFT, TEXT_MUTED)
            } else if pressed {
                (mix(ACCENT, ACCENT_TEXT, 0.18), ACCENT, ACCENT_TEXT)
            } else if hovered {
                (ACCENT_BRIGHT, ACCENT_BRIGHT, ACCENT_TEXT)
            } else {
                (ACCENT, ACCENT, ACCENT_TEXT)
            }
        }
        ButtonKind::Secondary => {
            if !enabled {
                (alpha(SURFACE, 110), BORDER_SOFT, TEXT_MUTED)
            } else if pressed {
                (OVERLAY, BORDER, TEXT)
            } else if hovered {
                (ELEVATED, Color32::from_rgb(63, 75, 92), TEXT)
            } else {
                (SURFACE, BORDER, TEXT)
            }
        }
        ButtonKind::Ghost => {
            if !enabled {
                (transparent, transparent, TEXT_MUTED)
            } else if pressed || hovered {
                (SURFACE, BORDER_SOFT, TEXT)
            } else {
                (transparent, transparent, TEXT_DIM)
            }
        }
        ButtonKind::Toggle(on) => {
            if on {
                if pressed {
                    (mix(ACCENT_TINT, ACCENT, 0.28), ACCENT, ACCENT_BRIGHT)
                } else if hovered {
                    (mix(ACCENT_TINT, ACCENT, 0.16), ACCENT, ACCENT_BRIGHT)
                } else {
                    (ACCENT_TINT, mix(ACCENT, BORDER, 0.45), ACCENT_BRIGHT)
                }
            } else if pressed {
                (OVERLAY, BORDER, TEXT)
            } else if hovered {
                (ELEVATED, Color32::from_rgb(63, 75, 92), TEXT)
            } else {
                (SURFACE, BORDER, TEXT_DIM)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_button(
    ui: &mut Ui,
    rect: Rect,
    response: Response,
    label: &str,
    icon: Option<Icon>,
    kind: ButtonKind,
    enabled: bool,
    tooltip: &str,
) -> Response {
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let (fill, border, fg) = button_colors(kind, enabled, hovered, pressed);
    let radius = CornerRadius::same(6);
    let painter = ui.painter();
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, radius, fill);
    }
    if border != Color32::TRANSPARENT {
        painter.rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
    }

    let font = semi(12.5);
    let galley = if label.is_empty() {
        None
    } else {
        Some(painter.layout_no_wrap(label.to_string(), font, fg))
    };
    let icon_size = 15.0f32;
    let gap = 6.0f32;
    let text_w = galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);
    let icon_w = if icon.is_some() { icon_size } else { 0.0 };
    let gap_w = if icon.is_some() && galley.is_some() {
        gap
    } else {
        0.0
    };
    let total = icon_w + gap_w + text_w;
    let mut x = rect.center().x - total * 0.5;
    if let Some(icon) = icon {
        paint_icon(painter, icon, pos2(x + icon_size * 0.5, rect.center().y), icon_size, fg);
        x += icon_size + gap_w;
    }
    if let Some(galley) = galley {
        let h = galley.size().y;
        painter.galley(pos2(x, rect.center().y - h * 0.5), galley, fg);
    }

    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(
            RichText::new(tooltip)
                .font(regular(12.0))
                .color(TEXT),
        )
    }
}

/// Allocate and paint a button in the current layout.
#[allow(clippy::too_many_arguments)]
pub fn button(
    ui: &mut Ui,
    width: f32,
    height: f32,
    label: &str,
    icon: Option<Icon>,
    kind: ButtonKind,
    enabled: bool,
    tooltip: &str,
) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    finish_button(ui, rect, response, label, icon, kind, enabled, tooltip)
}

/// Paint a button at an explicit rectangle (used inside overlay areas).
#[allow(clippy::too_many_arguments)]
pub fn button_at(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    label: &str,
    icon: Option<Icon>,
    kind: ButtonKind,
    enabled: bool,
    tooltip: &str,
) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let response = ui.interact(rect, id, sense);
    finish_button(ui, rect, response, label, icon, kind, enabled, tooltip)
}

/// Compact square-ish toggle used in the track list, help card and elsewhere.
#[allow(clippy::too_many_arguments)]
pub fn chip(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    label: Option<&str>,
    icon: Option<Icon>,
    active: bool,
    tooltip: &str,
) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let (fill, border, fg) = if active {
        if pressed {
            (mix(ACCENT_TINT, ACCENT, 0.28), ACCENT, ACCENT_BRIGHT)
        } else if hovered {
            (mix(ACCENT_TINT, ACCENT, 0.16), ACCENT, ACCENT_BRIGHT)
        } else {
            (ACCENT_TINT, mix(ACCENT, BORDER, 0.45), ACCENT_BRIGHT)
        }
    } else if pressed {
        (OVERLAY, BORDER, TEXT)
    } else if hovered {
        (ELEVATED, BORDER, TEXT)
    } else {
        (PANEL_ALT, BORDER_SOFT, TEXT_MUTED)
    };

    let radius = CornerRadius::same(5);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
    if let Some(icon) = icon {
        let size = rect.width().min(rect.height()) * 0.70;
        paint_icon(painter, icon, rect.center(), size, fg);
    }
    if let Some(label) = label {
        let g = painter.layout_no_wrap(label.to_string(), semi(12.0), fg);
        let w = g.size().x;
        let h = g.size().y;
        painter.galley(
            pos2(rect.center().x - w * 0.5, rect.center().y - h * 0.5),
            g,
            fg,
        );
    }

    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(
            RichText::new(tooltip)
                .font(regular(12.0))
                .color(TEXT),
        )
    }
}

/// The small app mark used in the toolbar and empty state.
pub fn paint_logo(painter: &Painter, rect: Rect) {
    let radius = CornerRadius::same((rect.width() * 0.26) as u8);
    painter.rect_filled(rect, radius, ACCENT);
    let c = rect.center();
    let s = rect.width();
    let p = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    painter.add(Shape::convex_polygon(
        vec![p(-0.18, -0.27), p(0.30, 0.0), p(-0.18, 0.27)],
        ACCENT_TEXT,
        Stroke::NONE,
    ));
}

/// Single-line text trimmed with an ellipsis to fit `max_width`.
pub fn truncate_text(painter: &Painter, text: &str, font: FontId, max_width: f32) -> String {
    if max_width <= 2.0 {
        return String::new();
    }
    let probe = |s: &str| {
        painter
            .layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    if probe(text) <= max_width {
        return text.to_string();
    }
    let ell = "…";
    let ell_w = probe(ell);
    if ell_w > max_width {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let mut s: String = chars[..mid].iter().collect();
        s.push_str(ell);
        if probe(&s) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo].iter().collect();
    while out.ends_with(' ') {
        out.pop();
    }
    out.push_str(ell);
    out
}

/// Trim a string to at most `max_chars` characters with an ellipsis; used for
/// compact status text where layout width is unknown.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Format seconds as `m:ss.t`.
pub fn format_time(secs: f64) -> String {
    let total_tenths = (secs.max(0.0) * 10.0).round() as u64;
    let minutes = total_tenths / 600;
    let rem = total_tenths % 600;
    format!("{minutes}:{:02}.{}", rem / 10, rem % 10)
}

/// Format a note count with thousands separators.
pub fn format_count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Shared empty-state illustration: a miniature piano roll card. Also usable
/// from the track panel placeholder.
pub fn paint_empty_illustration(painter: &Painter, area: Rect) {
    let card_w = area.width().min(440.0);
    let card_h = area.height().min(190.0);
    let card = Rect::from_center_size(area.center(), vec2(card_w, card_h));

    painter.rect_filled(
        card.translate(vec2(0.0, 7.0)),
        CornerRadius::same(14),
        Color32::from_black_alpha(70),
    );
    painter.rect_filled(card, CornerRadius::same(12), PANEL);
    painter.rect_stroke(
        card,
        CornerRadius::same(12),
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );

    let inner = card.shrink(13.0);
    let ruler_h = 18.0f32;
    let kb_w = 27.0f32;
    let ruler = Rect::from_min_size(inner.min, vec2(inner.width(), ruler_h));
    let kb = Rect::from_min_max(pos2(inner.left(), ruler.top() + ruler_h), pos2(inner.left() + kb_w, inner.bottom()));
    let roll = Rect::from_min_max(pos2(kb.right(), ruler.top() + ruler_h), inner.max);

    painter.rect_filled(ruler, CornerRadius::same(3), Color32::from_rgb(24, 30, 39));
    painter.rect_filled(kb, CornerRadius::same(3), Color32::from_rgb(198, 206, 217));
    painter.rect_filled(roll, CornerRadius::same(3), ROLL_BG);

    let roll_painter = painter.with_clip_rect(roll);
    let rows = 8usize;
    let row_h = roll.height() / rows as f32;
    let black_rows = [false, true, false, true, false, false, true, false];
    for row in 0..rows {
        let top = roll.top() + row as f32 * row_h;
        let rect = Rect::from_min_max(pos2(roll.left(), top), pos2(roll.right(), top + row_h));
        roll_painter.rect_filled(rect, 0.0, if black_rows[row] { ROW_BLACK } else { ROW_WHITE });
    }
    for i in 0..=7 {
        let x = roll.left() + roll.width() * i as f32 / 7.0;
        roll_painter.line_segment(
            [pos2(x, roll.top()), pos2(x, roll.bottom())],
            Stroke::new(1.0, GRID_BEAT),
        );
    }
    for i in 0..=8 {
        let y = roll.top() + i as f32 * row_h;
        roll_painter.line_segment(
            [pos2(roll.left(), y), pos2(roll.right(), y)],
            Stroke::new(1.0, alpha(BORDER_SOFT, 150)),
        );
    }

    // (start fraction, length fraction, row, track colour)
    let notes: [(f32, f32, usize, usize); 9] = [
        (0.02, 0.12, 6, 0),
        (0.08, 0.10, 5, 1),
        (0.16, 0.16, 4, 2),
        (0.24, 0.07, 5, 1),
        (0.33, 0.14, 6, 0),
        (0.40, 0.11, 3, 4),
        (0.50, 0.10, 4, 2),
        (0.59, 0.16, 2, 5),
        (0.68, 0.13, 5, 1),
    ];
    for (start, len, row, color_idx) in notes {
        let x0 = roll.left() + start * roll.width();
        let x1 = roll.left() + (start + len) * roll.width();
        let top = roll.top() + row as f32 * row_h + 2.0;
        let rect = Rect::from_min_max(pos2(x0, top), pos2(x1, top + row_h - 4.0));
        roll_painter.rect_filled(rect, CornerRadius::same(2), track_color(color_idx));
    }

    // Keyboard keys.
    for row in 0..rows {
        let top = kb.top() + row as f32 * row_h;
        if black_rows[row] {
            let key = Rect::from_min_max(
                pos2(kb.right() - 11.0, top + 0.8),
                pos2(kb.right() - 2.0, top + row_h - 0.8),
            );
            painter.rect_filled(key, CornerRadius::same(1), KEY_BLACK);
        }
        painter.line_segment(
            [pos2(kb.left(), top + row_h), pos2(kb.right(), top + row_h)],
            Stroke::new(1.0, alpha(KEY_WHITE_EDGE, 120)),
        );
    }

    // Ruler ticks.
    for i in 0..=7 {
        let x = ruler.left() + ruler.width() * i as f32 / 7.0;
        painter.line_segment(
            [pos2(x, ruler.bottom() - 6.0), pos2(x, ruler.bottom())],
            Stroke::new(1.0, BORDER),
        );
    }

    // Playhead.
    let px = roll.left() + roll.width() * 0.455;
    roll_painter.line_segment(
        [pos2(px, roll.top()), pos2(px, roll.bottom())],
        Stroke::new(1.6, ACCENT),
    );
    painter.add(Shape::convex_polygon(
        vec![
            pos2(px - 4.5, ruler.bottom() - 10.0),
            pos2(px + 4.5, ruler.bottom() - 10.0),
            pos2(px, ruler.bottom()),
        ],
        ACCENT,
        Stroke::NONE,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_formatting_rounds_tenths_and_rolls_over_minutes() {
        assert_eq!(format_time(0.0), "0:00.0");
        assert_eq!(format_time(59.96), "1:00.0");
        assert_eq!(format_time(225.24), "3:45.2");
        assert_eq!(format_time(-3.0), "0:00.0");
    }

    #[test]
    fn count_formatting_groups_thousands() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(17_237), "17,237");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }

    #[test]
    fn char_truncation_adds_ellipsis() {
        assert_eq!(truncate_chars("hello", 10), "hello");
        assert_eq!(truncate_chars("hello world", 8), "hello w…");
        assert_eq!(truncate_chars("abc", 1), "…");
    }
}
