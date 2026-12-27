//! App preferences, saved as JSON in the OS config dir
//! (`<config>/hoodedlay/settings.json`). Run history lives in its own
//! database (`runs::db`); this file is for how the app looks and behaves.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};

use serde::{Deserialize, Serialize};

use crate::theme::ThemeSettings;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub theme: ThemeSettings,
    #[serde(default)]
    pub overlay: OverlaySettings,
}

/// The in-game overlay: hotkeys and where its panels sit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlaySettings {
    /// On Linux, changing this needs a restart: the overlay runs the whole
    /// app under X11 (XWayland).
    pub enabled: bool,
    /// Hotkeys in `global-hotkey` syntax, e.g. `Ctrl+D`. Empty = unbound.
    pub price_check_key: String,
    pub runs_key: String,
    pub hide_key: String,
    pub edit_key: String,
    /// Screen area the overlay covers, in physical pixels: `[x, y, w, h]`.
    /// `None` covers the monitor the app window is on, from its top left.
    pub area: Option<[i32; 4]>,
    /// Panel positions inside the overlay, in points.
    pub price_pos: Option<[f32; 2]>,
    pub runs_pos: Option<[f32; 2]>,
    /// Panel sizes (inside, in points), set in edit mode.
    pub price_size: Option<[f32; 2]>,
    pub runs_size: Option<[f32; 2]>,
    /// Show the run timer whenever a session is live.
    pub runs_visible: bool,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            price_check_key: "Ctrl+D".into(),
            runs_key: "Ctrl+Shift+R".into(),
            hide_key: "Ctrl+Shift+H".into(),
            edit_key: "Ctrl+Shift+E".into(),
            area: None,
            price_pos: None,
            runs_pos: None,
            price_size: None,
            runs_size: None,
            runs_visible: false,
        }
    }
}

pub fn settings_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "hoodedlay").map(|d| d.config_dir().join("settings.json"))
}

impl AppSettings {
    /// A missing file gives the defaults. A broken one does too, and the
    /// error is returned for display; it's only overwritten once the user
    /// changes something.
    pub fn load(path: Option<&Path>) -> (Self, Option<String>) {
        let Some(path) = path else {
            return (Self::default(), None);
        };
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(s) => (s, None),
                Err(e) => (Self::default(), Some(format!("couldn't read {}: {e}", path.display()))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Self::default(), None),
            Err(e) => (Self::default(), Some(format!("couldn't read {}: {e}", path.display()))),
        }
    }
}

/// Writes the newest settings it's given, off the UI thread.
pub struct Saver {
    tx: Sender<AppSettings>,
    worker: std::thread::JoinHandle<()>,
}

impl Saver {
    pub fn queue(&self, settings: AppSettings) {
        let _ = self.tx.send(settings);
    }

    /// Shutdown only. Drain pending writes before returning to the OS.
    pub fn finish(self) {
        drop(self.tx);
        if self.worker.join().is_err() {
            eprintln!("hoodedlay: settings saver stopped unexpectedly");
        }
    }
}

pub fn spawn_saver(path: PathBuf) -> Saver {
    let (tx, rx) = mpsc::channel::<AppSettings>();
    let worker = std::thread::spawn(move || {
        while let Ok(mut s) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                s = newer;
            }
            if let Err(e) = write_atomic(&path, &s) {
                eprintln!("hoodedlay: couldn't save {}: {e}", path.display());
            }
        }
    });
    Saver { tx, worker }
}

fn write_atomic(path: &Path, s: &AppSettings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    // Separate temporary files for concurrent app instances.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{n}.tmp", std::process::id()));
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::BaseTheme;

    #[test]
    fn shutdown_preserves_unedited_invalid_file_and_flushes_latest_change() {
        let dir = std::env::temp_dir().join(format!("hoodedlay-saver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "invalid").unwrap();
        spawn_saver(path.clone()).finish();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "invalid");

        let saver = spawn_saver(path.clone());
        let mut settings = AppSettings::default();
        for n in 0..100 {
            settings.overlay.runs_pos = Some([n as f32, 10.0]);
            saver.queue(settings.clone());
        }
        saver.finish();
        assert_eq!(AppSettings::load(Some(&path)), (settings, None));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn round_trips_and_tolerates_missing_file() {
        let dir = std::env::temp_dir().join(format!("hoodedlay-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        assert_eq!(AppSettings::load(Some(&path)), (AppSettings::default(), None));

        let mut s = AppSettings::default();
        s.theme.base = BaseTheme::Ember;
        write_atomic(&path, &s).unwrap();
        assert_eq!(AppSettings::load(Some(&path)).0, s);

        std::fs::write(&path, "{ not json").unwrap();
        let (loaded, err) = AppSettings::load(Some(&path));
        assert_eq!(loaded, AppSettings::default());
        assert!(err.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
