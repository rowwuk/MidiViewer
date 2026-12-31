# MidiViewer

A focused, read-only desktop piano-roll viewer for reference MIDI files, meant to sit on a
second screen next to a DAW. Open a `.mid` / `.midi` file, look at it, and optionally preview
it quietly through the built-in **Microsoft GS Wavetable Synth** without touching ASIO, audio
interfaces or MIDI controllers.

Built with Rust and `eframe`/`egui` (custom-drawn, dark UI). Windows only (playback uses WinMM
via `midir`).

<p align="center">
  <img src="screenshot.png">
</p>

## Using MidiViewer

Download the latest `MidiViewer.exe` from the [Releases page](https://github.com/rowwuk/MidiViewer/releases/latest).

Launch `MidiViewer.exe` directly to open an empty window with your recent files, or pass a MIDI file as the first argument:

```powershell
.\MidiViewer.exe
.\MidiViewer.exe th08_18.mid
```

Once open, you can load files via **Open**, `Ctrl+O`, drag-and-drop onto the window, or the recent-files list on the empty screen. Files are opened read-only and never modified.

## Controls

| Input | Action |
| --- | --- |
| Middle-mouse drag (anywhere over roll, ruler or keyboard) | Pan freely in time and pitch |
| Wheel | Scroll pitches up and down |
| `Shift` + wheel | Scroll through time |
| `Ctrl` + wheel | Zoom time around the pointer |
| `Alt` + wheel | Change row height at the pointer |
| Left-drag in the note area | Pan the view (same as middle-drag) |
| Click / drag on the ruler | Seek (pauses playback if it was running) |
| `Space` | Play / pause the currently visible tracks |
| **Stop** button | Silence the synth and return the playhead to the start |
| **Follow** | Keep the playhead in view while playing; any manual pan or zoom switches it off |
| **Fit** / `F` | Fit all notes of the visible tracks into the view |
| Track chips | Eye = show/hide, `S` = solo (click again to leave solo) |
| **All** / **None** in the track panel | Show all / hide all tracks |
| Overview strip | Click or drag to centre the roll on that point (turns Follow off) |
| **Tracks** button | Show or hide the track panel |
| Pin button | Toggle always-on-top |
| Fullscreen button / `F11` | Toggle fullscreen |
| `Ctrl+O` | Open a MIDI file |
| `?` button / `Esc` | Open the controls card / close it |

Hovering a note shows its track, instrument, pitch (using the configured middle-C naming),
velocity, channel, start bar/beat and time range in the status bar. The help card lets you
label MIDI note 60 as C3, C4 (scientific pitch, default) or C5; the keyboard and all note
names follow that choice.

## Playback

- Only the exact output port `Microsoft GS Wavetable Synth` is ever opened. Other ports
  (MIDI controllers, MIDI mapper, loopback ports) are ignored, and no ASIO or exclusive-mode
  audio API is used anywhere.
- The port is open only while notes are being played. Stop, pause, seeking, track changes,
  opening another file and exiting all send All Sound Off, Reset All Controllers, All Notes
  Off, and Sustain/Sostenuto Off on all 16 channels before releasing it.
- Only the tracks currently shown (taking solo into account) are played. Changing visibility
  or solo while playing pauses at the current position and says so in a toast.
- Starting from the middle of a song rebuilds programs, bank selects, controllers, pitch bend
  and channel pressure from the events before the start point; notes that began earlier are
  not retriggered.
- Play is disabled (with a tooltip) when the song has no visible tracks or when the GS synth
  is unavailable; availability is re-checked every few seconds.
- Deliberately out of scope for v1: loop, playback speed, metronome, volume control, device
  selection, installer and file associations.

## Files and settings

- Parses Standard MIDI Files format 0 and 1. Format 2 and SMPTE time division are rejected
  with a clear message; files without notes are rejected.
- Note-bearing tracks are listed with their SMF track number, name, GM instrument(s) (channel
  10 shown as Drums) and channels. Empty/conductor tracks are hidden from the list but their
  tempo, time-signature and channel events are still used.
- Tempo and time-signature changes are merged from all tracks; each time-signature change
  starts a new bar. Song length is the end of the last note.
- Files are opened read-only and never modified.
- Settings are stored in `%APPDATA%\MidiViewer\config\config.json`: Follow, always-on-top,
  track panel visibility, middle-C label, recent files, window position/size and maximized
  state. Window geometry is saved on exit and restored on the next launch.

## Building

```powershell
# run directly from the workspace
cargo run

# or build the executable (target\release\MidiViewer.exe)
cargo build --release
.\target\release\MidiViewer.exe            # opens empty with recent files
.\target\release\MidiViewer.exe seraphic_chicken.mid
```

The first positional argument is opened on start. Files can also be opened with **Open**,
`Ctrl+O`, drag-and-drop onto the window, or from the recent-files list on the empty screen.

Requirements: Windows 10/11 and a Rust toolchain with Cargo (edition 2024, so Rust 1.85 or
newer). `Microsoft GS Wavetable Synth` is present on most Windows installations; if it is
missing, the viewer still works and only playback is disabled.

Tests: `cargo test`

## Project layout

| File | Purpose |
| --- | --- |
| `src/main.rs` | Entry point, window options from config, generated app icon |
| `src/app.rs` | Application state, toolbar, tracks panel, overlays, shortcuts, persistence |
| `src/piano_roll.rs` | Roll widget: grid, ruler, keyboard, notes, hover and navigation |
| `src/overview.rs` | Whole-song overview strip with per-track density |
| `src/widgets.rs` | Custom-painted buttons, icons, chips and small helpers |
| `src/midi.rs` | SMF parser, song model, tempo/time-signature maps, GM names |
| `src/playback.rs` | GS-only port selection, playback plan builder, WinMM playback thread |
| `src/theme.rs` | Palette, runtime fonts and egui style |
| `src/config.rs` | Config file load/save and sanitising |
