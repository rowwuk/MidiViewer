//! Standard MIDI File loading and the read-only song model used by both the
//! piano roll and the playback scheduler.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use midly::{Format, MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};

pub const GS_DEVICE_NAME: &str = "Microsoft GS Wavetable Synth";

#[derive(Debug, Clone)]
pub struct LoadError {
    message: String,
}

impl LoadError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LoadError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Note {
    pub start_tick: u64,
    pub end_tick: u64,
    pub pitch: u8,
    pub velocity: u8,
    pub channel: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelEventKind {
    NoteOn { key: u8, vel: u8 },
    NoteOff { key: u8, vel: u8 },
    PolyAftertouch { key: u8, pressure: u8 },
    Controller { controller: u8, value: u8 },
    ProgramChange { program: u8 },
    ChannelAftertouch { pressure: u8 },
    PitchBend { lsb: u8, msb: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelEvent {
    pub tick: u64,
    pub order: u32,
    pub channel: u8,
    pub kind: ChannelEventKind,
}

impl ChannelEvent {
    /// Encode the event as a complete MIDI 1.0 channel message (status + data).
    pub fn encode(&self) -> Vec<u8> {
        let ch = self.channel & 0x0f;
        match self.kind {
            ChannelEventKind::NoteOff { key, vel } => vec![0x80 | ch, key & 0x7f, vel & 0x7f],
            ChannelEventKind::NoteOn { key, vel } => vec![0x90 | ch, key & 0x7f, vel & 0x7f],
            ChannelEventKind::PolyAftertouch { key, pressure } => {
                vec![0xa0 | ch, key & 0x7f, pressure & 0x7f]
            }
            ChannelEventKind::Controller { controller, value } => {
                vec![0xb0 | ch, controller & 0x7f, value & 0x7f]
            }
            ChannelEventKind::ProgramChange { program } => vec![0xc0 | ch, program & 0x7f],
            ChannelEventKind::ChannelAftertouch { pressure } => vec![0xd0 | ch, pressure & 0x7f],
            ChannelEventKind::PitchBend { lsb, msb } => {
                vec![0xe0 | ch, lsb & 0x7f, msb & 0x7f]
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct TempoPoint {
    pub tick: u64,
    pub micros_per_quarter: u32,
    pub seconds_at_tick: f64,
}

#[derive(Debug, Clone)]
pub struct TempoMap {
    ppq: u32,
    points: Vec<TempoPoint>,
}

impl TempoMap {
    fn new(ppq: u32, mut changes: Vec<(u64, u32)>) -> Self {
        changes.sort_by_key(|(tick, _)| *tick);
        let mut points = vec![TempoPoint {
            tick: 0,
            micros_per_quarter: 500_000,
            seconds_at_tick: 0.0,
        }];

        for (tick, us) in changes {
            let us = us.clamp(10_000, 100_000_000);
            let last = points.last_mut().expect("tempo map always starts at tick 0");
            if tick == last.tick {
                last.micros_per_quarter = us;
            } else {
                let seconds = last.seconds_at_tick
                    + (tick - last.tick) as f64 * last.micros_per_quarter as f64
                        / (ppq as f64 * 1_000_000.0);
                points.push(TempoPoint {
                    tick,
                    micros_per_quarter: us,
                    seconds_at_tick: seconds,
                });
            }
        }

        Self { ppq, points }
    }

    fn point_at_tick(&self, tick: f64) -> &TempoPoint {
        let idx = self
            .points
            .partition_point(|p| (p.tick as f64) <= tick)
            .saturating_sub(1);
        &self.points[idx]
    }

    pub fn tick_to_seconds(&self, tick: f64) -> f64 {
        let tick = tick.max(0.0);
        let p = self.point_at_tick(tick);
        p.seconds_at_tick
            + (tick - p.tick as f64) * p.micros_per_quarter as f64
                / (self.ppq as f64 * 1_000_000.0)
    }

    pub fn seconds_to_tick(&self, seconds: f64) -> f64 {
        let seconds = seconds.max(0.0);
        let idx = self
            .points
            .partition_point(|p| p.seconds_at_tick <= seconds)
            .saturating_sub(1);
        let p = &self.points[idx];
        p.tick as f64
            + (seconds - p.seconds_at_tick) * self.ppq as f64 * 1_000_000.0
                / p.micros_per_quarter as f64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeSigSection {
    /// Tick at which this section starts.
    pub start_tick: u64,
    pub numerator: u32,
    pub denominator: u32,
    /// Zero-based index of the first bar in this section.
    pub start_bar_index: u64,
}

impl TimeSigSection {
    pub fn beat_ticks(&self, ppq: u32) -> f64 {
        ppq as f64 * 4.0 / self.denominator.max(1) as f64
    }

    pub fn bar_ticks(&self, ppq: u32) -> f64 {
        self.beat_ticks(ppq) * self.numerator.max(1) as f64
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarBeat {
    pub bar: u64,
    /// One-based beat within the bar; fractional for positions between beats.
    pub beat: f64,
}

#[derive(Debug, Clone)]
pub struct TimeSignatureMap {
    ppq: u32,
    sections: Vec<TimeSigSection>,
}

impl TimeSignatureMap {
    fn new(ppq: u32, mut changes: Vec<(u64, u32, u32)>) -> Self {
        changes.sort_by_key(|(tick, _, _)| *tick);
        let mut merged: Vec<(u64, u32, u32)> = Vec::new();
        for (tick, num, den) in changes {
            let num = num.clamp(1, 64);
            let den = den.clamp(1, 64);
            if let Some(last) = merged.last_mut() {
                if last.0 == tick {
                    last.1 = num;
                    last.2 = den;
                    continue;
                }
            }
            merged.push((tick, num, den));
        }

        let mut sections = vec![TimeSigSection {
            start_tick: 0,
            numerator: 4,
            denominator: 4,
            start_bar_index: 0,
        }];

        for (tick, num, den) in merged {
            let last = sections.last_mut().expect("at least one section");
            if tick == 0 {
                last.numerator = num;
                last.denominator = den;
                continue;
            }
            // A signature change starts a new bar. For well-formed files the
            // distance is an exact number of bars; ceil keeps off-boundary
            // changes from overlapping bar numbers.
            let bars = ((tick - last.start_tick) as f64 / last.bar_ticks(ppq))
                .ceil()
                .max(1.0) as u64;
            let start_bar_index = last.start_bar_index + bars;
            sections.push(TimeSigSection {
                start_tick: tick,
                numerator: num,
                denominator: den,
                start_bar_index,
            });
        }

        Self { ppq, sections }
    }

    pub fn sections(&self) -> &[TimeSigSection] {
        &self.sections
    }

    pub fn section_index_at(&self, tick: f64) -> usize {
        self.sections
            .partition_point(|s| (s.start_tick as f64) <= tick.max(0.0))
            .saturating_sub(1)
    }

    pub fn section_at(&self, tick: f64) -> &TimeSigSection {
        &self.sections[self.section_index_at(tick)]
    }

    pub fn bar_beat(&self, tick: f64) -> BarBeat {
        let tick = tick.max(0.0);
        let section = self.section_at(tick);
        let bar_ticks = section.bar_ticks(self.ppq);
        let beat_ticks = section.beat_ticks(self.ppq);
        let delta = tick - section.start_tick as f64;
        let bar_offset = (delta / bar_ticks).floor().max(0.0) as u64;
        let within_bar = delta - bar_offset as f64 * bar_ticks;
        BarBeat {
            bar: section.start_bar_index + bar_offset + 1,
            beat: 1.0 + within_bar.max(0.0) / beat_ticks,
        }
    }

    pub fn time_signature_label(&self, tick: f64) -> String {
        let s = self.section_at(tick);
        format!("{}/{}", s.numerator, s.denominator)
    }
}

#[derive(Debug, Clone)]
pub struct Track {
    /// Zero-based index of the original SMF track chunk.
    pub index: usize,
    pub name: String,
    pub notes: Vec<Note>,
    /// Channel messages in original order, used by the playback scheduler.
    pub channel_events: Vec<ChannelEvent>,
    /// Program in effect on each note-bearing channel when its first note starts.
    pub programs: Vec<(u8, u8)>,
    /// Channels used by notes, sorted ascending (zero-based).
    pub channels: Vec<u8>,
    pub color_index: usize,
    pub max_note_len: u64,
    pub min_pitch: u8,
    pub max_pitch: u8,
}

impl Track {
    pub fn is_drums(&self) -> bool {
        !self.channels.is_empty() && self.channels.iter().all(|&c| c == 9)
    }

    pub fn instrument_summary(&self) -> String {
        if self.is_drums() {
            return "Drums".to_string();
        }

        let mut names: Vec<&str> = Vec::new();
        for (channel, program) in &self.programs {
            if *channel == 9 {
                continue;
            }
            let name = gm_program_name(*program);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if names.is_empty() {
            return "Acoustic Grand Piano".to_string();
        }
        if names.len() <= 2 {
            names.join(" / ")
        } else {
            format!("{} + {} more", names[0], names.len() - 1)
        }
    }

    pub fn channels_summary(&self) -> String {
        if self.channels.is_empty() {
            return String::new();
        }
        let mut parts: Vec<String> = self.channels.iter().map(|c| (c + 1).to_string()).collect();
        if self.is_drums() {
            parts.push("Drums".to_string());
        }
        format!("Ch {}", parts.join(", "))
    }

    /// First non-empty track name, or a useful fallback based on its sound.
    pub fn display_name(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        if self.is_drums() {
            "Drums".to_string()
        } else {
            self.instrument_summary()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Song {
    pub path: PathBuf,
    pub file_name: String,
    /// Sequence name from the MIDI header (track 0 name or file stem).
    #[allow(dead_code)]
    pub name: String,
    pub format: u8,
    pub ppq: u32,
    pub duration_ticks: u64,
    pub duration_secs: f64,
    pub tracks: Vec<Track>,
    pub total_notes: usize,
    pub tempo_map: TempoMap,
    pub time_sigs: TimeSignatureMap,
}

impl Song {
    pub fn visible_note_bounds(&self, visible: &[bool]) -> Option<(u64, u64, u8, u8)> {
        let mut found = false;
        let mut min_tick = u64::MAX;
        let mut max_tick = 0u64;
        let mut min_pitch = u8::MAX;
        let mut max_pitch = 0u8;
        for (idx, track) in self.tracks.iter().enumerate() {
            if !visible.get(idx).copied().unwrap_or(false) {
                continue;
            }
            for note in &track.notes {
                found = true;
                min_tick = min_tick.min(note.start_tick);
                max_tick = max_tick.max(note.end_tick);
                min_pitch = min_pitch.min(note.pitch);
                max_pitch = max_pitch.max(note.pitch);
            }
        }
        found.then_some((min_tick, max_tick, min_pitch, max_pitch))
    }
}

pub fn load_song(path: &Path) -> Result<Song, LoadError> {
    let bytes = fs::read(path)
        .map_err(|e| LoadError::new(format!("Couldn't read {}: {e}", path.display())))?;
    parse_song(&bytes, path)
}

pub fn parse_song(bytes: &[u8], path: &Path) -> Result<Song, LoadError> {
    if bytes.is_empty() {
        return Err(LoadError::new("This file is empty."));
    }

    let smf = Smf::parse(bytes).map_err(|e| {
        LoadError::new(format!(
            "This doesn't look like a valid Standard MIDI File ({e})."
        ))
    })?;

    let format = match smf.header.format {
        Format::SingleTrack => 0u8,
        Format::Parallel => 1u8,
        Format::Sequential => {
            return Err(LoadError::new(
                "MIDI format 2 (sequential patterns) isn't supported. Open a format 0 or 1 file.",
            ));
        }
    };

    let ppq = match smf.header.timing {
        Timing::Metrical(ppq) => (ppq.as_int() as u32).max(1),
        Timing::Timecode(..) => {
            return Err(LoadError::new(
                "This file uses SMPTE timecode timing, which isn't supported. Open a file with PPQ timing.",
            ));
        }
    };

    let mut raw_tempos: Vec<(u64, usize, u32, u32)> = Vec::new(); // tick, track, seq, us
    let mut raw_time_sigs: Vec<(u64, usize, u32, u32, u32)> = Vec::new();
    let mut raw_tracks = Vec::new();
    let mut sequence_name = String::new();
    let mut global_seq = 0u32;

    for (track_idx, events) in smf.tracks.iter().enumerate() {
        let mut tick = 0u64;
        let mut track_end_tick = 0u64;
        let mut track_name = String::new();
        let mut active: HashMap<(u8, u8), VecDeque<(u64, u8)>> = HashMap::new();
        let mut notes: Vec<Note> = Vec::new();
        let mut channel_events: Vec<ChannelEvent> = Vec::new();
        let mut event_order = 0u32;

        for event in events {
            tick += event.delta.as_int() as u64;
            global_seq = global_seq.wrapping_add(1);

            match event.kind {
                TrackEventKind::Midi { channel, message } => {
                    let ch = channel.as_int();
                    let kind = match message {
                        MidiMessage::NoteOff { key, vel } => ChannelEventKind::NoteOff {
                            key: key.as_int(),
                            vel: vel.as_int(),
                        },
                        MidiMessage::NoteOn { key, vel } => ChannelEventKind::NoteOn {
                            key: key.as_int(),
                            vel: vel.as_int(),
                        },
                        MidiMessage::Aftertouch { key, vel } => {
                            ChannelEventKind::PolyAftertouch {
                                key: key.as_int(),
                                pressure: vel.as_int(),
                            }
                        }
                        MidiMessage::Controller { controller, value } => {
                            ChannelEventKind::Controller {
                                controller: controller.as_int(),
                                value: value.as_int(),
                            }
                        }
                        MidiMessage::ProgramChange { program } => {
                            ChannelEventKind::ProgramChange {
                                program: program.as_int(),
                            }
                        }
                        MidiMessage::ChannelAftertouch { vel } => {
                            ChannelEventKind::ChannelAftertouch {
                                pressure: vel.as_int(),
                            }
                        }
                        MidiMessage::PitchBend { bend } => {
                            let raw = bend.0.as_int() as u16;
                            ChannelEventKind::PitchBend {
                                lsb: (raw & 0x7f) as u8,
                                msb: ((raw >> 7) & 0x7f) as u8,
                            }
                        }
                    };

                    channel_events.push(ChannelEvent {
                        tick,
                        order: event_order,
                        channel: ch,
                        kind,
                    });
                    event_order += 1;

                    let note_key = (ch, match kind {
                        ChannelEventKind::NoteOn { key, .. }
                        | ChannelEventKind::NoteOff { key, .. } => key,
                        _ => 0,
                    });
                    match kind {
                        ChannelEventKind::NoteOn { key: _, vel } if vel > 0 => {
                            active.entry(note_key).or_default().push_back((tick, vel));
                        }
                        ChannelEventKind::NoteOn { key, .. }
                        | ChannelEventKind::NoteOff { key, .. } => {
                            if let Some(queue) = active.get_mut(&(ch, key)) {
                                if let Some((start_tick, start_vel)) = queue.pop_front() {
                                    if tick > start_tick {
                                        notes.push(Note {
                                            start_tick,
                                            end_tick: tick,
                                            pitch: key,
                                            velocity: start_vel,
                                            channel: ch,
                                        });
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                TrackEventKind::Meta(meta) => match meta {
                    MetaMessage::TrackName(text) => {
                        let decoded = decode_text(text);
                        if track_name.is_empty() && !decoded.is_empty() {
                            track_name = decoded.clone();
                        }
                        if sequence_name.is_empty() && !decoded.is_empty() {
                            sequence_name = decoded;
                        }
                    }
                    MetaMessage::Tempo(us) => {
                        raw_tempos.push((
                            tick,
                            track_idx,
                            global_seq,
                            us.as_int().max(1),
                        ));
                    }
                    MetaMessage::TimeSignature(num, den_pow, _, _) => {
                        let denominator = 1u32
                            .checked_shl((den_pow as u32).min(6))
                            .unwrap_or(64);
                        raw_time_sigs.push((
                            tick,
                            track_idx,
                            global_seq,
                            num as u32,
                            denominator,
                        ));
                    }
                    _ => {}
                },
                TrackEventKind::SysEx(_) | TrackEventKind::Escape(_) => {}
            }
            track_end_tick = tick;
        }

        // Notes without a matching note-off ring until the end of their track.
        for ((channel, pitch), queue) in active {
            for (start_tick, velocity) in queue {
                let end_tick = track_end_tick.max(start_tick + 1);
                notes.push(Note {
                    start_tick,
                    end_tick,
                    pitch,
                    velocity,
                    channel,
                });
            }
        }
        notes.sort_by_key(|n| (n.start_tick, n.pitch, n.channel, n.velocity));

        // Program in effect on each channel when that channel's first note begins.
        let mut first_note_by_channel: HashMap<u8, u64> = HashMap::new();
        for note in &notes {
            first_note_by_channel
                .entry(note.channel)
                .and_modify(|t| *t = (*t).min(note.start_tick))
                .or_insert(note.start_tick);
        }
        let mut channels: Vec<u8> = first_note_by_channel.keys().copied().collect();
        channels.sort_unstable();
        let mut programs = Vec::new();
        for &channel in &channels {
            let first_tick = first_note_by_channel[&channel];
            let mut program = 0u8;
            for ev in &channel_events {
                if ev.tick > first_tick {
                    break;
                }
                if ev.channel == channel {
                    if let ChannelEventKind::ProgramChange { program: p } = ev.kind {
                        program = p;
                    }
                }
            }
            programs.push((channel, program));
        }

        let max_note_len = notes
            .iter()
            .map(|n| n.end_tick.saturating_sub(n.start_tick))
            .max()
            .unwrap_or(0);
        let min_pitch = notes.iter().map(|n| n.pitch).min().unwrap_or(0);
        let max_pitch = notes.iter().map(|n| n.pitch).max().unwrap_or(0);

        raw_tracks.push(RawTrack {
            index: track_idx,
            name: track_name,
            notes,
            channel_events,
            programs,
            channels,
            max_note_len,
            min_pitch,
            max_pitch,
        });
    }

    raw_tempos.sort_by_key(|(tick, track, seq, _)| (*tick, *track, *seq));
    let tempo_map = TempoMap::new(
        ppq,
        raw_tempos.into_iter().map(|(tick, _, _, us)| (tick, us)).collect(),
    );

    // For identical ticks, later events (higher track/sequence) win.
    raw_time_sigs.sort_by_key(|(tick, track, seq, _, _)| (*tick, *track, *seq));
    let time_sigs = TimeSignatureMap::new(
        ppq,
        raw_time_sigs
            .into_iter()
            .map(|(tick, _, _, num, den)| (tick, num, den))
            .collect(),
    );

    let mut tracks = Vec::new();
    for raw in raw_tracks {
        if raw.notes.is_empty() {
            continue;
        }
        let color_index = tracks.len();
        tracks.push(Track {
            index: raw.index,
            name: raw.name,
            notes: raw.notes,
            channel_events: raw.channel_events,
            programs: raw.programs,
            channels: raw.channels,
            color_index,
            max_note_len: raw.max_note_len,
            min_pitch: raw.min_pitch,
            max_pitch: raw.max_pitch,
        });
    }

    if tracks.is_empty() {
        return Err(LoadError::new(
            "No notes were found in this MIDI file. There is nothing to display.",
        ));
    }

    let duration_ticks = tracks
        .iter()
        .flat_map(|t| t.notes.iter())
        .map(|n| n.end_tick)
        .max()
        .unwrap_or(1)
        .max(1);
    let duration_secs = tempo_map.tick_to_seconds(duration_ticks as f64);
    let total_notes = tracks.iter().map(|t| t.notes.len()).sum();

    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled.mid".to_string());
    let name = if sequence_name.is_empty() {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_string())
    } else {
        sequence_name
    };

    Ok(Song {
        path: path.to_path_buf(),
        file_name,
        name,
        format,
        ppq,
        duration_ticks,
        duration_secs,
        tracks,
        total_notes,
        tempo_map,
        time_sigs,
    })
}

struct RawTrack {
    index: usize,
    name: String,
    notes: Vec<Note>,
    channel_events: Vec<ChannelEvent>,
    programs: Vec<(u8, u8)>,
    channels: Vec<u8>,
    max_note_len: u64,
    min_pitch: u8,
    max_pitch: u8,
}

/// MIDI text is nominally ASCII but many real files use the system code page.
/// Prefer UTF-8, then fall back to a Latin-1-style byte mapping so names remain
/// readable instead of being dropped.
fn decode_text(bytes: &[u8]) -> String {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    };
    text.replace('\0', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// Scientific pitch notation. `middle_c` is the octave label for MIDI note 60
/// (4 gives the conventional C4 = 60; some DAWs use C3 or C5).
pub fn note_name(pitch: u8, middle_c: u8) -> String {
    let pitch = pitch.min(127) as i32;
    let octave = pitch / 12 - 1 + (middle_c as i32 - 4);
    format!("{}{}", NOTE_NAMES[(pitch % 12) as usize], octave)
}

pub fn gm_program_name(program: u8) -> &'static str {
    GM_PROGRAMS[(program & 0x7f) as usize]
}

/// General MIDI percussion name for channel 10. Returns `None` outside the
/// standard GM kit range.
pub fn drum_name(pitch: u8) -> Option<&'static str> {
    const NAMES: [&str; 53] = [
        "Acoustic Bass Drum",
        "Bass Drum 1",
        "Side Stick",
        "Acoustic Snare",
        "Hand Clap",
        "Electric Snare",
        "Low Floor Tom",
        "Closed Hi-Hat",
        "High Floor Tom",
        "Pedal Hi-Hat",
        "Low Tom",
        "Open Hi-Hat",
        "Low-Mid Tom",
        "Hi-Mid Tom",
        "Crash Cymbal 1",
        "High Tom",
        "Ride Cymbal 1",
        "Chinese Cymbal",
        "Ride Bell",
        "Tambourine",
        "Splash Cymbal",
        "Cowbell",
        "Crash Cymbal 2",
        "Vibraslap",
        "Ride Cymbal 2",
        "Hi Bongo",
        "Low Bongo",
        "Mute Hi Conga",
        "Open Hi Conga",
        "Low Conga",
        "High Timbale",
        "Low Timbale",
        "High Agogo",
        "Low Agogo",
        "Cabasa",
        "Maracas",
        "Short Whistle",
        "Long Whistle",
        "Short Guiro",
        "Long Guiro",
        "Claves",
        "Hi Wood Block",
        "Low Wood Block",
        "Mute Cuica",
        "Open Cuica",
        "Mute Triangle",
        "Open Triangle",
        "Shaker",
        "Jingle Bell",
        "Belltree",
        "Castanets",
        "Mute Surdo",
        "Open Surdo",
    ];
    if (35..=87).contains(&pitch) {
        Some(NAMES[(pitch - 35) as usize])
    } else {
        None
    }
}

const GM_PROGRAMS: [&str; 128] = [
    "Acoustic Grand Piano",
    "Bright Acoustic Piano",
    "Electric Grand Piano",
    "Honky-tonk Piano",
    "Electric Piano 1",
    "Electric Piano 2",
    "Harpsichord",
    "Clavinet",
    "Celesta",
    "Glockenspiel",
    "Music Box",
    "Vibraphone",
    "Marimba",
    "Xylophone",
    "Tubular Bells",
    "Dulcimer",
    "Drawbar Organ",
    "Percussive Organ",
    "Rock Organ",
    "Church Organ",
    "Reed Organ",
    "Accordion",
    "Harmonica",
    "Tango Accordion",
    "Acoustic Guitar (nylon)",
    "Acoustic Guitar (steel)",
    "Electric Guitar (jazz)",
    "Electric Guitar (clean)",
    "Electric Guitar (muted)",
    "Overdriven Guitar",
    "Distortion Guitar",
    "Guitar Harmonics",
    "Acoustic Bass",
    "Electric Bass (finger)",
    "Electric Bass (pick)",
    "Fretless Bass",
    "Slap Bass 1",
    "Slap Bass 2",
    "Synth Bass 1",
    "Synth Bass 2",
    "Violin",
    "Viola",
    "Cello",
    "Contrabass",
    "Tremolo Strings",
    "Pizzicato Strings",
    "Orchestral Harp",
    "Timpani",
    "String Ensemble 1",
    "String Ensemble 2",
    "SynthStrings 1",
    "SynthStrings 2",
    "Choir Aahs",
    "Voice Oohs",
    "Synth Voice",
    "Orchestra Hit",
    "Trumpet",
    "Trombone",
    "Tuba",
    "Muted Trumpet",
    "French Horn",
    "Brass Section",
    "SynthBrass 1",
    "SynthBrass 2",
    "Soprano Sax",
    "Alto Sax",
    "Tenor Sax",
    "Baritone Sax",
    "Oboe",
    "English Horn",
    "Bassoon",
    "Clarinet",
    "Piccolo",
    "Flute",
    "Recorder",
    "Pan Flute",
    "Blown Bottle",
    "Shakuhachi",
    "Whistle",
    "Ocarina",
    "Lead 1 (square)",
    "Lead 2 (sawtooth)",
    "Lead 3 (calliope)",
    "Lead 4 (chiff)",
    "Lead 5 (charang)",
    "Lead 6 (voice)",
    "Lead 7 (fifths)",
    "Lead 8 (bass + lead)",
    "Pad 1 (new age)",
    "Pad 2 (warm)",
    "Pad 3 (polysynth)",
    "Pad 4 (choir)",
    "Pad 5 (bowed)",
    "Pad 6 (metallic)",
    "Pad 7 (halo)",
    "Pad 8 (sweep)",
    "FX 1 (rain)",
    "FX 2 (soundtrack)",
    "FX 3 (crystal)",
    "FX 4 (atmosphere)",
    "FX 5 (brightness)",
    "FX 6 (goblins)",
    "FX 7 (echoes)",
    "FX 8 (sci-fi)",
    "Sitar",
    "Banjo",
    "Shamisen",
    "Koto",
    "Kalimba",
    "Bag pipe",
    "Fiddle",
    "Shanai",
    "Tinkle Bell",
    "Agogo",
    "Steel Drums",
    "Woodblock",
    "Taiko Drum",
    "Melodic Tom",
    "Synth Drum",
    "Reverse Cymbal",
    "Guitar Fret Noise",
    "Breath Noise",
    "Seashore",
    "Bird Tweet",
    "Telephone Ring",
    "Helicopter",
    "Applause",
    "Gunshot",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn vlq(mut value: u32, out: &mut Vec<u8>) {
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
        for (j, b) in buf[i..].iter().enumerate() {
            out.push(if j + i == 3 { *b } else { *b | 0x80 });
        }
    }

    /// Build a MIDI file from raw track event streams (without the chunk header).
    fn build_midi(format: u16, ppq: u16, tracks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"MThd");
        out.extend_from_slice(&6u32.to_be_bytes());
        out.extend_from_slice(&format.to_be_bytes());
        out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
        out.extend_from_slice(&(ppq | 0).to_be_bytes());
        for track in tracks {
            out.extend_from_slice(b"MTrk");
            out.extend_from_slice(&(track.len() as u32).to_be_bytes());
            out.extend_from_slice(track);
        }
        out
    }

    fn ev(delta: u32, bytes: &[u8], out: &mut Vec<u8>) {
        vlq(delta, out);
        out.extend_from_slice(bytes);
    }

    fn meta(delta: u32, kind: u8, data: &[u8], out: &mut Vec<u8>) {
        vlq(delta, out);
        out.push(0xff);
        out.push(kind);
        vlq(data.len() as u32, out);
        out.extend_from_slice(data);
    }

    fn tempo_track() -> Vec<u8> {
        let mut t = Vec::new();
        meta(0, 0x03, b"Conductor", &mut t);
        meta(0, 0x58, &[3, 2, 24, 8], &mut t); // 3/4
        meta(0, 0x51, &[0x07, 0xa1, 0x20], &mut t); // 500000 us
        meta(480, 0x51, &[0x0f, 0x42, 0x40], &mut t); // 1,000,000 us
        meta(960, 0x58, &[4, 2, 24, 8], &mut t); // 4/4 at tick 1440
        meta(0, 0x2f, &[], &mut t);
        t
    }

    #[test]
    fn running_status_and_fifo_overlap_are_understood() {
        let mut t = Vec::new();
        meta(0, 0x03, b"Piano", &mut t);
        ev(0, &[0x90, 60, 100], &mut t);
        ev(0, &[0x90, 64, 90], &mut t);
        ev(100, &[60, 90], &mut t); // running status, second note-on at same key
        ev(100, &[64, 80], &mut t);
        ev(100, &[60, 0], &mut t); // note-off (velocity zero) oldest 60 at 300
        ev(100, &[60, 0], &mut t); // oldest 64 at 400
        ev(100, &[64, 0], &mut t); // second 60 at 500
        ev(100, &[60, 0], &mut t); // second 64 at 600
        ev(0, &[0x80, 60, 0], &mut t);
        meta(0, 0x2f, &[], &mut t);
        let bytes = build_midi(0, 480, &[t]);
        let song = parse_song(&bytes, Path::new("running.mid")).unwrap();

        assert_eq!(song.tracks.len(), 1);
        let notes: Vec<(u64, u64, u8)> = song.tracks[0]
            .notes
            .iter()
            .map(|n| (n.start_tick, n.end_tick, n.pitch))
            .collect();
        assert_eq!(
            notes,
            vec![(0, 300, 60), (0, 500, 64), (100, 400, 60), (200, 600, 64)]
        );
        assert_eq!(song.format, 0);
        assert_eq!(song.duration_ticks, 600);
        assert_eq!(song.tracks[0].display_name(), "Piano");
    }

    #[test]
    fn unclosed_notes_end_at_track_end_and_names_fall_back() {
        let mut t = Vec::new();
        ev(0, &[0xc0, 40], &mut t); // Violin
        ev(0, &[0x90, 67, 70], &mut t);
        meta(960, 0x2f, &[], &mut t);
        let bytes = build_midi(0, 480, &[t]);
        let song = parse_song(&bytes, Path::new("open.mid")).unwrap();
        let note = song.tracks[0].notes[0];
        assert_eq!((note.start_tick, note.end_tick, note.pitch), (0, 960, 67));
        assert_eq!(song.tracks[0].display_name(), "Violin");
        assert_eq!(song.tracks[0].instrument_summary(), "Violin");
    }

    #[test]
    fn tempo_and_time_signature_maps_follow_changes() {
        let mut lead = Vec::new();
        ev(0, &[0x90, 60, 100], &mut lead);
        ev(2880, &[0x80, 60, 0], &mut lead);
        meta(0, 0x2f, &[], &mut lead);
        let bytes = build_midi(1, 480, &[tempo_track(), lead]);
        let song = parse_song(&bytes, Path::new("map.mid")).unwrap();

        assert_eq!(song.tracks.len(), 1); // conductor is not a note track
        assert!((song.tempo_map.tick_to_seconds(480.0) - 0.5).abs() < 1e-9);
        assert!((song.tempo_map.tick_to_seconds(1440.0) - 2.5).abs() < 1e-9);
        assert!((song.tempo_map.tick_to_seconds(1920.0) - 3.5).abs() < 1e-9);
        assert!((song.tempo_map.seconds_to_tick(3.5) - 1920.0).abs() < 1e-6);

        // One 3/4 bar lasts 1440 ticks; 4/4 then starts at bar 2.
        assert_eq!(song.time_sigs.bar_beat(0.0), BarBeat { bar: 1, beat: 1.0 });
        assert_eq!(song.time_sigs.bar_beat(960.0), BarBeat { bar: 1, beat: 3.0 });
        assert_eq!(song.time_sigs.bar_beat(1440.0), BarBeat { bar: 2, beat: 1.0 });
        assert_eq!(song.time_sigs.bar_beat(2640.0), BarBeat { bar: 2, beat: 3.5 });
        assert_eq!(song.time_sigs.section_at(1440.0).numerator, 4);
        assert_eq!(song.time_sigs.section_at(1439.0).numerator, 3);
        assert_eq!(song.time_sigs.sections().len(), 2);
        assert_eq!(song.time_sigs.sections()[1].start_bar_index, 1);
    }

    #[test]
    fn drum_tracks_use_program_independent_label() {
        let mut t = Vec::new();
        ev(0, &[0xc9, 24], &mut t); // program on channel 10 is irrelevant
        ev(0, &[0x99, 36, 100], &mut t);
        ev(240, &[0x89, 36, 0], &mut t);
        meta(0, 0x2f, &[], &mut t);
        let bytes = build_midi(0, 480, &[t]);
        let song = parse_song(&bytes, Path::new("drums.mid")).unwrap();
        let track = &song.tracks[0];
        assert!(track.is_drums());
        assert_eq!(track.instrument_summary(), "Drums");
        assert_eq!(track.channels_summary(), "Ch 10, Drums");
        assert_eq!(drum_name(36), Some("Bass Drum 1"));
    }

    #[test]
    fn unusable_files_produce_clear_errors() {
        assert!(parse_song(&[], Path::new("empty.mid")).is_err());
        assert!(
            parse_song(b"not a midi file at all", Path::new("bad.mid"))
                .unwrap_err()
                .to_string()
                .contains("valid Standard MIDI File")
        );

        let no_notes = build_midi(0, 480, &[{
            let mut t = Vec::new();
            meta(0, 0x2f, &[], &mut t);
            t
        }]);
        assert!(
            parse_song(&no_notes, Path::new("none.mid"))
                .unwrap_err()
                .to_string()
                .contains("No notes")
        );

        let format2 = build_midi(2, 480, &[Vec::new()]);
        assert!(
            parse_song(&format2, Path::new("fmt2.mid"))
                .unwrap_err()
                .to_string()
                .contains("format 2")
        );

        let mut smpte = build_midi(0, 480, &[]);
        smpte[12] = 0xe7;
        smpte[13] = 0x28;
        assert!(
            parse_song(&smpte, Path::new("smpte.mid"))
                .unwrap_err()
                .to_string()
                .contains("SMPTE")
        );
    }

    #[test]
    fn note_names_follow_middle_c_preference() {
        assert_eq!(note_name(60, 4), "C4");
        assert_eq!(note_name(60, 3), "C3");
        assert_eq!(note_name(60, 5), "C5");
        assert_eq!(note_name(61, 4), "C#4");
        assert_eq!(note_name(21, 4), "A0");
        assert_eq!(note_name(108, 4), "C8");
    }

    #[test]
    fn parses_workspace_reference_files_when_present() {
        let a_path = Path::new("a.mid");
        if a_path.exists() {
            let song = load_song(a_path).unwrap();
            assert_eq!(song.format, 1);
            assert_eq!(song.ppq, 480);
            assert_eq!(song.tracks.len(), 1);
            assert_eq!(song.total_notes, 24);
            assert_eq!(song.tracks[0].display_name(), "HALion Sonic SE 01");
        }

        let full_path = Path::new("omiwa_legend.mid");
        if full_path.exists() {
            let song = load_song(full_path).unwrap();
            assert_eq!(song.format, 1);
            assert_eq!(song.ppq, 120);
            assert_eq!(song.tracks.len(), 11);
            assert_eq!(song.total_notes, 17_237);
            assert!(song.tracks.iter().any(|t| t.is_drums()));
            assert!(song.time_sigs.sections().len() > 5);
            assert!(song.duration_secs > 200.0);
            // Every track boundary in this file lands on a whole bar.
            for section in song.time_sigs.sections() {
                assert_eq!(section.start_tick % 120, 0);
            }
        }
    }
}
