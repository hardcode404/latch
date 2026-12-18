use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_LEFT_WIDTH: f32 = 252.0;
pub const MIN_LEFT_WIDTH: f32 = 210.0;
pub const MAX_LEFT_WIDTH: f32 = 440.0;

pub const DEFAULT_RIGHT_WIDTH: f32 = 390.0;
pub const MIN_RIGHT_WIDTH: f32 = 300.0;
pub const MAX_RIGHT_WIDTH: f32 = 760.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiLayoutPrefs {
    pub left_width: f32,
    pub right_width: f32,
    pub left_open: bool,
    pub right_open: bool,
}

impl Default for UiLayoutPrefs {
    fn default() -> Self {
        Self {
            left_width: DEFAULT_LEFT_WIDTH,
            right_width: DEFAULT_RIGHT_WIDTH,
            left_open: true,
            right_open: true,
        }
    }
}

impl UiLayoutPrefs {
    pub fn clamped(mut self) -> Self {
        self.left_width = self.left_width.clamp(MIN_LEFT_WIDTH, MAX_LEFT_WIDTH);
        self.right_width = self.right_width.clamp(MIN_RIGHT_WIDTH, MAX_RIGHT_WIDTH);
        self
    }

    fn path_in(latch_home: &Path) -> PathBuf {
        latch_home.join("ui-layout.json")
    }

    pub fn load(latch_home: &Path) -> Self {
        let p = Self::path_in(latch_home);
        fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
            .clamped()
    }

    #[allow(dead_code)]
    pub fn save(&self, latch_home: &Path) {
        let _ = fs::create_dir_all(latch_home);
        if let Ok(text) = serde_json::to_string_pretty(&self.clone().clamped()) {
            let _ = fs::write(Self::path_in(latch_home), text);
        }
    }
}
