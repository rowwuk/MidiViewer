//! Small JSON preferences file stored under the user's roaming app-data folder.

use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

const MAX_RECENT_FILES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowPrefs {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl WindowPrefs {
    pub fn is_sane(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width >= 900.0
            && self.height >= 600.0
            && self.width <= 16_384.0
            && self.height <= 16_384.0
            && self.x.abs() <= 32_768.0
            && self.y.abs() <= 32_768.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub follow: bool,
    pub always_on_top: bool,
    pub tracks_visible: bool,
    /// Octave label for MIDI note 60: 3, 4 (scientific default) or 5.
    pub middle_c: u8,
    pub recent_files: Vec<PathBuf>,
    pub window: Option<WindowPrefs>,
    pub maximized: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            follow: true,
            always_on_top: false,
            tracks_visible: true,
            middle_c: 4,
            recent_files: Vec::new(),
            window: None,
            maximized: false,
        }
    }
}

impl Config {
    pub fn sanitize(&mut self) {
        if !(3..=5).contains(&self.middle_c) {
            self.middle_c = 4;
        }
        if let Some(w) = &self.window {
            if !w.is_sane() {
                self.window = None;
            }
        }
        self.recent_files.retain(|p| p.exists());
        let mut deduped: Vec<PathBuf> = Vec::new();
        for path in self.recent_files.drain(..) {
            if !deduped.contains(&path) {
                deduped.push(path);
            }
        }
        deduped.truncate(MAX_RECENT_FILES);
        self.recent_files = deduped;
    }

    pub fn add_recent(&mut self, path: &Path) {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.recent_files.retain(|p| p != &absolute);
        self.recent_files.insert(0, absolute);
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    pub fn remove_recent(&mut self, path: &Path) {
        self.recent_files.retain(|p| p != path);
    }
}

pub struct ConfigStore {
    pub config: Config,
    path: Option<PathBuf>,
}

impl ConfigStore {
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self {
                config: Config::default(),
                path: None,
            };
        };
        let mut config = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Config>(&text).ok())
            .unwrap_or_default();
        config.sanitize();
        Self {
            config,
            path: Some(path),
        }
    }

    pub fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Some(parent) = path.parent() {
            if fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        let Ok(json) = serde_json::to_string_pretty(&self.config) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

fn config_path() -> Option<PathBuf> {
    ProjectDirs::from("", "", "MidiViewer").map(|dirs| dirs.config_dir().join("config.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_clamping_are_sensible() {
        let mut c = Config::default();
        assert!(c.follow);
        assert_eq!(c.middle_c, 4);
        c.middle_c = 99;
        c.window = Some(WindowPrefs {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        c.sanitize();
        assert_eq!(c.middle_c, 4);
        assert!(c.window.is_none());
    }

    #[test]
    fn recent_files_are_deduped_and_capped() {
        let mut c = Config::default();
        let dir = std::env::temp_dir().join(format!(
            "midiviewer-config-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths: Vec<PathBuf> = (0..12)
            .map(|i| {
                let p = dir.join(format!("{i}.mid"));
                fs::write(&p, b"x").unwrap();
                p
            })
            .collect();

        // Nonexistent entries are pruned and duplicates collapse.
        c.recent_files = vec![dir.join("nope.mid"), paths[1].clone(), paths[1].clone()];
        c.sanitize();
        assert_eq!(c.recent_files, vec![paths[1].clone()]);

        c.recent_files = paths.clone();
        c.sanitize();
        assert_eq!(c.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(c.recent_files[0], paths[0]);

        // Re-opening moves an entry to the front without duplicating it.
        c.add_recent(&paths[5]);
        assert_eq!(c.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(c.recent_files[0], paths[5]);
        assert_eq!(
            c.recent_files.iter().filter(|p| **p == paths[5]).count(),
            1
        );

        c.add_recent(&dir.join("missing.mid"));
        c.sanitize();
        assert!(c.recent_files.len() <= MAX_RECENT_FILES);
        assert!(!c.recent_files.contains(&dir.join("missing.mid")));

        c.remove_recent(&paths[5]);
        assert!(!c.recent_files.contains(&paths[5]));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_round_trips_through_json() {
        let mut c = Config::default();
        c.middle_c = 3;
        c.follow = false;
        c.always_on_top = true;
        c.tracks_visible = false;
        c.window = Some(WindowPrefs {
            x: 120.0,
            y: 80.0,
            width: 1400.0,
            height: 900.0,
        });
        let json = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.middle_c, 3);
        assert!(!back.follow);
        assert!(back.always_on_top);
        assert!(!back.tracks_visible);
        assert_eq!(back.window.unwrap().width, 1400.0);
    }
}
