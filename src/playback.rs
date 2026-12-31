//! Basic playback to the built-in Microsoft GS Wavetable Synth.
//!
//! This module deliberately knows about exactly one output device. Other MIDI
//! ports (controllers, loopback ports, MIDI mappers) are never opened, and no
//! ASIO or exclusive-mode audio APIs are used anywhere in the application.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use midir::{MidiOutput, MidiOutputConnection};

use crate::midi::{ChannelEvent, ChannelEventKind, GS_DEVICE_NAME, Song};

const RESET_CONTROLLERS: [u8; 3] = [120, 121, 123]; // all sound off, reset all controllers, all notes off

/// Returns the index of the one permitted output port, if present.
///
/// Only the built-in GS synth's exact name is accepted. Matching is deliberately
/// narrow: no prefix fallback and no "use whatever is first" behaviour.
pub fn find_gs_output_index(port_names: &[String]) -> Option<usize> {
    port_names
        .iter()
        .position(|name| name.trim().eq_ignore_ascii_case(GS_DEVICE_NAME))
}

/// Quick non-invasive check used to enable/disable playback controls.
/// Creating a midir output client does not open any MIDI device.
pub fn gs_output_available() -> bool {
    let Ok(output) = MidiOutput::new("MidiViewer Probe") else {
        return false;
    };
    let ports = output.ports();
    let names: Vec<String> = ports
        .iter()
        .map(|port| output.port_name(port).unwrap_or_default())
        .collect();
    find_gs_output_index(&names).is_some()
}

fn open_gs_output() -> Result<MidiOutputConnection, String> {
    let output = MidiOutput::new("MidiViewer Playback")
        .map_err(|e| format!("Couldn't access the Windows MIDI system: {e}"))?;
    let ports = output.ports();
    let names: Vec<String> = ports
        .iter()
        .map(|port| output.port_name(port).unwrap_or_default())
        .collect();
    let Some(index) = find_gs_output_index(&names) else {
        return Err(format!(
            "{GS_DEVICE_NAME} isn't available on this system, so playback is disabled. The piano roll still works."
        ));
    };
    output
        .connect(&ports[index], "MidiViewer")
        .map_err(|e| format!("Couldn't open {GS_DEVICE_NAME}: {e}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedMessage {
    pub time_us: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct PlaybackPlan {
    pub start_us: u64,
    pub end_us: u64,
    /// Channel setup and reset messages sent once before the first event.
    pub setup: Vec<Vec<u8>>,
    pub events: Vec<TimedMessage>,
}

#[derive(Debug, Clone)]
struct ChannelState {
    program: u8,
    controllers: [Option<u8>; 128],
    bend_lsb: u8,
    bend_msb: u8,
    pressure: Option<u8>,
}

impl Default for ChannelState {
    fn default() -> Self {
        Self {
            program: 0,
            controllers: [None; 128],
            bend_lsb: 0,
            bend_msb: 0x40, // centre of a 14-bit pitch bend
            pressure: None,
        }
    }
}

impl ChannelState {
    fn apply(&mut self, event: &ChannelEvent) {
        match event.kind {
            ChannelEventKind::ProgramChange { program } => {
                self.program = program & 0x7f;
            }
            ChannelEventKind::Controller { controller, value } => {
                match controller {
                    120 | 123 => {} // all sound off / all notes off
                    121 => {
                        // Reset All Controllers
                        self.controllers = [None; 128];
                        self.bend_lsb = 0;
                        self.bend_msb = 0x40;
                        self.pressure = None;
                    }
                    _ => self.controllers[controller as usize] = Some(value & 0x7f),
                }
            }
            ChannelEventKind::PitchBend { lsb, msb } => {
                self.bend_lsb = lsb & 0x7f;
                self.bend_msb = msb & 0x7f;
            }
            ChannelEventKind::ChannelAftertouch { pressure } => {
                self.pressure = Some(pressure & 0x7f);
            }
            ChannelEventKind::NoteOn { .. }
            | ChannelEventKind::NoteOff { .. }
            | ChannelEventKind::PolyAftertouch { .. } => {}
        }
    }

    fn emit_setup(&self, channel: u8, out: &mut Vec<Vec<u8>>) {
        let ch = channel & 0x0f;
        // Bank select must precede the program change for GS/GM instruments.
        for bank_cc in [0u8, 32] {
            if let Some(value) = self.controllers[bank_cc as usize] {
                out.push(vec![0xb0 | ch, bank_cc, value]);
            }
        }
        out.push(vec![0xc0 | ch, self.program & 0x7f]);

        for (cc, value) in self.controllers.iter().enumerate() {
            let cc = cc as u8;
            // Bank selects were already sent, sustain/sostenuto are reset to off
            // so no note from before the start position can be held, and the
            // channel-mode controllers are handled separately.
            if matches!(cc, 0 | 32 | 64 | 66 | 120..=127) {
                continue;
            }
            if let Some(value) = value {
                out.push(vec![0xb0 | ch, cc, *value]);
            }
        }

        if (self.bend_lsb, self.bend_msb) != (0, 0x40) {
            out.push(vec![0xe0 | ch, self.bend_lsb, self.bend_msb]);
        }
        if let Some(pressure) = self.pressure {
            out.push(vec![0xd0 | ch, pressure]);
        }
    }
}

fn reset_messages() -> Vec<Vec<u8>> {
    let mut msgs = Vec::with_capacity(16 * 5);
    for ch in 0..16u8 {
        for cc in RESET_CONTROLLERS {
            msgs.push(vec![0xb0 | ch, cc, 0]);
        }
        // Make sure sustained/sostenuto notes can never carry over from a
        // previous playback run or from an earlier position in the file.
        msgs.push(vec![0xb0 | ch, 64, 0]);
        msgs.push(vec![0xb0 | ch, 66, 0]);
    }
    msgs
}

pub fn silence_messages() -> Vec<Vec<u8>> {
    reset_messages()
}

fn secs_to_us(seconds: f64) -> u64 {
    (seconds.max(0.0) * 1_000_000.0).round() as u64
}

/// Build the complete message stream for a play/pause/seek action.
///
/// The plan is pure data and is unit-tested without touching audio hardware.
/// Only channel events belonging to visible tracks are sent. Controller and
/// program state from before `start_secs` is reconstructed so starting in the
/// middle of a song still uses the right sounds.
pub fn build_plan(song: &Song, visible: &[bool], start_secs: f64) -> PlaybackPlan {
    let end_us = secs_to_us(song.duration_secs);
    let start_us = secs_to_us(start_secs.clamp(0.0, song.duration_secs)).min(end_us);

    let mut states: [ChannelState; 16] = std::array::from_fn(|_| ChannelState::default());
    let mut used = [false; 16];
    let mut raw_events: Vec<(u64, usize, u32, Vec<u8>)> = Vec::new();

    for (track_pos, track) in song.tracks.iter().enumerate() {
        if !visible.get(track_pos).copied().unwrap_or(false) {
            continue;
        }
        for event in &track.channel_events {
            let time_us = secs_to_us(song.tempo_map.tick_to_seconds(event.tick as f64));
            if time_us > end_us.saturating_add(500) {
                continue;
            }
            let ch = (event.channel & 0x0f) as usize;
            used[ch] = true;
            if time_us < start_us {
                states[ch].apply(event);
            } else {
                raw_events.push((
                    time_us.min(end_us),
                    track_pos,
                    event.order,
                    event.encode(),
                ));
            }
        }
    }

    raw_events.sort_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));

    let mut setup = reset_messages();
    for (ch, state) in states.iter().enumerate() {
        if used[ch] {
            state.emit_setup(ch as u8, &mut setup);
        }
    }

    PlaybackPlan {
        start_us,
        end_us,
        setup,
        events: raw_events
            .into_iter()
            .map(|(time_us, _, _, bytes)| TimedMessage { time_us, bytes })
            .collect(),
    }
}

fn silence(connection: &mut MidiOutputConnection) {
    for msg in silence_messages() {
        let _ = connection.send(&msg);
    }
}

struct Shared {
    stop: AtomicBool,
    running: AtomicBool,
    position_us: AtomicU64,
    error: Mutex<Option<String>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            running: AtomicBool::new(false),
            position_us: AtomicU64::new(0),
            error: Mutex::new(None),
        }
    }
}

/// Wait until `deadline`, updating the shared playhead position as time passes.
/// Returns false as soon as a stop has been requested.
fn wait_until(
    deadline: Instant,
    start_instant: Instant,
    start_us: u64,
    end_us: u64,
    shared: &Shared,
) -> bool {
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let remaining = deadline.saturating_duration_since(now);
        // Sleep in short slices so the playhead advances smoothly between
        // sparse events and stop requests are handled promptly.
        if remaining > Duration::from_millis(5) {
            thread::sleep(Duration::from_millis(4));
        } else {
            thread::sleep(remaining.min(Duration::from_micros(700)));
        }
        let elapsed_us = start_instant.elapsed().as_micros() as u64;
        let pos = start_us.saturating_add(elapsed_us).min(end_us);
        shared.position_us.store(pos, Ordering::Relaxed);
    }
}

fn run_schedule(plan: &PlaybackPlan, shared: &Shared) -> Result<(), String> {
    let mut connection = open_gs_output()?;

    let result = (|| -> Result<(), String> {
        for msg in &plan.setup {
            connection
                .send(msg)
                .map_err(|e| format!("Couldn't configure {GS_DEVICE_NAME}: {e}"))?;
        }

        let start_instant = Instant::now();
        let origin_us = plan.start_us;
        shared.position_us.store(origin_us, Ordering::Relaxed);

        for message in &plan.events {
            let offset = message.time_us.saturating_sub(origin_us);
            let deadline = start_instant + Duration::from_micros(offset);
            if !wait_until(deadline, start_instant, origin_us, plan.end_us, shared) {
                return Ok(());
            }
            connection
                .send(&message.bytes)
                .map_err(|e| format!("Lost connection to {GS_DEVICE_NAME}: {e}"))?;
            shared
                .position_us
                .store(message.time_us.min(plan.end_us), Ordering::Relaxed);
        }

        let end_offset = plan.end_us.saturating_sub(origin_us);
        let end_deadline = start_instant + Duration::from_micros(end_offset);
        if wait_until(end_deadline, start_instant, origin_us, plan.end_us, shared) {
            shared.position_us.store(plan.end_us, Ordering::Relaxed);
        }
        Ok(())
    })();

    // Always silence the synth before releasing the port, whether playback
    // ended normally, was stopped, or an error occurred part-way through.
    silence(&mut connection);
    result
}

fn playback_thread(plan: PlaybackPlan, shared: Arc<Shared>) {
    let result = run_schedule(&plan, &shared);
    if let Err(message) = result {
        if let Ok(mut slot) = shared.error.lock() {
            *slot = Some(message);
        }
    }
    shared.running.store(false, Ordering::Release);
}

/// Owns the background playback thread. Pause and stop are both implemented by
/// stopping the thread and rebuilding a stream from the current position; this
/// keeps channel state deterministic and guarantees that all notes are silenced
/// when we let go of the synth.
#[derive(Default)]
pub struct Player {
    shared: Option<Arc<Shared>>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.thread.is_some()
            && self
                .shared
                .as_ref()
                .is_some_and(|s| s.running.load(Ordering::Acquire))
    }

    pub fn position_secs(&self) -> f64 {
        self.shared
            .as_ref()
            .map(|s| s.position_us.load(Ordering::Relaxed) as f64 / 1_000_000.0)
            .unwrap_or(0.0)
    }

    pub fn start(&mut self, plan: PlaybackPlan) {
        self.stop();

        let shared = Arc::new(Shared::new());
        shared
            .position_us
            .store(plan.start_us, Ordering::Relaxed);
        shared.running.store(true, Ordering::Release);

        let thread_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("midi-playback".to_string())
            .spawn(move || playback_thread(plan, thread_shared));

        match handle {
            Ok(handle) => {
                self.shared = Some(shared);
                self.thread = Some(handle);
            }
            Err(e) => {
                shared.running.store(false, Ordering::Release);
                if let Ok(mut slot) = shared.error.lock() {
                    *slot = Some(format!("Couldn't start the playback thread: {e}"));
                }
                self.shared = Some(shared);
                self.thread = None;
            }
        }
    }

    /// Request a stop, wait for the worker to silence the synth and release the
    /// port, then return the most recent playhead position in seconds.
    pub fn stop(&mut self) -> f64 {
        if let Some(shared) = &self.shared {
            shared.stop.store(true, Ordering::Release);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.position_secs()
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.shared
            .as_ref()
            .and_then(|s| s.error.lock().ok().and_then(|mut slot| slot.take()))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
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

    fn build_midi(tracks: &[Vec<u8>], ppq: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"MThd");
        out.extend_from_slice(&6u32.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
        out.extend_from_slice(&ppq.to_be_bytes());
        for track in tracks {
            out.extend_from_slice(b"MTrk");
            out.extend_from_slice(&(track.len() as u32).to_be_bytes());
            out.extend_from_slice(track);
        }
        out
    }

    fn conductor() -> Vec<u8> {
        let mut t = Vec::new();
        ev(0, &[0xff, 0x51, 0x03, 0x07, 0xa1, 0x20], &mut t); // 500000 us, 120 BPM
        ev(960, &[0xff, 0x2f, 0x00], &mut t);
        t
    }

    fn song_with_two_tracks() -> Song {
        let mut lead = Vec::new();
        ev(0, &[0xc0, 40], &mut lead); // Violin on ch 1
        ev(0, &[0xb0, 7, 90], &mut lead); // channel volume
        ev(480, &[0x90, 60, 100], &mut lead); // note starts at 0.5 s
        ev(480, &[0x80, 60, 0], &mut lead); // ends at 1.0 s
        ev(0, &[0xc0, 73], &mut lead); // Flute for the next note
        ev(480, &[0x90, 64, 90], &mut lead); // starts at 1.5 s
        ev(960, &[0x80, 64, 0], &mut lead);
        ev(0, &[0xff, 0x2f, 0x00], &mut lead);

        let mut hidden = Vec::new();
        ev(0, &[0xc1, 33], &mut hidden); // Electric Bass on ch 2
        ev(0, &[0x91, 36, 100], &mut hidden);
        ev(1920, &[0x81, 36, 0], &mut hidden);
        ev(0, &[0xff, 0x2f, 0x00], &mut hidden);

        let bytes = build_midi(&[conductor(), lead, hidden], 480);
        parse_song(&bytes, Path::new("play.mid")).unwrap()
    }

    #[test]
    fn only_exact_gs_name_is_selected() {
        let names = vec![
            "Arturia MiniLab mkII".to_string(),
            "Microsoft MIDI Mapper".to_string(),
            "Microsoft GS Wavetable Synth 2".to_string(),
            "  microsoft gs wavetable synth ".to_string(),
        ];
        assert_eq!(find_gs_output_index(&names), Some(3));

        let without_gs = vec![
            "Arturia MiniLab mkII".to_string(),
            "Microsoft MIDI Mapper".to_string(),
        ];
        assert_eq!(find_gs_output_index(&without_gs), None);
    }

    #[test]
    fn hidden_tracks_are_excluded_and_setup_rebuilds_state() {
        let song = song_with_two_tracks();
        let plan = build_plan(&song, &[true, false], 0.75);

        // Nothing from the hidden bass track (channel 2) may be present apart
        // from the harmless all-channel reset block.
        let reset_count = silence_messages().len();
        let active_setup_and_events: Vec<&Vec<u8>> = plan
            .setup
            .iter()
            .skip(reset_count)
            .chain(plan.events.iter().map(|e| &e.bytes))
            .collect();
        assert!(
            active_setup_and_events.iter().all(|m| (m[0] & 0x0f) != 1),
            "hidden channel leaked"
        );
        assert!(plan.events.iter().all(|e| (e.bytes[0] & 0x0f) != 1));

        // Violin program and channel volume are reconstructed, and the note
        // that started before the seek point is not retriggered.
        assert!(plan.setup.contains(&vec![0xc0, 40]));
        assert!(plan.setup.contains(&vec![0xb0, 7, 90]));
        assert!(plan.events.iter().all(|e| e.time_us >= plan.start_us));
        assert!(!plan.events.iter().any(|e| e.bytes.starts_with(&[0x90, 60])));
        // The post-start program change (at 1.0 s) and second note (at 1.5 s)
        // remain scheduled.
        assert!(plan
            .events
            .iter()
            .any(|e| e.time_us == secs_to_us(1.0) && e.bytes == vec![0xc0, 73]));
        assert!(plan
            .events
            .iter()
            .any(|e| e.time_us == secs_to_us(1.5) && e.bytes == vec![0x90, 64, 90]));
        let last = plan.events.iter().max_by_key(|e| e.time_us).unwrap();
        assert_eq!(last.bytes, vec![0x80, 64, 0]);
        assert_eq!(last.time_us, secs_to_us(2.5));
    }

    #[test]
    fn setup_starts_with_all_sound_off_and_never_sustains_old_notes() {
        let song = song_with_two_tracks();
        let plan = build_plan(&song, &[true, true], 0.0);
        for ch in 0..16u8 {
            for cc in RESET_CONTROLLERS {
                assert!(plan.setup.contains(&vec![0xb0 | ch, cc, 0]));
            }
            assert!(plan.setup.contains(&vec![0xb0 | ch, 64, 0]));
            assert!(plan.setup.contains(&vec![0xb0 | ch, 66, 0]));
        }
        let cleanup = silence_messages();
        assert_eq!(cleanup.len(), 16 * 5);
        assert!(cleanup.contains(&vec![0xb9, 123, 0]));
    }

    #[test]
    fn visible_tracks_and_end_time_are_handled() {
        let song = song_with_two_tracks();
        let plan = build_plan(&song, &[true, true], 0.0);
        assert_eq!(plan.start_us, 0);
        assert_eq!(plan.end_us, secs_to_us(2.5));
        assert!(plan.events.iter().any(|e| e.bytes == vec![0x91, 36, 100]));
        assert!(plan.events.iter().any(|e| e.bytes == vec![0x81, 36, 0]));

        // Starting at/after the end produces an empty schedule without panicking.
        let plan = build_plan(&song, &[true, true], 99.0);
        assert_eq!(plan.start_us, plan.end_us);
        assert!(plan.events.iter().all(|e| e.time_us >= plan.start_us));
    }

    #[test]
    fn controller_reset_and_pitch_bend_state_are_tracked() {
        let mut state = ChannelState::default();
        state.apply(&ChannelEvent {
            tick: 0,
            order: 0,
            channel: 0,
            kind: ChannelEventKind::Controller {
                controller: 7,
                value: 100,
            },
        });
        state.apply(&ChannelEvent {
            tick: 0,
            order: 1,
            channel: 0,
            kind: ChannelEventKind::PitchBend { lsb: 0, msb: 0x50 },
        });
        let mut out = Vec::new();
        state.emit_setup(0, &mut out);
        assert!(out.contains(&vec![0xb0, 7, 100]));
        assert!(out.contains(&vec![0xe0, 0, 0x50]));

        state.apply(&ChannelEvent {
            tick: 0,
            order: 2,
            channel: 0,
            kind: ChannelEventKind::Controller {
                controller: 121,
                value: 0,
            },
        });
        let mut out = Vec::new();
        state.emit_setup(0, &mut out);
        assert!(!out.contains(&vec![0xb0, 7, 100]));
        assert!(!out.contains(&vec![0xe0, 0, 0x50]));
    }
}
