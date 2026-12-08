//! %AppData%\Barabashka\settings.json. Anything missing or unreadable falls back to the default.

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub alt_drag: bool,
    pub zones: bool,
    pub find_mouse: bool,
    /// Empty: no hotkey.
    pub palette_hotkey: String,
    pub top_hotkey: String,
    pub glass: Glass,
    /// Programs (file names) whose maximized windows also take the taskbar's strip.
    pub full_height: Vec<String>,
}

/// The look of the glass surfaces: like the taskbar (default), or acrylic, clear or dense.
#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Glass {
    #[default]
    Taskbar,
    Clear,
    Dense,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            alt_drag: true,
            zones: true,
            find_mouse: true,
            palette_hotkey: "Alt+Space".to_owned(),
            top_hotkey: "Ctrl+Win+T".to_owned(),
            glass: Glass::Taskbar,
            full_height: vec!["RobloxPlayerBeta.exe".to_owned()],
        }
    }
}

pub fn load() -> Settings {
    paths::data("settings.json")
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(settings: &Settings) {
    let Some(path) = paths::data("settings.json") else { return };
    if paths::unreadable::<Settings>(&path) {
        crate::tray::notify("Настройки не сохранены", "settings.json повреждён, поэтому не перезаписан");
        return;
    }
    if let Ok(json) = serde_json::to_vec_pretty(settings) {
        let _ = paths::write_atomic(&path, &json);
    }
}
