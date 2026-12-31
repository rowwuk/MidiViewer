//! Full-song overview strip: coloured note density per track with a draggable
//! viewport rectangle. Clicking or dragging anywhere pans the piano roll.

use eframe::egui::{
    Color32, CornerRadius, CursorIcon, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::midi::Song;
use crate::piano_roll::ViewState;
use crate::theme::*;

pub const OVERVIEW_HEIGHT: f32 = 58.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct OverviewOutcome {
    pub new_start_tick: Option<f64>,
    pub navigated_horizontally: bool,
}

/// Note coverage per track per time bin, where 1.0 means the bin is fully
/// covered by notes from that track; simultaneous notes add up (capped at 4.0)
/// so chords and busy passages read as denser. Uses a difference array so it is
/// O(notes + tracks × bins).
pub fn track_density(song: &Song, visible: &[bool], bins: usize) -> Vec<Vec<f32>> {
    let bins = bins.max(1);
    let duration = song.duration_ticks.max(1) as f64;
    let bin_ticks = duration / bins as f64;
    let mut out = Vec::with_capacity(song.tracks.len());

    for (ti, track) in song.tracks.iter().enumerate() {
        if !visible.get(ti).copied().unwrap_or(false) {
            out.push(Vec::new());
            continue;
        }
        // Partial coverage of the first/last bin of each note is accumulated
        // directly; fully covered interior bins go through a difference array
        // so arbitrarily long notes cost O(1) each.
        let mut partial = vec![0.0f64; bins];
        let mut full_diff = vec![0.0f64; bins + 1];
        for note in &track.notes {
            let start = note.start_tick as f64;
            if start >= duration || note.end_tick <= note.start_tick {
                continue;
            }
            let end = (note.end_tick as f64).min(duration);
            let b0 = ((start / bin_ticks).floor() as usize).min(bins - 1);
            let b1 = (((end / bin_ticks).ceil() as usize).saturating_sub(1)).min(bins - 1);
            if b0 > b1 {
                continue;
            }
            if b0 == b1 {
                partial[b0] += end - start;
                continue;
            }
            let first_bin_end = (b0 + 1) as f64 * bin_ticks;
            partial[b0] += (first_bin_end - start).max(0.0);
            let last_bin_start = b1 as f64 * bin_ticks;
            partial[b1] += (end - last_bin_start).max(0.0);
            if b1 > b0 + 1 {
                full_diff[b0 + 1] += bin_ticks;
                full_diff[b1] -= bin_ticks;
            }
        }
        let mut cov = Vec::with_capacity(bins);
        let mut acc = 0.0f64;
        for b in 0..bins {
            acc += full_diff[b];
            let ticks = (acc + partial[b]).max(0.0);
            cov.push((ticks / bin_ticks).clamp(0.0, 4.0) as f32);
        }
        out.push(cov);
    }
    out
}

/// Draw and interact with the overview strip. Must be given the full available
/// width of its parent UI; consumes `OVERVIEW_HEIGHT` vertically.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    song: &Song,
    visible: &[bool],
    view: &ViewState,
    roll_width: f32,
    playhead_tick: f64,
    interactive: bool,
) -> OverviewOutcome {
    let mut outcome = OverviewOutcome::default();
    let width = ui.available_width();
    let sense = if interactive {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, OVERVIEW_HEIGHT), sense);
    if rect.width() < 12.0 || rect.height() < 8.0 {
        return outcome;
    }

    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, CornerRadius::same(6), SURFACE);
    let plot = rect.shrink2(vec2(3.0, 3.0));
    painter.rect_filled(plot, CornerRadius::same(4), ROLL_BG);

    let duration = song.duration_ticks.max(1) as f64;
    let bins = ((plot.width() / 3.0).round() as usize).clamp(1, 1024);
    let density = track_density(song, visible, bins);

    let mut totals = vec![0.0f32; bins];
    for cov in &density {
        for (b, value) in cov.iter().enumerate() {
            totals[b] += *value;
        }
    }
    let max_total = totals.iter().cloned().fold(0.0f32, f32::max).max(1.0);
    let plot_top = plot.top() + 1.0;
    let plot_bottom = plot.bottom() - 1.0;
    let plot_h = (plot_bottom - plot_top).max(1.0);
    let bin_w = plot.width() / bins as f32;

    let bar_painter = painter.with_clip_rect(plot);
    for b in 0..bins {
        if totals[b] <= 0.0005 {
            continue;
        }
        let x0 = plot.left() + b as f32 * bin_w + 0.4;
        let x1 = plot.left() + (b + 1) as f32 * bin_w - 0.4;
        if x1 - x0 < 0.7 {
            continue;
        }
        let mut y = plot_bottom;
        for (ti, track) in song.tracks.iter().enumerate() {
            let cov = density
                .get(ti)
                .and_then(|c| c.get(b))
                .copied()
                .unwrap_or(0.0);
            if cov <= 0.001 {
                continue;
            }
            let h = (cov / max_total) * plot_h;
            if h >= 0.35 {
                let top = (y - h).max(plot_top);
                let bottom = y - 0.35; // hairline gap between stacked tracks
                if bottom - top > 0.3 {
                    let seg = Rect::from_min_max(pos2(x0, top), pos2(x1, bottom));
                    bar_painter.rect_filled(
                        seg,
                        CornerRadius::same(1),
                        alpha(track_color(track.color_index), 228),
                    );
                }
            }
            y -= h;
            if y <= plot_top {
                break;
            }
        }
    }

    // Shade everything outside the current viewport so the visible span reads
    // clearly at a glance.
    let view_ticks = if view.px_per_tick > 0.0 {
        roll_width.max(0.0) as f64 / view.px_per_tick as f64
    } else {
        duration
    };
    let x_of = |tick: f64| plot.left() + (tick / duration).clamp(0.0, 1.0) as f32 * plot.width();
    let vx0 = x_of(view.start_tick).clamp(plot.left(), plot.right());
    let vx1 = x_of(view.start_tick + view_ticks)
        .max(vx0 + 5.0)
        .min(plot.right());
    let left_shade = Rect::from_min_max(plot.min, pos2(vx0, plot.bottom()));
    let right_shade = Rect::from_min_max(pos2(vx1, plot.top()), plot.max);
    let shade = Color32::from_rgba_unmultiplied(8, 10, 14, 130);
    for r in [left_shade, right_shade] {
        if r.width() > 0.5 {
            painter.rect_filled(r, 0.0, shade);
        }
    }

    let vrect = Rect::from_min_max(pos2(vx0, plot.top()), pos2(vx1, plot.bottom()));
    painter.rect_filled(vrect, CornerRadius::same(3), alpha(ACCENT, 24));
    painter.rect_stroke(
        vrect,
        CornerRadius::same(3),
        Stroke::new(1.2, ACCENT),
        StrokeKind::Inside,
    );

    // Playhead marker.
    let px = x_of(playhead_tick);
    if px >= plot.left() && px <= plot.right() {
        painter.line_segment(
            [pos2(px, plot.top() + 1.0), pos2(px, plot.bottom() - 1.0)],
            Stroke::new(1.3, ACCENT_BRIGHT),
        );
    }
    // Card border on top of everything.
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, BORDER_SOFT),
        StrokeKind::Inside,
    );

    if interactive {
        let max_start = (duration - view_ticks).max(0.0);
        let pressing = response.is_pointer_button_down_on();
        let release_click = response.clicked();
        if pressing || release_click {
            if let Some(pos) = response
                .interact_pointer_pos()
                .or_else(|| ui.input(|i| i.pointer.interact_pos()))
            {
                if plot.width() > 1.0 && max_start > 0.0 {
                    let frac = ((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0) as f64;
                    let target_tick = frac * duration;
                    let new_start = (target_tick - view_ticks * 0.5).clamp(0.0, max_start);
                    outcome.new_start_tick = Some(new_start);
                    outcome.navigated_horizontally = true;
                }
            }
        }
        if pressing {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        let _ = response.on_hover_text(
            RichText::new("Overview — click or drag to pan the piano roll")
                .font(regular(12.0))
                .color(TEXT),
        );
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::parse_song;
    use std::path::Path;

    fn ev(delta: u32, bytes: &[u8], out: &mut Vec<u8>) {
        let mut value = delta;
        let mut buf = [0u8; 4];
        let mut i = 4;
        loop {
            i -= 1;
            buf[i] = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                break;
            }
        }
        let len = 4 - i;
        for (k, b) in buf[i..].iter().enumerate() {
            out.push(if k + 1 == len { *b } else { *b | 0x80 });
        }
        out.extend_from_slice(bytes);
    }

    fn build_song() -> Song {
        // Track 1: a 0..120 note followed by a 120..360 note (360 ticks total).
        let mut t1 = Vec::new();
        ev(0, &[0x90, 60, 100], &mut t1);
        ev(120, &[0x80, 60, 0], &mut t1);
        ev(0, &[0x90, 62, 100], &mut t1);
        ev(240, &[0x80, 62, 0], &mut t1);
        ev(0, &[0xff, 0x2f, 0x00], &mut t1);

        // Track 2: one long note covering the whole 1920 ticks.
        let mut t2 = Vec::new();
        ev(0, &[0x91, 40, 100], &mut t2);
        ev(1920, &[0x81, 40, 0], &mut t2);
        ev(0, &[0xff, 0x2f, 0x00], &mut t2);

        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"MThd");
        bytes.extend_from_slice(&6u32.to_be_bytes());
        bytes.extend_from_slice(&1u16.to_be_bytes());
        bytes.extend_from_slice(&2u16.to_be_bytes());
        bytes.extend_from_slice(&480u16.to_be_bytes());
        for t in [t1, t2] {
            bytes.extend_from_slice(b"MTrk");
            bytes.extend_from_slice(&(t.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&t);
        }
        parse_song(&bytes, Path::new("density.mid")).unwrap()
    }

    #[test]
    fn density_tracks_partial_and_full_bins() {
        let song = build_song();
        assert_eq!(song.duration_ticks, 1920);
        let density = track_density(&song, &[true, true], 8);
        // 8 bins over 1920 ticks = 240 ticks per bin. Track 1 has a 0..120
        // note plus a 120..360 note, so bin 0 is fully covered and bin 1 is
        // half covered.
        let expected = [1.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        for (b, want) in expected.into_iter().enumerate() {
            assert!(
                (density[0][b] - want).abs() < 1e-5,
                "bin {b}: got {}, want {want}",
                density[0][b]
            );
        }
        // Track 2 covers every bin fully.
        for b in 0..8 {
            assert!((density[1][b] - 1.0).abs() < 1e-5, "bin {b}");
        }
    }

    #[test]
    fn hidden_tracks_have_no_density() {
        let song = build_song();
        let density = track_density(&song, &[false, true], 8);
        assert!(density[0].is_empty());
        assert!(density[1].iter().all(|v| (*v - 1.0).abs() < 1e-5));
    }

    #[test]
    fn coverage_never_exceeds_full_bin_and_is_stable_for_odd_bin_counts() {
        let song = build_song();
        for bins in [1usize, 3, 7, 13, 100] {
            let density = track_density(&song, &[true, true], bins);
            for b in 0..bins {
                assert!(density[0][b] <= 1.0 + 1e-4, "bins={bins} b={b}: {}", density[0][b]);
                assert!(density[1][b] <= 1.0 + 1e-4, "bins={bins} b={b}: {}", density[1][b]);
            }
            // Total coverage of track 2 equals the number of bins.
            let total: f32 = density[1].iter().sum();
            assert!((total - bins as f32).abs() < 1e-3, "bins={bins} total={total}");
            // Total coverage of track 1 equals 360/1920 * bins (120 + 240 ticks).
            let total1: f32 = density[0].iter().sum();
            assert!(
                (total1 - 360.0 / 1920.0 * bins as f32).abs() < 1e-2,
                "bins={bins} total1={total1}"
            );
        }
    }
}
