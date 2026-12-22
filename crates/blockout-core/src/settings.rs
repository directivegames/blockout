//! The user's settings, saved as JSON in [`crate::data_dir`]. The colour
//! theme, the UI size and the window's place are not here: dg-ui keeps
//! them, in `theme.json`, `zoom.json` and `window.json` beside this file.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

/// The app's own settings: add them here as fields. `#[serde(default)]`
/// lets a file from an older version, without a new field, still load.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The 3D view's share of the width beside the plan view, 0 to 1.
    pub split: f32,
    /// Show how fast the window draws.
    pub show_fps: bool,
    /// Show the map while playing.
    pub show_map: bool,
    /// Play with realistic light instead of the flat drawing look.
    pub realistic: bool,
    /// Draw the materials of a level, not the colours of roles.
    pub materials: bool,
    /// Show where the player went in the last few plays, after playing.
    pub show_trails: bool,
    /// Show the names of the tools under their pictures.
    pub tool_names: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            split: 0.5,
            show_fps: true,
            show_map: true,
            realistic: true,
            materials: true,
            show_trails: false,
            tool_names: true,
        }
    }
}

impl Settings {
    /// The default settings file.
    pub fn default_file() -> PathBuf {
        crate::data_dir().join("settings.json")
    }

    /// Reads `file`. A missing or damaged file gives the defaults: settings
    /// must never stop the app from starting.
    pub fn load(file: &Path) -> Self {
        std::fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Writes `file` through a temporary file and a rename, so a crash never
    /// leaves half a file.
    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("{}", dir.display()))?;
        }
        let json = serde_json::to_vec_pretty(self)?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, json).with_context(|| format!("{}", tmp.display()))?;
        std::fs::rename(&tmp, file).with_context(|| format!("{}", file.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_load_back_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested").join("settings.json");
        let settings = Settings {
            split: 0.3,
            show_fps: false,
            show_map: false,
            realistic: false,
            materials: false,
            show_trails: true,
            tool_names: false,
        };
        settings.save(&file).unwrap();
        assert_eq!(Settings::load(&file), settings);
    }

    #[test]
    fn a_missing_or_damaged_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        assert_eq!(Settings::load(&file), Settings::default());
        std::fs::write(&file, b"{ not json").unwrap();
        assert_eq!(Settings::load(&file), Settings::default());
    }
}
