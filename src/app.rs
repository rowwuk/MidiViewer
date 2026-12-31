//! Application state, layout and orchestration: toolbar, track list, overview,
//! piano roll, empty state, help card, toasts and playback transport.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Align, Align2, Area, Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Key, Label,
    Layout, Margin, Modifiers, Order, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    ViewportCommand, WindowLevel, pos2, text::{LayoutJob, TextFormat}, vec2,
};

use crate::config::{ConfigStore, WindowPrefs};
use crate::midi::{
    GS_DEVICE_NAME, Song, drum_name, load_song, note_name,
};
use crate::overview;
use crate::piano_roll::{HoverRef, PianoRoll};
use crate::playback::{self, Player};
use crate::theme::*;
use crate::widgets::{self, ButtonKind, Icon, format_time};

const TOOLBAR_HEIGHT: f32 = 54.0;
const STATUS_HEIGHT: f32 = 32.0;
const TRACKS_WIDTH: f32 = 286.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Info,
    Error,
}

struct Toast {
    message: String,
    kind: ToastKind,
    until: f64,
}

#[derive(Debug, Clone, Copy)]
enum TrackAction {
    ToggleEye(usize),
    ToggleSolo(usize),
    ShowAll,
    HideAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpAction {
    None,
    Close,
    SetMiddleC(u8),
}

pub struct MidiViewerApp {
    store: ConfigStore,
    song: Option<Song>,
    /// Per-track visibility flags, parallel to `song.tracks`.
    visible: Vec<bool>,
    /// When set, only this track is shown and played. Clicking its S chip again,
    /// or toggling any visibility chip, leaves solo mode.
    solo: Option<usize>,
    roll: PianoRoll,
    player: Player,
    playing: bool,
    playhead_secs: f64,
    gs_available: bool,
    help_open: bool,
    fullscreen: bool,
    toast: Option<Toast>,
    frame_time: f64,
    next_gs_probe: f64,
    pending_open_dialog: bool,
}

impl MidiViewerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        store: ConfigStore,
        initial_path: Option<PathBuf>,
    ) -> Self {
        install_fonts(&cc.egui_ctx);
        install_style(&cc.egui_ctx);
        let gs_available = playback::gs_output_available();
        let now = cc.egui_ctx.input(|i| i.time);
        let mut app = Self {
            store,
            song: None,
            visible: Vec::new(),
            solo: None,
            roll: PianoRoll::new(),
            player: Player::new(),
            playing: false,
            playhead_secs: 0.0,
            gs_available,
            help_open: false,
            fullscreen: false,
            toast: None,
            frame_time: now,
            next_gs_probe: now + 3.0,
            pending_open_dialog: false,
        };
        if let Some(path) = initial_path {
            app.open_path(&path);
        }
        app
    }

    // ------------------------------------------------------------------
    // Messages / small state helpers
    // ------------------------------------------------------------------

    fn show_toast(&mut self, message: impl Into<String>, kind: ToastKind) {
        let lifetime = match kind {
            ToastKind::Error => 8.0,
            ToastKind::Info => 4.5,
        };
        self.toast = Some(Toast {
            message: message.into(),
            kind,
            until: self.frame_time + lifetime,
        });
    }

    fn effective_visible(&self) -> Vec<bool> {
        match self.solo {
            Some(s) if s < self.visible.len() => (0..self.visible.len())
                .map(|i| i == s)
                .collect(),
            _ => self.visible.clone(),
        }
    }

    fn any_effective_visible(&self) -> bool {
        match self.solo {
            Some(s) => s < self.visible.len(),
            None => self.visible.iter().any(|&v| v),
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
        ctx.request_repaint();
    }

    // ------------------------------------------------------------------
    // Playback transport
    // ------------------------------------------------------------------

    fn pause_playback(&mut self) -> f64 {
        if self.playing || self.player.is_running() {
            let pos = self.player.stop();
            self.playing = false;
            let duration = self
                .song
                .as_ref()
                .map(|s| s.duration_secs)
                .unwrap_or(f64::INFINITY);
            self.playhead_secs = pos.clamp(0.0, duration);
        }
        self.playhead_secs
    }

    fn stop_playback(&mut self) {
        let _ = self.player.stop();
        self.playing = false;
        self.playhead_secs = 0.0;
    }

    fn toggle_play(&mut self) {
        if self.playing {
            self.pause_playback();
            return;
        }
        let Some(duration) = self.song.as_ref().map(|s| s.duration_secs) else {
            return;
        };
        if !self.any_effective_visible() {
            self.show_toast(
                "No visible tracks to play. Show a track in the Tracks panel first.",
                ToastKind::Info,
            );
            return;
        }
        if !self.gs_available {
            self.show_toast(
                format!(
                    "{GS_DEVICE_NAME} isn't available on this system, so playback is disabled. The piano roll still works."
                ),
                ToastKind::Error,
            );
            return;
        }
        if self.playhead_secs >= duration - 0.01 || self.playhead_secs < 0.0 {
            self.playhead_secs = 0.0;
        }
        let plan = {
            let Some(song) = self.song.as_ref() else {
                return;
            };
            playback::build_plan(song, &self.visible, self.playhead_secs)
        };
        self.playhead_secs = plan.start_us as f64 / 1_000_000.0;
        self.player.start(plan);
        self.playing = true;
    }

    /// Seek to `secs`; if playback was running, pause at the new position.
    fn seek_to(&mut self, secs: f64, duration: f64) {
        let was_playing = self.playing;
        if self.playing || self.player.is_running() {
            let _ = self.player.stop();
            self.playing = false;
        }
        self.playhead_secs = secs.clamp(0.0, duration.max(0.0));
        if was_playing {
            self.show_toast("Playback paused while seeking.", ToastKind::Info);
        }
    }

    fn advance_playback(&mut self, ctx: &egui::Context) {
        if self.playing {
            let duration = self.song.as_ref().map(|s| s.duration_secs).unwrap_or(0.0);
            let pos = self.player.position_secs();
            self.playhead_secs = pos.clamp(0.0, duration);
            if let Some(err) = self.player.take_error() {
                let _ = self.player.stop();
                self.playing = false;
                self.playhead_secs = self.playhead_secs.clamp(0.0, duration);
                self.show_toast(err, ToastKind::Error);
            } else if !self.player.is_running() {
                let pos = self.player.stop();
                if let Some(err) = self.player.take_error() {
                    self.playing = false;
                    self.playhead_secs = pos.clamp(0.0, duration);
                    self.show_toast(err, ToastKind::Error);
                } else {
                    self.playing = false;
                    self.playhead_secs = duration;
                }
            }
        }
        if self.playing {
            if let Some(song) = &self.song {
                let tick = song
                    .tempo_map
                    .seconds_to_tick(self.playhead_secs)
                    .clamp(0.0, song.duration_ticks as f64);
                if self.store.config.follow {
                    self.roll.follow_playhead(tick, song);
                }
            }
            ctx.request_repaint();
        }
    }

    // ------------------------------------------------------------------
    // File handling
    // ------------------------------------------------------------------

    fn pick_file(&self) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("MIDI files", &["mid", "midi"])
            .set_title("Open MIDI file");
        if let Some(dir) = self
            .song
            .as_ref()
            .and_then(|s| s.path.parent())
            .filter(|p| p.exists())
        {
            dialog = dialog.set_directory(dir);
        }
        dialog.pick_file()
    }

    fn open_path(&mut self, path: &Path) {
        // Leaving the current file always silences the synth and resets the
        // transport, even if the new file then fails to load.
        self.stop_playback();
        self.roll.cancel_interaction();
        self.solo = None;
        self.help_open = false;

        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        match load_song(&absolute) {
            Ok(song) => {
                self.visible = vec![true; song.tracks.len()];
                self.playhead_secs = 0.0;
                self.song = Some(song);
                self.roll.request_fit();
                self.store.config.add_recent(&absolute);
                self.store.config.sanitize();
                self.store.save();
            }
            Err(err) => {
                self.store.config.remove_recent(&absolute);
                self.show_toast(err.to_string(), ToastKind::Error);
            }
        }
    }

    fn on_track_filter_changed(&mut self) {
        if self.playing {
            self.pause_playback();
            self.show_toast(
                "Playback paused because the visible tracks changed.",
                ToastKind::Info,
            );
        }
    }

    fn apply_track_action(&mut self, action: TrackAction) {
        let len = self.visible.len();
        if len == 0 {
            return;
        }
        let before = self.effective_visible();
        match action {
            TrackAction::ToggleEye(i) if i < len => {
                // Toggling visibility always leaves solo mode first, so the
                // chips behave predictably.
                self.solo = None;
                self.visible[i] = !self.visible[i];
            }
            TrackAction::ToggleSolo(i) if i < len => {
                if self.solo == Some(i) {
                    self.solo = None;
                } else {
                    self.visible[i] = true;
                    self.solo = Some(i);
                }
            }
            TrackAction::ShowAll => {
                self.visible = vec![true; len];
                self.solo = None;
            }
            TrackAction::HideAll => {
                self.visible = vec![false; len];
                self.solo = None;
            }
            _ => return,
        }
        let after = self.effective_visible();
        if before != after {
            self.on_track_filter_changed();
        }
    }

    fn capture_window_state(&mut self, ctx: &egui::Context) {
        let (outer_rect, inner_rect, maximized, fullscreen_actual, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (v.outer_rect, v.inner_rect, v.maximized, v.fullscreen, v.minimized)
        });
        let fullscreen_actual = fullscreen_actual.unwrap_or(false);
        if let Some(max) = maximized {
            if !fullscreen_actual {
                self.store.config.maximized = max;
            }
        }
        if let Some(outer) = outer_rect {
            let minimized = minimized.unwrap_or(false);
            if !minimized
                && !fullscreen_actual
                && !self.fullscreen
                && !self.store.config.maximized
            {
                // `with_position` places the outer frame while `with_inner_size`
                // sets the content area, so persist exactly those two measures;
                // mixing outer size with inner size would grow the window on
                // every launch by the title bar and borders.
                let inner_size = inner_rect.map(|r| r.size()).unwrap_or_else(|| outer.size());
                let prefs = WindowPrefs {
                    x: outer.min.x,
                    y: outer.min.y,
                    width: inner_size.x,
                    height: inner_size.y,
                };
                if prefs.is_sane() {
                    self.store.config.window = Some(prefs);
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Toolbar
    // ------------------------------------------------------------------

    fn toolbar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let total_w = ui.available_width();
        let song_loaded = self.song.is_some();
        let any_visible = self.any_effective_visible();
        let at_end = self
            .song
            .as_ref()
            .is_some_and(|s| self.playhead_secs >= s.duration_secs - 0.01);

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;

            let (logo_rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
            widgets::paint_logo(ui.painter(), logo_rect);
            if total_w >= 1060.0 {
                ui.add(Label::new(text("MidiViewer", semi(14.0), TEXT)));
            }
            let (sep_rect, _) = ui.allocate_exact_size(vec2(1.0, 22.0), Sense::hover());
            ui.painter().rect_filled(sep_rect, CornerRadius::ZERO, BORDER);

            if widgets::button(
                ui,
                72.0,
                30.0,
                "Open",
                Some(Icon::Open),
                ButtonKind::Secondary,
                true,
                "Open a MIDI file  (Ctrl+O)",
            )
            .clicked()
            {
                self.help_open = false;
                self.pending_open_dialog = true;
            }

            let play_label = if self.playing { "Pause" } else { "Play" };
            let play_icon = if self.playing {
                Icon::Pause
            } else {
                Icon::Play
            };
            let play_enabled = if self.playing {
                true
            } else {
                song_loaded && any_visible && self.gs_available
            };
            let play_tip = if self.playing {
                "Pause playback  (Space)".to_string()
            } else if !song_loaded {
                "Open a MIDI file first".to_string()
            } else if !self.gs_available {
                format!("{GS_DEVICE_NAME} isn't available — playback is disabled")
            } else if !any_visible {
                "No visible tracks — show a track in the Tracks panel".to_string()
            } else if at_end {
                "Play from the start  (Space)".to_string()
            } else {
                format!("Play visible tracks through {GS_DEVICE_NAME}  (Space)")
            };
            if widgets::button(
                ui,
                86.0,
                30.0,
                play_label,
                Some(play_icon),
                ButtonKind::Primary,
                play_enabled,
                &play_tip,
            )
            .clicked()
            {
                self.toggle_play();
                ctx.request_repaint();
            }

            let stop_enabled =
                song_loaded && (self.playing || self.playhead_secs > 0.0005);
            if widgets::button(
                ui,
                70.0,
                30.0,
                "Stop",
                Some(Icon::Stop),
                ButtonKind::Secondary,
                stop_enabled,
                "Stop and return to the start",
            )
            .clicked()
            {
                self.stop_playback();
                ctx.request_repaint();
            }

            // Transport time readout, kept at a fixed width so the toolbar
            // doesn't jitter while the tenths digit changes.
            let (time_rect, _) = ui.allocate_exact_size(vec2(126.0, 30.0), Sense::hover());
            let time_text = match &self.song {
                Some(s) => format!(
                    "{} / {}",
                    format_time(self.playhead_secs),
                    format_time(s.duration_secs)
                ),
                None => "0:00.0 / 0:00.0".to_string(),
            };
            ui.painter().with_clip_rect(time_rect).text(
                pos2(time_rect.left() + 4.0, time_rect.center().y),
                Align2::LEFT_CENTER,
                time_text,
                mono(12.0),
                if song_loaded { TEXT } else { TEXT_MUTED },
            );

            if total_w >= 960.0 {
                let (bar_rect, _) = ui.allocate_exact_size(vec2(94.0, 30.0), Sense::hover());
                if let Some(s) = &self.song {
                    let tick = s
                        .tempo_map
                        .seconds_to_tick(self.playhead_secs)
                        .clamp(0.0, s.duration_ticks as f64);
                    let bb = s.time_sigs.bar_beat(tick);
                    let bar_text = format!("Bar {} · {:.1}", bb.bar, bb.beat);
                    ui.painter().with_clip_rect(bar_rect).text(
                        pos2(bar_rect.left(), bar_rect.center().y),
                        Align2::LEFT_CENTER,
                        bar_text,
                        mono(11.0),
                        TEXT_DIM,
                    );
                }
            }

            if widgets::button(
                ui,
                84.0,
                30.0,
                "Follow",
                Some(Icon::Follow),
                ButtonKind::Toggle(self.store.config.follow),
                true,
                "Keep the playhead in view while playing. Panning or zooming turns Follow off.",
            )
            .clicked()
            {
                self.store.config.follow = !self.store.config.follow;
                ctx.request_repaint();
            }

            if widgets::button(
                ui,
                58.0,
                30.0,
                "Fit",
                Some(Icon::Fit),
                ButtonKind::Secondary,
                song_loaded,
                "Fit all visible notes in the view  (F)",
            )
            .clicked()
            {
                self.roll.request_fit();
                self.roll.cancel_interaction();
                ctx.request_repaint();
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(
                    ui,
                    32.0,
                    30.0,
                    "",
                    Some(Icon::Help),
                    ButtonKind::Toggle(self.help_open),
                    true,
                    "Controls and shortcuts",
                )
                .clicked()
                {
                    self.help_open = !self.help_open;
                    ui.memory_mut(|m| m.stop_text_input());
                    ctx.request_repaint();
                }

                if widgets::button(
                    ui,
                    32.0,
                    30.0,
                    "",
                    Some(Icon::Fullscreen),
                    ButtonKind::Toggle(self.fullscreen),
                    true,
                    "Toggle fullscreen  (F11)",
                )
                .clicked()
                {
                    self.toggle_fullscreen(&ctx);
                }

                let pin_on = self.store.config.always_on_top;
                if widgets::button(
                    ui,
                    32.0,
                    30.0,
                    "",
                    Some(Icon::Pin),
                    ButtonKind::Toggle(pin_on),
                    true,
                    "Keep this window on top of other windows",
                )
                .clicked()
                {
                    self.store.config.always_on_top = !pin_on;
                    ctx.send_viewport_cmd(ViewportCommand::WindowLevel(
                        if self.store.config.always_on_top {
                            WindowLevel::AlwaysOnTop
                        } else {
                            WindowLevel::Normal
                        },
                    ));
                    ctx.request_repaint();
                }

                if widgets::button(
                    ui,
                    86.0,
                    30.0,
                    "Tracks",
                    Some(Icon::Tracks),
                    ButtonKind::Toggle(self.store.config.tracks_visible),
                    true,
                    "Show or hide the track panel",
                )
                .clicked()
                {
                    self.store.config.tracks_visible = !self.store.config.tracks_visible;
                    ctx.request_repaint();
                }
            });
        });
    }

    // ------------------------------------------------------------------
    // Track panel
    // ------------------------------------------------------------------

    fn tracks_panel(&mut self, ui: &mut Ui) {
        let mut action: Option<TrackAction> = None;
        if self.song.is_none() {
            ui.add_space(6.0);
            ui.label(text("Tracks", semi(14.5), TEXT));
            ui.add_space(10.0);
            ui.add(
                Label::new(text(
                    "Open a MIDI file to see its tracks and instruments here.",
                    regular(12.0),
                    TEXT_MUTED,
                ))
                .wrap(),
            );
            return;
        }

        if let Some(song) = self.song.as_ref() {
            let visible = &self.visible;
            let solo = self.solo;
            let shown: Vec<bool> = (0..song.tracks.len())
                .map(|i| match solo {
                    Some(s) => i == s,
                    None => visible.get(i).copied().unwrap_or(false),
                })
                .collect();

            ui.horizontal(|ui| {
                ui.label(text("Tracks", semi(14.5), TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if widgets::button(
                        ui,
                        42.0,
                        24.0,
                        "None",
                        None,
                        ButtonKind::Ghost,
                        true,
                        "Hide all tracks",
                    )
                    .clicked()
                    {
                        action = Some(TrackAction::HideAll);
                    }
                    if widgets::button(
                        ui,
                        36.0,
                        24.0,
                        "All",
                        None,
                        ButtonKind::Ghost,
                        true,
                        "Show all tracks",
                    )
                    .clicked()
                    {
                        action = Some(TrackAction::ShowAll);
                    }
                });
            });
            let shown_tracks = shown.iter().filter(|&&v| v).count();
            let shown_notes: usize = song
                .tracks
                .iter()
                .enumerate()
                .filter(|(i, _)| shown[*i])
                .map(|(_, t)| t.notes.len())
                .sum();
            ui.label(text(
                format!(
                    "{} of {} shown · {} notes",
                    shown_tracks,
                    song.tracks.len(),
                    widgets::format_count(shown_notes)
                ),
                regular(11.0),
                TEXT_MUTED,
            ));
            ui.add_space(6.0);

            ScrollArea::vertical()
                .id_salt("mv-tracks-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for (i, track) in song.tracks.iter().enumerate() {
                        let is_shown = shown[i];
                        let color = track_color(track.color_index);
                        let row_w = ui.available_width();
                        let (rect, row_resp) =
                            ui.allocate_exact_size(vec2(row_w, 50.0), Sense::hover());
                        let hovered = row_resp.hovered();
                        let is_solo = solo == Some(i);

                        let fill = if hovered {
                            if is_shown {
                                ELEVATED
                            } else {
                                SURFACE
                            }
                        } else if is_shown {
                            SURFACE
                        } else {
                            PANEL_ALT
                        };
                        let border = if is_solo {
                            ACCENT
                        } else if hovered {
                            Color32::from_rgb(56, 68, 84)
                        } else {
                            BORDER_SOFT
                        };
                        let radius = CornerRadius::same(6);
                        let painter = ui.painter().with_clip_rect(rect.expand(2.0));
                        painter.rect_filled(rect, radius, fill);
                        painter.rect_stroke(
                            rect,
                            radius,
                            Stroke::new(if is_solo { 1.4 } else { 1.0 }, border),
                            StrokeKind::Inside,
                        );
                        let stripe = Rect::from_min_max(
                            pos2(rect.left() + 1.0, rect.top() + 8.0),
                            pos2(rect.left() + 4.0, rect.bottom() - 8.0),
                        );
                        painter.rect_filled(
                            stripe,
                            CornerRadius::same(2),
                            alpha(color, if is_shown { 235 } else { 70 }),
                        );

                        let eye_rect = Rect::from_min_size(
                            pos2(rect.right() - 8.0 - 24.0, rect.center().y - 12.0),
                            vec2(24.0, 24.0),
                        );
                        let solo_rect = eye_rect.translate(vec2(-(24.0 + 5.0), 0.0));
                        let text_left = rect.left() + 12.0;
                        let text_right = solo_rect.left() - 8.0;
                        let text_w = (text_right - text_left).max(10.0);
                        let clip = Rect::from_min_max(
                            pos2(text_left, rect.top()),
                            pos2(text_right, rect.bottom()),
                        );

                        let name_font = semi(12.5);
                        let name = widgets::truncate_text(
                            &painter,
                            &track.display_name(),
                            name_font.clone(),
                            text_w,
                        );
                        painter.with_clip_rect(clip).text(
                            pos2(text_left, rect.top() + 8.0),
                            Align2::LEFT_TOP,
                            name,
                            name_font,
                            if is_shown { TEXT } else { TEXT_DIM },
                        );

                        let inst = track.instrument_summary();
                        let sub_raw = if track.is_drums() {
                            format!("{inst} · Ch 10")
                        } else {
                            format!("{inst} · {}", track.channels_summary())
                        };
                        let sub_font = regular(11.0);
                        let sub = widgets::truncate_text(
                            &painter,
                            &sub_raw,
                            sub_font.clone(),
                            text_w,
                        );
                        painter.with_clip_rect(clip).text(
                            pos2(text_left, rect.top() + 27.0),
                            Align2::LEFT_TOP,
                            sub,
                            sub_font,
                            if is_shown { TEXT_DIM } else { TEXT_MUTED },
                        );

                        let eye_active = visible.get(i).copied().unwrap_or(false);
                        let eye_tip = if solo.is_some() {
                            if eye_active {
                                "Hide track (leaves solo)"
                            } else {
                                "Show track (leaves solo)"
                            }
                        } else if eye_active {
                            "Hide track"
                        } else {
                            "Show track"
                        };
                        let eye_resp = widgets::chip(
                            ui,
                            eye_rect,
                            Id::unique(("mv-eye", i)),
                            None,
                            Some(if eye_active {
                                Icon::Eye
                            } else {
                                Icon::EyeOff
                            }),
                            eye_active,
                            eye_tip,
                        );
                        let solo_resp = widgets::chip(
                            ui,
                            solo_rect,
                            Id::unique(("mv-solo", i)),
                            Some("S"),
                            None,
                            is_solo,
                            if is_solo {
                                "Leave solo"
                            } else {
                                "Solo this track (click again to restore)"
                            },
                        );
                        let chip_hovered = eye_resp.hovered() || solo_resp.hovered();
                        if eye_resp.clicked() {
                            action = Some(TrackAction::ToggleEye(i));
                        } else if solo_resp.clicked() {
                            action = Some(TrackAction::ToggleSolo(i));
                        }

                        if !chip_hovered {
                            let mut tip = format!("{}", track.display_name());
                            tip.push_str(&format!("\n{}", track.instrument_summary()));
                            if !track.channels.is_empty() {
                                tip.push_str(&format!(" · {}", track.channels_summary()));
                            }
                            tip.push_str(&format!(
                                "\n{} notes · pitch {}–{}",
                                widgets::format_count(track.notes.len()),
                                note_name(track.min_pitch, self.store.config.middle_c),
                                note_name(track.max_pitch, self.store.config.middle_c)
                            ));
                            tip.push_str(&format!("\nSMF track {}", track.index + 1));
                            if is_solo {
                                tip.push_str("\nSoloed");
                            } else if !is_shown {
                                tip.push_str(if solo.is_some() {
                                    "\nHidden by solo"
                                } else {
                                    "\nHidden"
                                });
                            }
                            let _ = row_resp.on_hover_text(
                                RichText::new(tip).font(regular(12.0)).color(TEXT),
                            );
                        }
                    }
                });
        }

        if let Some(a) = action {
            self.apply_track_action(a);
        }
    }

    // ------------------------------------------------------------------
    // Central area: overview + roll, or empty state
    // ------------------------------------------------------------------

    fn central(&mut self, ui: &mut Ui) {
        let Some(song) = self.song.take() else {
            self.empty_state(ui);
            return;
        };
        let shown = self.effective_visible();
        let interactive = !self.help_open;
        let playhead_tick = song
            .tempo_map
            .seconds_to_tick(self.playhead_secs)
            .clamp(0.0, song.duration_ticks as f64);
        let roll_width = self.roll.size.x;

        let ov = overview::show(
            ui,
            &song,
            &shown,
            &self.roll.view,
            roll_width,
            playhead_tick,
            interactive,
        );
        if interactive {
            if let Some(new_start) = ov.new_start_tick {
                let duration = song.duration_ticks.max(1) as f64;
                let view_ticks = if self.roll.view.px_per_tick > 0.0 {
                    roll_width as f64 / self.roll.view.px_per_tick as f64
                } else {
                    duration
                };
                let max_start = (duration - view_ticks).max(0.0);
                self.roll.view.start_tick = new_start.clamp(0.0, max_start);
            }
            if ov.navigated_horizontally {
                self.roll.cancel_interaction();
                self.store.config.follow = false;
                ui.ctx().request_repaint();
            }
        }
        ui.add_space(6.0);

        let outcome = self.roll.show(
            ui,
            &song,
            &shown,
            playhead_tick,
            self.store.config.middle_c,
            interactive,
        );
        let duration = song.duration_secs;
        self.song = Some(song);

        if let Some(seek) = outcome.seek_secs {
            self.seek_to(seek, duration);
            ui.ctx().request_repaint();
        }
        if outcome.navigated_horizontally && self.store.config.follow {
            // Manual pan or zoom during Follow switches Follow off. The toolbar
            // was already painted this frame with the old state, so schedule one
            // more frame to drop its highlight even if the pointer stops moving.
            self.store.config.follow = false;
            ui.ctx().request_repaint();
        }
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        let recents: Vec<PathBuf> = self
            .store
            .config
            .recent_files
            .iter()
            .take(5)
            .cloned()
            .collect();
        let mut open_clicked = false;
        let mut recent_clicked: Option<PathBuf> = None;

        ScrollArea::vertical()
            .id_salt("mv-empty-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail_h = ui.available_height();
                let content_h = 190.0
                    + 14.0
                    + 28.0
                    + 5.0
                    + 18.0
                    + 16.0
                    + 38.0
                    + if recents.is_empty() {
                        0.0
                    } else {
                        18.0 + 8.0 + recents.len() as f32 * 46.0
                    };
                let top = if avail_h > content_h {
                    ((avail_h - content_h) * 0.40).clamp(0.0, 64.0)
                } else {
                    4.0
                };
                ui.add_space(top);
                ui.vertical_centered(|ui| {
                    let width = ui.available_width().min(460.0);
                    let (ill_rect, _) =
                        ui.allocate_exact_size(vec2(width, 190.0), Sense::hover());
                    widgets::paint_empty_illustration(ui.painter(), ill_rect);

                    ui.add_space(14.0);
                    ui.add(Label::new(text(
                        "Open a MIDI file to get started",
                        semi(22.0),
                        TEXT,
                    )));
                    ui.add_space(5.0);
                    ui.add(
                        Label::new(text(
                            "Drop a .mid or .midi file anywhere in this window, or browse your computer. Files are only read, never modified.",
                            regular(13.0),
                            TEXT_DIM,
                        ))
                        .wrap(),
                    );
                    ui.add_space(16.0);
                    if widgets::button(
                        ui,
                        178.0,
                        38.0,
                        "Open MIDI file…",
                        Some(Icon::Open),
                        ButtonKind::Primary,
                        true,
                        "Open a MIDI file  (Ctrl+O)",
                    )
                    .clicked()
                    {
                        open_clicked = true;
                    }

                    if !recents.is_empty() {
                        ui.add_space(14.0);
                        ui.add(Label::new(text("RECENT FILES", semi(11.0), TEXT_MUTED)));
                        ui.add_space(6.0);
                        for path in &recents {
                            let row_w = ui.available_width().min(440.0);
                            let (rect, resp) = ui
                                .allocate_exact_size(vec2(row_w, 42.0), Sense::click());
                            let hovered = resp.hovered();
                            if hovered {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            let painter = ui.painter();
                            let fill = if hovered { ELEVATED } else { SURFACE };
                            let border = if hovered {
                                Color32::from_rgb(63, 75, 92)
                            } else {
                                BORDER_SOFT
                            };
                            painter.rect_filled(rect, CornerRadius::same(6), fill);
                            painter.rect_stroke(
                                rect,
                                CornerRadius::same(6),
                                Stroke::new(1.0, border),
                                StrokeKind::Inside,
                            );
                            let logo_rect = Rect::from_min_size(
                                pos2(rect.left() + 10.0, rect.center().y - 11.0),
                                vec2(22.0, 22.0),
                            );
                            widgets::paint_logo(painter, logo_rect);
                            let text_left = rect.left() + 42.0;
                            let text_w = (rect.right() - 12.0 - text_left).max(20.0);
                            let file_name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            let name = widgets::truncate_text(
                                painter,
                                &file_name,
                                semi(12.5),
                                text_w,
                            );
                            painter.text(
                                pos2(text_left, rect.top() + 6.0),
                                Align2::LEFT_TOP,
                                name,
                                semi(12.5),
                                TEXT,
                            );
                            let parent = path
                                .parent()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default();
                            let parent = widgets::truncate_text(
                                painter,
                                &parent,
                                regular(10.5),
                                text_w,
                            );
                            painter.text(
                                pos2(text_left, rect.top() + 23.0),
                                Align2::LEFT_TOP,
                                parent,
                                regular(10.5),
                                TEXT_MUTED,
                            );
                            if resp.clicked() {
                                recent_clicked = Some(path.clone());
                            }
                            let _ = resp.on_hover_text(
                                RichText::new(path.display().to_string())
                                    .font(regular(12.0))
                                    .color(TEXT),
                            );
                        }
                    }
                    ui.add_space(10.0);
                });
            });

        if open_clicked {
            self.help_open = false;
            self.pending_open_dialog = true;
        }
        if let Some(path) = recent_clicked {
            self.open_path(&path);
            ui.ctx().request_repaint();
        }
    }

    // ------------------------------------------------------------------
    // Status bar
    // ------------------------------------------------------------------

    fn status_bar(&mut self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());

        let gs_color = if self.gs_available { SUCCESS } else { DANGER };
        let gs_text = if self.gs_available {
            "GS synth ready"
        } else {
            "GS synth unavailable"
        };
        let gs_galley = ui
            .painter()
            .layout_no_wrap(gs_text.to_string(), regular(11.5), gs_color);
        let dot_r = 3.2;
        let gs_w = dot_r * 2.0 + 6.0 + gs_galley.size().x;
        let gs_left = rect.right() - gs_w;
        let gs_mid_y = rect.center().y;
        let gs_dot_x = gs_left + dot_r;
        let gs_text_x = gs_left + dot_r * 2.0 + 6.0;
        let gs_text_y = gs_mid_y - gs_galley.size().y * 0.5;

        let left_rect = Rect::from_min_max(
            rect.min,
            pos2((gs_left - 18.0).max(rect.left()), rect.bottom()),
        );

        let mut job = LayoutJob::default();
        let push = |job: &mut LayoutJob, s: &str, font: FontId, color: Color32| {
            job.append(
                s,
                0.0,
                TextFormat {
                    font_id: font,
                    color,
                    ..Default::default()
                },
            );
        };
        let sep = |job: &mut LayoutJob| push(job, "   ·   ", regular(12.0), TEXT_MUTED);

        if let Some(song) = &self.song {
            let hover: Option<HoverRef> = self.roll.hover;
            let hover_data = hover.and_then(|h| {
                let track = song.tracks.get(h.track_index)?;
                let note = track.notes.get(h.note_index)?;
                Some((h, track, note))
            });
            if let Some((_h, track, note)) = hover_data {
                let name = widgets::truncate_chars(&track.display_name(), 26);
                let mut note_label = note_name(note.pitch, self.store.config.middle_c);
                if note.channel == 9 {
                    if let Some(d) = drum_name(note.pitch) {
                        note_label.push_str(&format!(" · {d}"));
                    }
                }
                note_label.push_str(&format!(" (MIDI {})", note.pitch));
                let start_s = song.tempo_map.tick_to_seconds(note.start_tick as f64);
                let end_s = song.tempo_map.tick_to_seconds(note.end_tick as f64);
                let bb = song.time_sigs.bar_beat(note.start_tick as f64);

                push(&mut job, &name, semi(12.0), track_color(track.color_index));
                sep(&mut job);
                push(&mut job, &note_label, semi(12.0), TEXT);
                sep(&mut job);
                push(&mut job, &format!("Vel {}", note.velocity), regular(12.0), TEXT_DIM);
                sep(&mut job);
                push(&mut job, &format!("Ch {}", note.channel + 1), regular(12.0), TEXT_DIM);
                sep(&mut job);
                push(
                    &mut job,
                    &format!("Bar {} · Beat {:.2}", bb.bar, bb.beat),
                    regular(12.0),
                    TEXT_DIM,
                );
                sep(&mut job);
                push(
                    &mut job,
                    &format!(
                        "{} – {} ({:.2} s)",
                        format_time(start_s),
                        format_time(end_s),
                        (end_s - start_s).max(0.0)
                    ),
                    regular(12.0),
                    TEXT_DIM,
                );
            } else {
                push(&mut job, &song.file_name, semi(12.0), TEXT);
                sep(&mut job);
                push(&mut job, &format!("Format {}", song.format), regular(12.0), TEXT_DIM);
                sep(&mut job);
                push(&mut job, &format!("{} PPQ", song.ppq), regular(12.0), TEXT_DIM);
                let tracks_label = if song.tracks.len() == 1 {
                    "1 track".to_string()
                } else {
                    format!("{} tracks", song.tracks.len())
                };
                sep(&mut job);
                push(&mut job, &tracks_label, regular(12.0), TEXT_DIM);
                sep(&mut job);
                push(
                    &mut job,
                    &format!("{} notes", widgets::format_count(song.total_notes)),
                    regular(12.0),
                    TEXT_DIM,
                );
                sep(&mut job);
                push(
                    &mut job,
                    &format!("{} time", song.time_sigs.time_signature_label(0.0)),
                    regular(12.0),
                    TEXT_DIM,
                );
            }
        } else {
            push(&mut job, "No file open", regular(12.0), TEXT_MUTED);
            sep(&mut job);
            push(
                &mut job,
                "Drop a .mid or .midi file anywhere, or press Ctrl+O",
                regular(12.0),
                TEXT_MUTED,
            );
        }

        {
            let painter = ui.painter().with_clip_rect(rect);
            let left_painter = painter.with_clip_rect(left_rect);
            let galley = left_painter.layout_job(job);
            left_painter.galley(
                pos2(left_rect.left(), rect.center().y - galley.size().y * 0.5),
                galley,
                TEXT_DIM,
            );
            painter.circle_filled(pos2(gs_dot_x, gs_mid_y), dot_r, gs_color);
            painter.galley(pos2(gs_text_x, gs_text_y), gs_galley, gs_color);
        }

        let gs_rect = Rect::from_min_max(pos2(gs_left - 4.0, rect.top()), rect.max);
        let tooltip = if self.gs_available {
            format!(
                "Playback is sent only to {GS_DEVICE_NAME}. No ASIO, exclusive-mode or controller devices are opened."
            )
        } else {
            format!(
                "{GS_DEVICE_NAME} was not found, so Play is disabled. The piano roll still works normally."
            )
        };
        let _ = ui
            .interact(gs_rect, Id::unique("mv-gs-status"), Sense::hover())
            .on_hover_text(RichText::new(tooltip).font(regular(12.0)).color(TEXT));
    }
}

// ---------------------------------------------------------------------------
// eframe::App
// ---------------------------------------------------------------------------

impl eframe::App for MidiViewerApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frame_time = ctx.input(|i| i.time);

        // Clicking anywhere drops keyboard focus from any egui widget so that
        // Space reliably means Play/Pause afterwards.
        if ctx.input(|i| i.pointer.any_pressed()) {
            ctx.memory_mut(|m| m.stop_text_input());
        }
        let focus_none = ctx.memory(|m| m.focused().is_none());

        // Keyboard shortcuts.
        let (open_key, fit_key, f11_key, space_key, esc_key) = ctx.input_mut(|i| {
            let open = i.consume_key(Modifiers::CTRL, Key::O);
            let fit = i.consume_key(Modifiers::NONE, Key::F);
            let f11 = i.consume_key(Modifiers::NONE, Key::F11);
            let esc = i.key_pressed(Key::Escape);
            let space = !esc && i.key_pressed(Key::Space) && !i.modifiers.any();
            (open, fit, f11, space, esc)
        });
        if open_key {
            self.help_open = false;
            self.pending_open_dialog = true;
        }
        if f11_key {
            self.toggle_fullscreen(&ctx);
        }
        if fit_key && self.song.is_some() {
            self.roll.request_fit();
            self.roll.cancel_interaction();
            ctx.request_repaint();
        }
        if esc_key && self.help_open {
            self.help_open = false;
            ctx.request_repaint();
        }
        if space_key && focus_none && !self.help_open {
            self.toggle_play();
            ctx.request_repaint();
        }

        // Drag and drop.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| {
                    let p = f.path();
                    if p.as_os_str().is_empty() {
                        None
                    } else {
                        Some(p.to_path_buf())
                    }
                })
                .collect()
        });
        if !dropped.is_empty() {
            let chosen = dropped
                .iter()
                .find(|p| is_midi_path(p))
                .cloned()
                .or_else(|| dropped.first().cloned());
            if let Some(path) = chosen {
                self.open_path(&path);
                ctx.request_repaint();
            }
        }
        let hovered_names: Vec<String> = ctx.input(|i| {
            i.raw
                .hovered_files
                .iter()
                .map(|f| {
                    f.path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "MIDI file".to_string())
                })
                .collect()
        });

        // Transport progress, natural end-of-song detection and Follow.
        self.advance_playback(&ctx);

        // While the synth is missing, check again every few seconds so the app
        // recovers if the device becomes available later.
        if !self.gs_available && self.frame_time >= self.next_gs_probe {
            self.next_gs_probe = self.frame_time + 3.0;
            if playback::gs_output_available() {
                self.gs_available = true;
                self.show_toast(
                    format!("{GS_DEVICE_NAME} is ready."),
                    ToastKind::Info,
                );
            }
        }

        // Panels.
        egui::Panel::top("mv-toolbar")
            .exact_size(TOOLBAR_HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(10, 0))
                    .stroke(Stroke::new(1.0, BORDER_SOFT)),
            )
            .show(ui, |ui| self.toolbar(ui));

        egui::Panel::bottom("mv-status")
            .exact_size(STATUS_HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(PANEL_ALT)
                    .inner_margin(Margin::symmetric(12, 0))
                    .stroke(Stroke::new(1.0, BORDER_SOFT)),
            )
            .show(ui, |ui| self.status_bar(ui));

        if self.store.config.tracks_visible {
            egui::Panel::left("mv-tracks")
                .exact_size(TRACKS_WIDTH)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(PANEL)
                        .inner_margin(Margin::symmetric(10, 10))
                        .stroke(Stroke::new(1.0, BORDER_SOFT)),
                )
                .show(ui, |ui| self.tracks_panel(ui));
        }

        eframe::egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(8, 6)),
            )
            .show(ui, |ui| self.central(ui));

        // Overlays.
        if self.help_open {
            let action = help_overlay(&ctx, self.store.config.middle_c);
            match action {
                HelpAction::None => {}
                HelpAction::Close => {
                    self.help_open = false;
                    ctx.request_repaint();
                }
                HelpAction::SetMiddleC(value) => {
                    self.store.config.middle_c = value;
                    ctx.request_repaint();
                }
            }
        }
        if !hovered_names.is_empty() {
            drop_overlay(&ctx, &hovered_names);
        }
        self.show_toast_overlay(&ctx);

        // Native open dialog is blocking, so run it after this frame's layout.
        if self.pending_open_dialog {
            self.pending_open_dialog = false;
            self.help_open = false;
            if let Some(path) = self.pick_file() {
                self.open_path(&path);
            }
            ctx.request_repaint();
        }

        self.capture_window_state(&ctx);

        if self.playing {
            ctx.request_repaint();
        }
        if self.toast.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if !self.gs_available {
            ctx.request_repaint_after(Duration::from_secs(3));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Drop guarantees every note is silenced before the process exits.
        let _ = self.player.stop();
        self.playing = false;
        self.store.save();
    }
}

impl MidiViewerApp {
    fn show_toast_overlay(&mut self, ctx: &egui::Context) {
        let Some(toast) = &self.toast else {
            return;
        };
        if self.frame_time >= toast.until {
            self.toast = None;
            return;
        }
        let (fill, border, dot) = match toast.kind {
            ToastKind::Info => (ELEVATED, BORDER, ACCENT),
            ToastKind::Error => (DANGER_TINT, mix(DANGER, BORDER, 0.45), DANGER),
        };
        let message = toast.message.clone();
        Area::new(Id::unique("mv-toast"))
            .order(Order::Tooltip)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -(STATUS_HEIGHT + 10.0)))
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_max_width(620.0);
                Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(14, 9))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (dot_rect, _) =
                                ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                            ui.painter().circle_filled(dot_rect.center(), 3.5, dot);
                            ui.add(
                                Label::new(
                                    RichText::new(message).font(regular(12.5)).color(TEXT),
                                )
                                .wrap(),
                            );
                        });
                    });
            });
    }
}

// ---------------------------------------------------------------------------
// Free-standing helpers
// ---------------------------------------------------------------------------

fn is_midi_path(path: &Path) -> bool {
    path.extension()
        .map(|e| {
            let e = e.to_string_lossy();
            e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi")
        })
        .unwrap_or(false)
}

fn drop_overlay(ctx: &egui::Context, names: &[String]) {
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        Order::Foreground,
        Id::unique("mv-drop"),
    ));
    painter.rect_filled(screen, 0.0, Color32::from_black_alpha(155));
    let card = Rect::from_center_size(
        screen.center(),
        vec2((screen.width() - 80.0).clamp(300.0, 520.0), 184.0),
    );
    painter.rect_filled(
        card.translate(vec2(0.0, 8.0)),
        CornerRadius::same(14),
        Color32::from_black_alpha(90),
    );
    painter.rect_filled(card, CornerRadius::same(14), PANEL);
    painter.rect_stroke(
        card,
        CornerRadius::same(14),
        Stroke::new(2.0, ACCENT),
        StrokeKind::Inside,
    );
    widgets::paint_icon(
        &painter,
        Icon::Open,
        pos2(card.center().x, card.top() + 46.0),
        34.0,
        ACCENT,
    );
    painter.text(
        pos2(card.center().x, card.top() + 90.0),
        Align2::CENTER_CENTER,
        "Drop to open",
        semi(20.0),
        TEXT,
    );
    painter.text(
        pos2(card.center().x, card.top() + 120.0),
        Align2::CENTER_CENTER,
        "Release to open in MidiViewer",
        regular(13.0),
        TEXT_DIM,
    );
    let detail = if names.len() == 1 {
        format!("{}", widgets::truncate_chars(&names[0], 52))
    } else {
        format!(
            "{} files — the first MIDI file will open",
            names.len()
        )
    };
    painter.text(
        pos2(card.center().x, card.top() + 148.0),
        Align2::CENTER_CENTER,
        detail,
        regular(11.5),
        TEXT_MUTED,
    );
}

const HELP_NAV: &[(&str, &str)] = &[
    ("Middle-drag", "Pan freely in time and pitch"),
    ("Wheel", "Scroll pitches up and down"),
    ("Shift + wheel", "Scroll through time"),
    ("Ctrl + wheel", "Zoom time around the pointer"),
    ("Alt + wheel", "Change row height at the pointer"),
    ("Left-drag roll", "Pan the view"),
    ("Ruler click / drag", "Seek (pauses playback)"),
    ("F", "Fit visible notes in the view"),
];

const HELP_PLAY: &[(&str, &str)] = &[
    ("Space", "Play or pause visible tracks"),
    ("Stop button", "Silence the synth, return to start"),
    ("Follow", "Auto-scroll; manual pan or zoom turns it off"),
    ("Track chips", "Eye = show/hide. S = solo (click again to restore)"),
    ("Pin / F11", "Always on top / fullscreen"),
    ("Ctrl+O", "Open a MIDI file"),
    ("Tracks button", "Show or hide the track panel"),
    ("Esc", "Close this card"),
];

struct HelpEntry {
    label: Arc<egui::Galley>,
    desc: Arc<egui::Galley>,
}

fn layout_help_column(
    painter: &egui::Painter,
    heading: &str,
    items: &[(&str, &str)],
    col_w: f32,
) -> (Arc<egui::Galley>, Vec<HelpEntry>, f32) {
    let head = painter.layout_no_wrap(heading.to_string(), semi(13.0), ACCENT);
    let mut entries = Vec::with_capacity(items.len());
    let mut h = head.size().y + 9.0;
    for (label, desc) in items {
        let label_galley = painter.layout_no_wrap((*label).to_string(), semi(12.0), TEXT);
        let desc_galley = painter.layout((*desc).to_string(), regular(11.5), TEXT_DIM, col_w);
        h += label_galley.size().y + 1.0 + desc_galley.size().y + 8.0;
        entries.push(HelpEntry {
            label: label_galley,
            desc: desc_galley,
        });
    }
    (head, entries, h)
}

fn help_overlay(ctx: &egui::Context, middle_c: u8) -> HelpAction {
    let mut action = HelpAction::None;
    let screen = ctx.content_rect();

    Area::new(Id::unique("mv-help"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (bg_rect, bg_resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            let painter = ui.painter().with_clip_rect(bg_rect);
            painter.rect_filled(bg_rect, 0.0, Color32::from_black_alpha(168));

            let card_w = 680.0f32.min(bg_rect.width() - 28.0);
            let pad = 22.0f32;
            let inner_w = card_w - pad * 2.0;
            let col_gap = 24.0f32;
            let col_w = ((inner_w - col_gap) * 0.5).max(120.0);

            let title = painter.layout_no_wrap("Controls & playback".to_string(), semi(20.0), TEXT);
            let subtitle = painter.layout(
                "MidiViewer only reads your MIDI files. Playback goes only to Microsoft GS Wavetable Synth — no ASIO, exclusive-mode or controller devices are touched."
                    .to_string(),
                regular(12.0),
                TEXT_DIM,
                inner_w,
            );

            let (nav_head, nav_entries, nav_h) =
                layout_help_column(&painter, "Navigation", HELP_NAV, col_w);
            let (play_head, play_entries, play_h) =
                layout_help_column(&painter, "Playback & display", HELP_PLAY, col_w);
            let cols_h = nav_h.max(play_h);

            let mc_label = painter.layout_no_wrap("Middle C label".to_string(), semi(12.5), TEXT);
            let mc_label_h = mc_label.size().y;
            let mc_desc_w = (inner_w - 200.0).max(120.0);
            let mc_desc = painter.layout(
                "How MIDI note 60 (middle C) is named on the keyboard and in note details."
                    .to_string(),
                regular(11.5),
                TEXT_DIM,
                mc_desc_w,
            );
            let mc_desc_h = mc_desc.size().y;
            let mc_text_h = mc_label_h + 1.0 + mc_desc_h;
            let mc_h = mc_text_h.max(30.0);

            let pad_top = 22.0f32;
            let pad_bottom = 18.0f32;
            let close_size = vec2(88.0, 32.0);
            let footer_gap = 12.0f32;
            let total_h = pad_top
                + title.size().y
                + 4.0
                + subtitle.size().y
                + 14.0
                + cols_h
                + 12.0
                + 1.0
                + 12.0
                + mc_h
                + footer_gap
                + close_size.y
                + pad_bottom;

            let card = Rect::from_center_size(bg_rect.center(), vec2(card_w, total_h));
            painter.rect_filled(
                card.translate(vec2(0.0, 8.0)),
                CornerRadius::same(14),
                Color32::from_black_alpha(95),
            );
            painter.rect_filled(card, CornerRadius::same(12), Color32::from_rgb(25, 31, 40));
            painter.rect_stroke(
                card,
                CornerRadius::same(12),
                Stroke::new(1.0, BORDER),
                StrokeKind::Inside,
            );

            let mut y = card.top() + pad_top;
            painter.galley(pos2(card.left() + pad, y), title.clone(), TEXT);
            y += title.size().y + 4.0;
            painter.galley(pos2(card.left() + pad, y), subtitle.clone(), TEXT_DIM);
            y += subtitle.size().y + 14.0;

            let cols_top = y;
            let columns = [
                (nav_head, nav_entries, card.left() + pad),
                (play_head, play_entries, card.left() + pad + col_w + col_gap),
            ];
            for (head, entries, x) in columns {
                let mut cy = cols_top;
                let head_h = head.size().y;
                painter.galley(pos2(x, cy), head, ACCENT);
                cy += head_h + 9.0;
                for entry in entries {
                    let label_h = entry.label.size().y;
                    let desc_h = entry.desc.size().y;
                    painter.galley(pos2(x, cy), entry.label, TEXT);
                    cy += label_h + 1.0;
                    painter.galley(pos2(x, cy), entry.desc, TEXT_DIM);
                    cy += desc_h + 8.0;
                }
            }
            y += cols_h + 12.0;

            painter.line_segment(
                [pos2(card.left() + pad, y), pos2(card.right() - pad, y)],
                Stroke::new(1.0, BORDER_SOFT),
            );
            y += 12.0;

            let mc_top = y + (mc_h - mc_text_h) * 0.5;
            painter.galley(pos2(card.left() + pad, mc_top), mc_label, TEXT);
            painter.galley(
                pos2(card.left() + pad, mc_top + mc_label_h + 1.0),
                mc_desc,
                TEXT_DIM,
            );

            // Middle C chips, right aligned on the same row.
            let chip_w = 52.0f32;
            let chip_h = 28.0f32;
            let chip_gap = 8.0f32;
            let chips_total = chip_w * 3.0 + chip_gap * 2.0;
            let chips_x = card.right() - pad - chips_total;
            let chip_y = y + (mc_h - chip_h) * 0.5;
            for (idx, value) in [3u8, 4, 5].into_iter().enumerate() {
                let rect = Rect::from_min_size(
                    pos2(chips_x + idx as f32 * (chip_w + chip_gap), chip_y),
                    vec2(chip_w, chip_h),
                );
                let label = format!("C{value}");
                let resp = widgets::chip(
                    ui,
                    rect,
                    Id::unique(("mv-help-mc", value)),
                    Some(&label),
                    None,
                    middle_c == value,
                    "",
                );
                if resp.clicked() {
                    action = HelpAction::SetMiddleC(value);
                }
            }
            y += mc_h + footer_gap;

            let close_rect = Rect::from_min_size(
                pos2(card.right() - pad - close_size.x, y),
                close_size,
            );
            let hint = painter.layout_no_wrap(
                "Tip: hover any note to see its details in the status bar.".to_string(),
                regular(11.5),
                TEXT_MUTED,
            );
            painter.galley(
                pos2(card.left() + pad, close_rect.center().y - hint.size().y * 0.5),
                hint,
                TEXT_MUTED,
            );
            if widgets::button_at(
                ui,
                close_rect,
                Id::unique("mv-help-close"),
                "Close",
                Some(Icon::Close),
                ButtonKind::Primary,
                true,
                "Close this card  (Esc)",
            )
            .clicked()
            {
                action = HelpAction::Close;
            }

            // Clicking the dimmed backdrop outside the card closes the card.
            if bg_resp.clicked() {
                let pos = ui.input(|i| i.pointer.interact_pos());
                if pos.is_none_or(|p| !card.contains(p)) {
                    action = HelpAction::Close;
                }
            }
        });

    action
}
