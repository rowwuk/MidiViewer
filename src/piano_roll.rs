//! Custom-drawn piano roll: viewport maths, rendering and mouse/keyboard-free
//! pointer interaction. All coordinates handed to egui are logical points; WPF
//! style DPI scaling is handled by egui/winit.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Event, MouseWheelUnit, Painter, PointerButton,
    Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::midi::{Song, note_name};
use crate::theme::{self, *};

pub const RULER_H: f32 = 30.0;
pub const KEYBOARD_W: f32 = 76.0;

const MIN_PX_PER_BEAT: f32 = 0.25;
const MAX_PX_PER_BEAT: f32 = 900.0;
const MIN_ROW_H: f32 = 4.0;
const MAX_ROW_H: f32 = 30.0;
const FIT_MAX_ROW_H: f32 = 24.0;

#[derive(Debug, Clone)]
pub struct ViewState {
    /// MIDI tick at the left edge of the roll.
    pub start_tick: f64,
    pub px_per_tick: f32,
    /// Pitch coordinate at the top edge of the roll (row p spans p-0.5..p+0.5).
    pub top_pitch: f64,
    pub row_height: f32,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            start_tick: 0.0,
            px_per_tick: 0.02,
            top_pitch: 84.0,
            row_height: 12.0,
        }
    }
}

impl ViewState {
    fn x_of_tick(&self, tick: f64, roll: Rect) -> f32 {
        roll.left() + ((tick - self.start_tick) * self.px_per_tick as f64) as f32
    }

    fn tick_at_x(&self, x: f32, roll: Rect) -> f64 {
        self.start_tick + (x - roll.left()) as f64 / self.px_per_tick as f64
    }

    fn y_of_pitch_coord(&self, pitch_coord: f64, roll: Rect) -> f32 {
        roll.top() + ((self.top_pitch - pitch_coord) * self.row_height as f64) as f32
    }

    fn row_top(&self, pitch: u8, roll: Rect) -> f32 {
        self.y_of_pitch_coord(pitch as f64 + 0.5, roll)
    }

    #[cfg(test)]
    fn row_center(&self, pitch: u8, roll: Rect) -> f32 {
        self.y_of_pitch_coord(pitch as f64, roll)
    }

    fn view_ticks(&self, width: f32) -> f64 {
        width as f64 / self.px_per_tick as f64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoverRef {
    pub track_index: usize,
    pub note_index: usize,
}

#[derive(Default)]
pub struct RollOutcome {
    /// Set while the user clicks or drags on the ruler.
    pub seek_secs: Option<f64>,
    /// True when the user changed the horizontal view (pan, zoom, fit). The
    /// app uses this to switch Follow off so it cannot fight manual navigation.
    pub navigated_horizontally: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    Pan(PointerButton),
    Scrub,
}

pub struct PianoRoll {
    pub view: ViewState,
    /// Size of the note area only (excluding ruler and keyboard).
    pub size: egui::Vec2,
    pub hover: Option<HoverRef>,
    drag: Option<DragMode>,
    pending_fit: bool,
}

impl Default for PianoRoll {
    fn default() -> Self {
        Self::new()
    }
}

impl PianoRoll {
    pub fn new() -> Self {
        Self {
            view: ViewState::default(),
            size: egui::Vec2::ZERO,
            hover: None,
            drag: None,
            pending_fit: true,
        }
    }

    /// Called when a new file is loaded (or when the user presses Fit / F).
    pub fn request_fit(&mut self) {
        self.pending_fit = true;
        self.hover = None;
        self.drag = None;
    }

    pub fn cancel_interaction(&mut self) {
        self.drag = None;
        self.hover = None;
    }

    fn zoom_bounds(ppq: u32) -> (f32, f32) {
        let ppq = ppq.max(1) as f32;
        (MIN_PX_PER_BEAT / ppq, MAX_PX_PER_BEAT / ppq)
    }

    fn clamp_view(&mut self, song: &Song) {
        let w = self.size.x as f64;
        let h = self.size.y;
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        let ppq = song.ppq.max(1);
        let (min_px, max_px) = Self::zoom_bounds(ppq);
        self.view.px_per_tick = self.view.px_per_tick.clamp(min_px, max_px);

        let view_ticks = w / self.view.px_per_tick as f64;
        let max_start = (song.duration_ticks as f64 - view_ticks).max(0.0);
        self.view.start_tick = self.view.start_tick.clamp(0.0, max_start);

        self.view.row_height = self.view.row_height.clamp(MIN_ROW_H, MAX_ROW_H);
        let rows = h as f64 / self.view.row_height as f64;
        if rows >= 128.0 {
            self.view.top_pitch = 127.5 + (rows - 128.0) / 2.0;
        } else {
            self.view.top_pitch = self.view.top_pitch.clamp(rows - 0.5, 127.5);
        }
    }

    fn fit_visible(&mut self, song: &Song, visible: &[bool]) {
        if self.size.x <= 2.0 || self.size.y <= 2.0 {
            return;
        }
        let Some((min_tick, max_tick, min_pitch, max_pitch)) = song.visible_note_bounds(visible)
        else {
            return;
        };

        let w = self.size.x as f64;
        let duration = song.duration_ticks.max(1) as f64;
        let start_tick = min_tick as f64;
        let end_tick = max_tick.max(min_tick + 1) as f64;
        let span = (end_tick - start_tick).max(1.0);
        let pad = span * 0.025;
        let mut a = (start_tick - pad).max(0.0);
        let mut b = (end_tick + pad).min(duration);
        if b - a < 1.0 {
            a = 0.0;
            b = duration;
        }
        let (min_px, max_px) = Self::zoom_bounds(song.ppq);
        self.view.px_per_tick = ((w / (b - a)) as f32).clamp(min_px, max_px);
        self.view.start_tick = a;

        let pitch_count = (max_pitch - min_pitch + 1) as f32;
        let row_height = (self.size.y / (pitch_count + 1.0)).clamp(MIN_ROW_H, FIT_MAX_ROW_H);
        self.view.row_height = row_height;
        let note_height = pitch_count * row_height;
        let extra = (self.size.y - note_height).max(0.0);
        self.view.top_pitch =
            max_pitch as f64 + 1.0 + (extra / 2.0 / row_height) as f64;

        self.clamp_view(song);
    }

    /// Called each frame while Follow is on and playback is running. The view
    /// pages forward when the playhead reaches its right-hand margin.
    pub fn follow_playhead(&mut self, playhead_tick: f64, song: &Song) {
        if self.size.x <= 2.0 {
            return;
        }
        let view_ticks = self.view.view_ticks(self.size.x).max(1.0);
        let max_start = (song.duration_ticks as f64 - view_ticks).max(0.0);
        if max_start <= 0.0 {
            self.view.start_tick = 0.0;
            return;
        }
        let lead_ticks = 44.0 / self.view.px_per_tick as f64;
        let view_end = self.view.start_tick + view_ticks;
        if playhead_tick > view_end - lead_ticks || playhead_tick < self.view.start_tick {
            self.view.start_tick = (playhead_tick - view_ticks * 0.07).clamp(0.0, max_start);
        }
    }

    fn pan_content(&mut self, delta: egui::Vec2) {
        // The musical content follows the pointer.
        self.view.start_tick -= delta.x as f64 / self.view.px_per_tick as f64;
        self.view.top_pitch += delta.y as f64 / self.view.row_height as f64;
    }

    fn zoom_horizontal_at(&mut self, anchor_x: f32, factor: f32, roll: Rect) {
        let tick_at_pointer = self.view.tick_at_x(anchor_x, roll);
        self.view.px_per_tick *= factor;
        // Temporarily allow any zoom so clamp_view can apply the real bounds.
        self.view.start_tick =
            tick_at_pointer - (anchor_x - roll.left()) as f64 / self.view.px_per_tick as f64;
    }

    fn zoom_vertical_anchored(&mut self, anchor_y: f32, factor: f32, roll: Rect) {
        let anchor_rows = (anchor_y - roll.top()) as f64 / self.view.row_height as f64;
        let pitch_at_pointer = self.view.top_pitch - anchor_rows;
        let new_height = (self.view.row_height * factor).clamp(MIN_ROW_H, MAX_ROW_H);
        self.view.row_height = new_height;
        // Keep the pitch under the pointer at the same pixel row.
        let anchor_px = (anchor_y - roll.top()) as f64;
        self.view.top_pitch = pitch_at_pointer + anchor_px / new_height as f64;
    }

    fn note_min_width(px_per_tick: f32, ppq: u32) -> f32 {
        let ppb = px_per_tick * ppq.max(1) as f32;
        if ppb >= 18.0 { 3.0 } else { 1.5 }
    }

    /// Hit-test a note in the roll for hover details. Later tracks win ties,
    /// matching the draw order.
    fn hit_test(
        &self,
        song: &Song,
        visible: &[bool],
        pos: Pos2,
        roll: Rect,
    ) -> Option<HoverRef> {
        if !roll.contains(pos) {
            return None;
        }
        let tick = self.view.tick_at_x(pos.x, roll);
        let min_w = Self::note_min_width(self.view.px_per_tick, song.ppq);
        let extra_ticks = min_w as f64 / self.view.px_per_tick as f64 + 1.0;

        for ti in (0..song.tracks.len()).rev() {
            if !visible.get(ti).copied().unwrap_or(false) {
                continue;
            }
            let track = &song.tracks[ti];
            let from_tick = (tick - track.max_note_len as f64 - extra_ticks).max(0.0);
            let to_tick = tick + extra_ticks;
            let first = track.notes.partition_point(|n| (n.start_tick as f64) < from_tick);
            for (ni, note) in track.notes.iter().enumerate().skip(first) {
                if note.start_tick as f64 > to_tick {
                    break;
                }
                if (note.end_tick as f64) < tick - extra_ticks {
                    continue;
                }
                let x0 = self.view.x_of_tick(note.start_tick as f64, roll);
                let x1 = self.view.x_of_tick(note.end_tick as f64, roll);
                let width = (x1 - x0).max(min_w);
                if pos.x < x0 || pos.x > x0 + width {
                    continue;
                }
                let top = self.view.row_top(note.pitch, roll);
                let inset = if self.view.row_height >= 10.0 {
                    1.5
                } else if self.view.row_height >= 7.0 {
                    1.0
                } else {
                    0.4
                };
                if pos.y >= top + inset && pos.y <= top + self.view.row_height - inset {
                    return Some(HoverRef {
                        track_index: ti,
                        note_index: ni,
                    });
                }
            }
        }
        None
    }

    /// Draws the whole roll area (ruler, keyboard, notes) and handles pointer
    /// navigation. `playhead_tick` is the current transport position.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        song: &Song,
        visible: &[bool],
        playhead_tick: f64,
        middle_c: u8,
        interactive: bool,
    ) -> RollOutcome {
        let mut outcome = RollOutcome::default();
        let rect = ui.available_rect_before_wrap();
        if rect.width() < 40.0 || rect.height() < RULER_H + 16.0 {
            return outcome;
        }
        ui.allocate_rect(rect, Sense::hover());

        let corner_rect = Rect::from_min_size(rect.min, vec2(KEYBOARD_W, RULER_H));
        let ruler_rect = Rect::from_min_max(
            pos2(rect.left() + KEYBOARD_W, rect.top()),
            pos2(rect.right(), rect.top() + RULER_H),
        );
        let keyboard_rect = Rect::from_min_max(
            pos2(rect.left(), rect.top() + RULER_H),
            pos2(rect.left() + KEYBOARD_W, rect.bottom()),
        );
        let roll_rect = Rect::from_min_max(
            pos2(rect.left() + KEYBOARD_W, rect.top() + RULER_H),
            rect.max,
        );
        let note_area = roll_rect.size();

        if (note_area - self.size).length_sq() > 0.01 {
            self.size = note_area;
            self.clamp_view(song);
        }
        if self.pending_fit {
            // Fitting after a file load (or from the Fit button, which handles
            // Follow itself) is not user panning, so it does not clear Follow.
            self.pending_fit = false;
            self.fit_visible(song, visible);
        }

        let mut requested_repaint = false;

        // ------------------------------------------------------------------
        // Pointer input
        // ------------------------------------------------------------------
        let (pointer_pos, hover_pos, delta, primary_pressed, primary_down, middle_pressed, middle_down) =
            ui.input(|i| {
                (
                    i.pointer.latest_pos(),
                    i.pointer.hover_pos(),
                    i.pointer.delta(),
                    i.pointer.button_pressed(PointerButton::Primary),
                    i.pointer.button_down(PointerButton::Primary),
                    i.pointer.button_pressed(PointerButton::Middle),
                    i.pointer.button_down(PointerButton::Middle),
                )
            });

        if !interactive {
            self.cancel_interaction();
        }

        if interactive {
            if self.drag.is_none() {
                if let Some(pos) = pointer_pos {
                    if rect.contains(pos) {
                        if middle_pressed {
                            self.drag = Some(DragMode::Pan(PointerButton::Middle));
                        } else if primary_pressed && ruler_rect.contains(pos) {
                            self.drag = Some(DragMode::Scrub);
                        } else if primary_pressed && roll_rect.contains(pos) {
                            self.drag = Some(DragMode::Pan(PointerButton::Primary));
                        }
                    }
                }
            }

            if let Some(mode) = self.drag {
                match mode {
                    DragMode::Pan(button) => {
                        let still_down = if button == PointerButton::Middle {
                            middle_down
                        } else {
                            primary_down
                        };
                        if !still_down {
                            self.drag = None;
                        } else if delta != egui::Vec2::ZERO {
                            self.pan_content(delta);
                            self.clamp_view(song);
                            // Any manual pan (either axis) counts as leaving
                            // Follow to its automatic scrolling.
                            outcome.navigated_horizontally = true;
                        }
                    }
                    DragMode::Scrub => {
                        if !primary_down {
                            self.drag = None;
                        } else if let Some(pos) = pointer_pos {
                            let x = pos.x.clamp(roll_rect.left(), roll_rect.right());
                            let tick = self
                                .view
                                .tick_at_x(x, roll_rect)
                                .clamp(0.0, song.duration_ticks as f64);
                            outcome.seek_secs = Some(
                                song.tempo_map
                                    .tick_to_seconds(tick)
                                    .clamp(0.0, song.duration_secs),
                            );
                        }
                    }
                }
            }

            // Wheel and pinch handling only when the pointer is over the roll
            // widget (notes, ruler or keyboard) and no drag is in progress.
            if self.drag.is_none() {
                if let Some(pos) = hover_pos.filter(|p| rect.contains(*p)) {
                    let events: Vec<Event> = ui.input(|i| i.events.clone());
                    for event in events {
                        match event {
                            Event::MouseWheel {
                                unit,
                                delta,
                                modifiers,
                                ..
                            } => {
                                let scale = match unit {
                                    MouseWheelUnit::Point => 1.0,
                                    MouseWheelUnit::Line => 40.0,
                                    MouseWheelUnit::Page => roll_rect.height().max(120.0),
                                };
                                let dx = delta.x * scale;
                                let dy = delta.y * scale;
                                let zoom_mod = modifiers.ctrl || modifiers.command;
                                if zoom_mod {
                                    if dy != 0.0 {
                                        let factor = (dy * 0.0024).exp();
                                        self.zoom_horizontal_at(pos.x, factor, roll_rect);
                                        self.clamp_view(song);
                                        outcome.navigated_horizontally = true;
                                        requested_repaint = true;
                                    }
                                } else if modifiers.alt {
                                    if dy != 0.0 {
                                        let factor = (dy * 0.0024).exp();
                                        self.zoom_vertical_anchored(pos.y, factor, roll_rect);
                                        self.clamp_view(song);
                                        outcome.navigated_horizontally = true;
                                        requested_repaint = true;
                                    }
                                } else if modifiers.shift {
                                    let amount = if dy != 0.0 { dy } else { dx };
                                    if amount != 0.0 {
                                        self.pan_content(vec2(amount, 0.0));
                                        self.clamp_view(song);
                                        outcome.navigated_horizontally = true;
                                        requested_repaint = true;
                                    }
                                } else {
                                    if dx != 0.0 || dy != 0.0 {
                                        self.pan_content(vec2(dx, dy));
                                        self.clamp_view(song);
                                        outcome.navigated_horizontally = true;
                                        requested_repaint = true;
                                    }
                                }
                            }
                            Event::Zoom(factor) => {
                                self.zoom_horizontal_at(pos.x, factor, roll_rect);
                                self.clamp_view(song);
                                outcome.navigated_horizontally = true;
                                requested_repaint = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        // Hover note is computed after view updates so highlight and info match
        // what is actually on screen this frame.
        self.hover = if interactive && self.drag.is_none() {
            hover_pos.and_then(|pos| self.hit_test(song, visible, pos, roll_rect))
        } else {
            None
        };

        // Cursor feedback.
        if interactive {
            if self.drag.is_some() {
                let icon = match self.drag {
                    Some(DragMode::Scrub) => CursorIcon::ResizeHorizontal,
                    _ => CursorIcon::Grabbing,
                };
                ui.ctx().set_cursor_icon(icon);
            } else if let Some(pos) = hover_pos {
                if rect.contains(pos) {
                    if ruler_rect.contains(pos) {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    } else if roll_rect.contains(pos) {
                        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // Painting
        // ------------------------------------------------------------------
        let painter = ui.painter().with_clip_rect(rect);

        // Corner above the keyboard.
        painter.rect_filled(corner_rect, 0.0, RULER_BG);
        painter.text(
            corner_rect.center(),
            Align2::CENTER_CENTER,
            format!("C{middle_c} = 60"),
            mono(9.5),
            TEXT_MUTED,
        );

        // Ruler background.
        let ruler_painter = painter.with_clip_rect(ruler_rect);
        ruler_painter.rect_filled(ruler_rect, 0.0, RULER_BG);

        // Roll background.
        let roll_painter = painter.with_clip_rect(roll_rect);
        roll_painter.rect_filled(roll_rect, 0.0, ROLL_BG);

        let rows = roll_rect.height() as f64 / self.view.row_height as f64;
        let (p_lo, p_hi) = if rows >= 128.0 {
            (0u8, 127u8)
        } else {
            let low = (self.view.top_pitch - rows - 0.5).ceil().clamp(0.0, 127.0) as u8;
            let high = (self.view.top_pitch + 0.5).floor().clamp(0.0, 127.0) as u8;
            (low.min(high), high)
        };

        // Alternating rows for the black-key semitones.
        for pitch in p_lo..=p_hi {
            let top = self.view.row_top(pitch, roll_rect).round();
            let bottom = (top + self.view.row_height).round().max(top + 1.0);
            let row = Rect::from_min_max(pos2(roll_rect.left(), top), pos2(roll_rect.right(), bottom));
            let fill = if is_black_key(pitch) { ROW_BLACK } else { ROW_WHITE };
            roll_painter.rect_filled(row, 0.0, fill);
            if pitch % 12 == 0 {
                // The line below each C marks an octave boundary.
                roll_painter.line_segment(
                    [pos2(roll_rect.left(), bottom), pos2(roll_rect.right(), bottom)],
                    Stroke::new(1.0, ROW_C_SEPARATOR),
                );
            }
        }

        // Grid and ruler ticks/labels.
        draw_time_grid(
            &roll_painter,
            &ruler_painter,
            song,
            &self.view,
            roll_rect,
            ruler_rect,
        );

        // Notes on visible tracks.
        let px_per_tick = self.view.px_per_tick;
        let vis_start = self.view.start_tick;
        let vis_end = vis_start + self.view.view_ticks(roll_rect.width());
        let min_w = Self::note_min_width(px_per_tick, song.ppq);
        let row_h = self.view.row_height;
        let inset = if row_h >= 10.0 {
            1.5
        } else if row_h >= 7.0 {
            1.0
        } else {
            0.4
        };
        let radius = ((row_h * 0.22).min(3.0).max(0.0)) as u8;
        let radius = radius.min(3).max(1);

        for (ti, track) in song.tracks.iter().enumerate() {
            if !visible.get(ti).copied().unwrap_or(false) {
                continue;
            }
            let color = track_color(track.color_index);
            let from_tick = (vis_start - track.max_note_len as f64).max(0.0);
            let first = track.notes.partition_point(|n| (n.start_tick as f64) < from_tick);
            for (ni, note) in track.notes.iter().enumerate().skip(first) {
                if note.start_tick as f64 > vis_end {
                    break;
                }
                if (note.end_tick as f64) < vis_start {
                    continue;
                }
                let top = self.view.row_top(note.pitch, roll_rect);
                if top + row_h < roll_rect.top() - 1.0 || top > roll_rect.bottom() + 1.0 {
                    continue;
                }
                let x0 = roll_rect.left() + ((note.start_tick as f64 - vis_start) * px_per_tick as f64) as f32;
                let x1 = roll_rect.left() + ((note.end_tick as f64 - vis_start) * px_per_tick as f64) as f32;
                let width = (x1 - x0).max(min_w);
                if x0 + width < roll_rect.left() - 1.0 || x0 > roll_rect.right() + 1.0 {
                    continue;
                }
                let note_rect = Rect::from_min_max(
                    pos2(x0, top + inset),
                    pos2(x0 + width, top + row_h - inset),
                );
                let hovered = self.hover
                    == Some(HoverRef {
                        track_index: ti,
                        note_index: ni,
                    });
                let fill = note_fill(color, note.velocity);
                roll_painter.rect_filled(note_rect, CornerRadius::same(radius), fill);
                if hovered {
                    roll_painter.rect_stroke(
                        note_rect,
                        CornerRadius::same(radius),
                        Stroke::new(1.25, Color32::from_rgba_unmultiplied(255, 255, 255, 235)),
                        StrokeKind::Inside,
                    );
                }
            }
        }

        // Dim the part of the timeline after the last note.
        let end_x = self.view.x_of_tick(song.duration_ticks as f64, roll_rect);
        if end_x < roll_rect.right() - 0.5 {
            let shade = Rect::from_min_max(
                pos2(end_x.max(roll_rect.left()), roll_rect.top()),
                roll_rect.max,
            );
            if shade.width() > 0.5 {
                roll_painter.rect_filled(
                    shade,
                    0.0,
                    Color32::from_rgba_unmultiplied(8, 10, 14, 138),
                );
            }
            if end_x >= roll_rect.left() {
                roll_painter.line_segment(
                    [
                        pos2(crisp(end_x), roll_rect.top()),
                        pos2(crisp(end_x), roll_rect.bottom()),
                    ],
                    Stroke::new(1.0, BORDER),
                );
            }
        }

        // Keyboard keys.
        let keyboard_painter = painter.with_clip_rect(keyboard_rect);
        keyboard_painter.rect_filled(keyboard_rect, 0.0, KEY_BLACK);
        let kb_width = KEYBOARD_W;
        for pitch in p_lo..=p_hi {
            let top = self.view.row_top(pitch, roll_rect).round();
            let bottom = (top + row_h).round().max(top + 1.0);
            let key_rect = Rect::from_min_max(
                pos2(keyboard_rect.left(), top),
                pos2(keyboard_rect.right(), bottom),
            );
            let center_y = (top + bottom) * 0.5;
            let black = is_black_key(pitch);
            let is_c = pitch % 12 == 0;

            keyboard_painter.rect_filled(key_rect, 0.0, KEY_WHITE);
            if black {
                // Short black keys sit against the roll edge; the lighter strip
                // on the left keeps note labels unobstructed.
                let key_w = (kb_width * 0.63).round();
                let black_rect = Rect::from_min_max(
                    pos2(keyboard_rect.right() - key_w, top + 0.6),
                    pos2(keyboard_rect.right() - 2.0, bottom - 0.6),
                );
                keyboard_painter.rect_filled(
                    black_rect,
                    CornerRadius::same(if row_h >= 9.0 { 2 } else { 1 }),
                    KEY_BLACK,
                );
            }
            // Key separators.
            keyboard_painter.line_segment(
                [
                    pos2(keyboard_rect.left(), bottom),
                    pos2(keyboard_rect.right(), bottom),
                ],
                Stroke::new(1.0, theme::alpha(KEY_WHITE_EDGE, if is_c { 230 } else { 150 })),
            );

            // Labels: C always (when legible); other white keys only when rows
            // are tall enough not to turn the keyboard into noise.
            let show_label = !black && (is_c || row_h >= 12.5);
            if show_label && row_h >= 4.5 {
                let size = if is_c {
                    (row_h * 0.82).clamp(7.5, 10.0)
                } else {
                    (row_h * 0.76).clamp(8.0, 10.0)
                };
                let label = note_name(pitch, middle_c);
                let font_size = if is_c { size } else { size.min(9.5) };
                keyboard_painter.text(
                    pos2(keyboard_rect.left() + 7.0, center_y),
                    Align2::LEFT_CENTER,
                    label,
                    mono(font_size),
                    if is_c { KEY_LABEL } else { KEY_LABEL_DIM },
                );
            }
        }

        // Ruler and keyboard borders.
        painter.line_segment(
            [
                pos2(rect.left(), ruler_rect.bottom()),
                pos2(rect.right(), ruler_rect.bottom()),
            ],
            Stroke::new(1.0, BORDER),
        );
        painter.line_segment(
            [
                pos2(roll_rect.left(), rect.top() + RULER_H),
                pos2(roll_rect.left(), rect.bottom()),
            ],
            Stroke::new(1.0, BORDER),
        );
        painter.line_segment(
            [
                pos2(roll_rect.left(), corner_rect.bottom()),
                pos2(corner_rect.right(), corner_rect.bottom()),
            ],
            Stroke::new(1.0, BORDER),
        );
        painter.line_segment(
            [
                pos2(corner_rect.right(), corner_rect.top()),
                pos2(corner_rect.right(), corner_rect.bottom()),
            ],
            Stroke::new(1.0, BORDER),
        );

        // Playhead on top of everything in the roll.
        let playhead_x = self.view.x_of_tick(playhead_tick, roll_rect);
        if playhead_x >= roll_rect.left() - 1.0 && playhead_x <= roll_rect.right() + 1.0 {
            let px = playhead_x.clamp(roll_rect.left() + 0.5, roll_rect.right() - 0.5);
            roll_painter.line_segment(
                [
                    pos2(px, roll_rect.top()),
                    pos2(px, roll_rect.bottom()),
                ],
                Stroke::new(1.6, ACCENT),
            );
            // Small flag on the left of the line makes the playhead easier to
            // pick out against bright notes without obscuring them.
            let flag = Rect::from_min_max(
                pos2(px - 4.0, roll_rect.top() + 2.0),
                pos2(px, roll_rect.top() + 16.0),
            );
            roll_painter.rect_filled(flag, CornerRadius::same(1), ACCENT);

            let tip_y = ruler_rect.bottom() - 0.5;
            let tri = vec![
                pos2(px - 5.0, ruler_rect.top() + 17.0),
                pos2(px + 5.0, ruler_rect.top() + 17.0),
                pos2(px, tip_y),
            ];
            ruler_painter.add(egui::Shape::convex_polygon(
                tri,
                ACCENT,
                Stroke::NONE,
            ));
        }

        if requested_repaint {
            ui.ctx().request_repaint();
        }
        if outcome.seek_secs.is_some() || outcome.navigated_horizontally {
            ui.ctx().request_repaint();
        }
        outcome
    }
}

fn crisp(v: f32) -> f32 {
    v.round() + 0.5
}

fn is_black_key(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

#[allow(clippy::too_many_arguments)]
fn draw_time_grid(
    roll: &Painter,
    ruler: &Painter,
    song: &Song,
    view: &ViewState,
    roll_rect: Rect,
    ruler_rect: Rect,
) {
    let px = view.px_per_tick as f64;
    let vis_start = view.start_tick;
    let vis_end = view.start_tick + roll_rect.width() as f64 / px;
    let duration = song.duration_ticks.max(1) as f64;
    let ppq = song.ppq.max(1);
    let sections = song.time_sigs.sections();
    // Ruler labels from adjacent time-signature sections can otherwise land on
    // top of each other (short sections, 6/4 bars followed by 4/4 bars, ...),
    // so every label is checked against the right edge of the last one drawn.
    let mut labels = LabelPlanner::default();
    let label_font = mono(10.0);

    for (si, section) in sections.iter().enumerate() {
        let next = sections.get(si + 1);
        let start = section.start_tick as f64;
        let section_limit = next.map(|n| n.start_tick as f64).unwrap_or(duration);
        let grid_end = section_limit.min(duration);
        if grid_end <= vis_start + 0.001 || start > vis_end + 0.5 {
            continue;
        }

        let beat_ticks = section.beat_ticks(ppq);
        let bar_ticks = section.bar_ticks(ppq).max(1.0);
        let bar_px = (bar_ticks * px) as f64;
        let beat_px = (beat_ticks * px) as f64;

        let bar_line_step = ((3.5 / bar_px).ceil() as u64).max(1);
        let raw_label_step = ((58.0 / bar_px).ceil() as u64).max(1);
        let label_step = raw_label_step.div_ceil(bar_line_step) * bar_line_step;

        let k_start = if vis_start <= start {
            0
        } else {
            ((vis_start - start) / bar_ticks).floor().max(0.0) as u64
        };
        let upper = vis_end.min(grid_end);
        let k_end = ((upper - start) / bar_ticks).floor().max(0.0) as u64;
        let max_k = next
            .map(|n| {
                n.start_bar_index
                    .saturating_sub(section.start_bar_index)
                    .saturating_sub(1)
            })
            .unwrap_or(u64::MAX);
        let k_end = k_end.min(max_k);

        for k in k_start..=k_end {
            let bar_tick = start + k as f64 * bar_ticks;
            if bar_tick >= grid_end - 0.25 || bar_tick > vis_end + 0.5 {
                break;
            }
            let x_raw = roll_rect.left() + ((bar_tick - vis_start) * px) as f32;
            let bar_number = section.start_bar_index + k + 1;

            // Sixteenth-note (quarter-beat) helper lines at high zoom.
            if beat_px >= 110.0 {
                let total_subs = section.numerator.max(1) * 4;
                let sub_ticks = beat_ticks / 4.0;
                for sub in 1..total_subs {
                    if sub % 4 == 0 {
                        continue;
                    }
                    let t = bar_tick + sub as f64 * sub_ticks;
                    if t >= grid_end - 0.25 || t > vis_end + 0.5 {
                        continue;
                    }
                    let sx = crisp(roll_rect.left() + ((t - vis_start) * px) as f32);
                    if sx > roll_rect.left() - 1.0 && sx < roll_rect.right() + 1.0 {
                        roll.line_segment(
                            [pos2(sx, roll_rect.top()), pos2(sx, roll_rect.bottom())],
                            Stroke::new(1.0, GRID_SUB),
                        );
                    }
                }
            }

            // Beat lines.
            if beat_px >= 8.0 {
                for beat in 1..section.numerator.max(1) {
                    let t = bar_tick + beat as f64 * beat_ticks;
                    if t >= grid_end - 0.25 || t > vis_end + 0.5 {
                        continue;
                    }
                    let bx = crisp(roll_rect.left() + ((t - vis_start) * px) as f32);
                    if bx > roll_rect.left() - 1.0 && bx < roll_rect.right() + 1.0 {
                        roll.line_segment(
                            [pos2(bx, roll_rect.top()), pos2(bx, roll_rect.bottom())],
                            Stroke::new(1.0, GRID_BEAT),
                        );
                        if bx > ruler_rect.left() + 0.5 && bx < ruler_rect.right() - 0.5 {
                            ruler.line_segment(
                                [
                                    pos2(bx, ruler_rect.bottom() - 5.0),
                                    pos2(bx, ruler_rect.bottom()),
                                ],
                                Stroke::new(1.0, BORDER_SOFT),
                            );
                        }
                    }
                }
            }

            let x = crisp(x_raw);
            if k % bar_line_step == 0 && x >= roll_rect.left() - 1.0 && x <= roll_rect.right() + 1.0 {
                roll.line_segment(
                    [pos2(x, roll_rect.top()), pos2(x, roll_rect.bottom())],
                    Stroke::new(1.0, GRID_BAR),
                );
                if x >= ruler_rect.left() - 0.5 && x <= ruler_rect.right() + 0.5 {
                    ruler.line_segment(
                        [
                            pos2(x, ruler_rect.bottom() - 9.0),
                            pos2(x, ruler_rect.bottom()),
                        ],
                        Stroke::new(1.0, BORDER),
                    );
                }
            }

            if k % label_step == 0 && x_raw >= roll_rect.left() - 2.0 {
                let text = bar_number.to_string();
                let width = ruler
                    .layout_no_wrap(text.clone(), label_font.clone(), TEXT_DIM)
                    .size()
                    .x;
                let left = x_raw + 4.0;
                if left + width <= ruler_rect.right() - 6.0 && labels.place(left, width) {
                    ruler.text(
                        pos2(left, ruler_rect.top() + 10.5),
                        Align2::LEFT_CENTER,
                        text,
                        label_font.clone(),
                        TEXT_DIM,
                    );
                }
            }
        }
    }
}

/// Keeps ruler bar numbers from colliding, including across section changes.
#[derive(Default)]
struct LabelPlanner {
    last_right: Option<f32>,
}

impl LabelPlanner {
    const MIN_GAP: f32 = 7.0;

    fn place(&mut self, left: f32, width: f32) -> bool {
        if let Some(last_right) = self.last_right {
            if left < last_right + Self::MIN_GAP {
                return false;
            }
        }
        self.last_right = Some(left + width);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::load_song;
    use std::path::Path;

    fn bounds_rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))
    }

    fn test_song() -> Song {
        if Path::new("omiwa_legend.mid").exists() {
            load_song(Path::new("omiwa_legend.mid")).unwrap()
        } else {
            load_song(Path::new("a.mid")).unwrap()
        }
    }

    #[test]
    fn fit_visible_shows_every_selected_pitch_and_the_song_span() {
        let song = test_song();
        let mut roll = PianoRoll::new();
        roll.size = vec2(900.0, 600.0);
        roll.pending_fit = false;
        let visible = vec![true; song.tracks.len()];
        roll.fit_visible(&song, &visible);
        roll.clamp_view(&song);

        let (min_tick, max_tick, min_pitch, max_pitch) =
            song.visible_note_bounds(&visible).unwrap();
        let rect = bounds_rect();
        let x0 = roll.view.x_of_tick(min_tick as f64, rect);
        let x1 = roll.view.x_of_tick(max_tick as f64, rect);
        assert!(x0 >= rect.left() - 0.5, "first note at {x0}");
        assert!(x1 <= rect.right() + 0.5, "last note at {x1}");
        let top = roll.view.row_top(max_pitch, rect);
        let bottom = roll.view.row_top(min_pitch, rect) + roll.view.row_height;
        assert!(top >= rect.top() - 0.5, "highest note top {top}");
        assert!(bottom <= rect.bottom() + 0.5, "lowest note bottom {bottom}");
    }

    #[test]
    fn horizontal_zoom_keeps_the_pointer_anchor_stable() {
        let song = test_song();
        let mut roll = PianoRoll::new();
        roll.size = vec2(900.0, 600.0);
        roll.pending_fit = false;
        let visible = vec![true; song.tracks.len()];
        roll.fit_visible(&song, &visible);
        roll.clamp_view(&song);
        let rect = bounds_rect();

        let anchor = rect.left() + 420.0;
        let tick_before = roll.view.tick_at_x(anchor, rect);
        roll.zoom_horizontal_at(anchor, 1.6, rect);
        roll.clamp_view(&song);
        let tick_after = roll.view.tick_at_x(anchor, rect);
        assert!((tick_after - tick_before).abs() < 2.0, "{tick_before} vs {tick_after}");
    }

    #[test]
    fn vertical_zoom_keeps_the_pointer_anchor_stable() {
        let song = test_song();
        let mut roll = PianoRoll::new();
        roll.size = vec2(900.0, 600.0);
        roll.pending_fit = false;
        let visible = vec![true; song.tracks.len()];
        roll.fit_visible(&song, &visible);
        roll.clamp_view(&song);
        let rect = bounds_rect();

        let anchor = rect.top() + 260.0;
        let rows_before = (anchor - rect.top()) as f64 / roll.view.row_height as f64;
        let pitch_before = roll.view.top_pitch - rows_before;
        roll.zoom_vertical_anchored(anchor, 1.4, rect);
        roll.clamp_view(&song);
        let rows_after = (anchor - rect.top()) as f64 / roll.view.row_height as f64;
        let pitch_after = roll.view.top_pitch - rows_after;
        assert!((pitch_after - pitch_before).abs() < 0.25, "{pitch_before} vs {pitch_after}");
    }

    #[test]
    fn panning_content_follows_pointer_and_stays_in_bounds() {
        let song = test_song();
        let mut roll = PianoRoll::new();
        roll.size = vec2(900.0, 600.0);
        roll.pending_fit = false;
        let visible = vec![true; song.tracks.len()];
        roll.fit_visible(&song, &visible);
        roll.clamp_view(&song);

        // Zoom in so there is room to scroll, then pan right/down.
        roll.view.px_per_tick *= 4.0;
        roll.view.start_tick = 2000.0;
        roll.clamp_view(&song);
        let start_before = roll.view.start_tick;
        let top_before = roll.view.top_pitch;
        roll.pan_content(vec2(80.0, 48.0));
        roll.clamp_view(&song);
        assert!(roll.view.start_tick < start_before);
        assert!(roll.view.top_pitch != top_before);

        // Extreme drags clamp to the song and the 0..127 pitch range.
        roll.pan_content(vec2(-1_000_000.0, 1_000_000.0));
        roll.clamp_view(&song);
        let view_ticks = roll.view.view_ticks(900.0);
        let max_start = (song.duration_ticks as f64 - view_ticks).max(0.0);
        assert!(roll.view.start_tick <= max_start + 1e-6);
        assert!(roll.view.start_tick >= 0.0);
        assert!(roll.view.top_pitch <= 127.5 + 1e-6);
    }

    #[test]
    fn ruler_labels_never_collide() {
        let mut planner = LabelPlanner::default();
        // Candidate labels every 10 px: only every second fits with a 7 px gap
        // when each label is 9 px wide.
        assert!(planner.place(0.0, 9.0));
        assert!(!planner.place(10.0, 9.0));
        assert!(planner.place(20.0, 9.0));
        // Wider labels (three digits) push the next label further out.
        let mut planner = LabelPlanner::default();
        assert!(planner.place(100.0, 18.0));
        assert!(!planner.place(120.0, 18.0));
        assert!(planner.place(125.0, 18.0));
        assert!(planner.place(160.0, 6.0));
    }

    #[test]
    fn middle_c_hover_geometry_matches_drawn_notes() {
        let song = test_song();
        let mut roll = PianoRoll::new();
        roll.size = vec2(900.0, 600.0);
        roll.pending_fit = false;
        let visible = vec![true; song.tracks.len()];
        roll.fit_visible(&song, &visible);
        roll.clamp_view(&song);
        let rect = bounds_rect();

        // Find a note in the visible region and click its center in view space.
        let track = &song.tracks[0];
        let note = &track.notes[0];
        let x0 = roll.view.x_of_tick(note.start_tick as f64, rect);
        let x1 = roll.view.x_of_tick(note.end_tick as f64, rect);
        let width = (x1 - x0).max(PianoRoll::note_min_width(roll.view.px_per_tick, song.ppq));
        let y = roll.view.row_center(note.pitch, rect);
        let hit = roll.hit_test(&song, &visible, pos2(x0 + width * 0.5, y), rect);
        assert_eq!(hit.map(|h| h.track_index), Some(0));
        if let Some(h) = hit {
            assert_eq!(h.note_index, 0);
        }
    }
}
