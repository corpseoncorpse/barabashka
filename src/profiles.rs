//! %AppData%\Barabashka\profiles.json: named sets of things to start. Same layout as Deck's file,
//! which is copied over on first run.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
pub enum LaunchMode {
    /// Everything at once.
    #[default]
    Parallel,
    /// In list order, with the profile's step delay between items.
    Sequential,
    /// In list order, each item waits its own delay.
    Custom,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
pub enum Kind {
    #[default]
    Executable,
    Shortcut,
    Url,
    Folder,
    File,
    Command,
    /// The target is an AppUserModelID.
    StoreApp,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
pub enum WindowState {
    #[default]
    Normal,
    Minimized,
    Maximized,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
pub enum IfRunning {
    #[default]
    Activate,
    Skip,
    StartNew,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
    pub delay_ms: u32,
    pub window_state: WindowState,
    pub run_as_admin: bool,
    pub if_running: IfRunning,
    /// Exe name of the real application when the target is a launcher or updater.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process_name: Option<String>,
    pub enabled: bool,
    /// For a link: the Zen container to open it in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
}

impl Default for Item {
    fn default() -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            kind: Kind::Executable,
            target: String::new(),
            arguments: None,
            working_directory: None,
            delay_ms: 0,
            window_state: WindowState::Normal,
            run_as_admin: false,
            if_running: IfRunning::Activate,
            process_name: None,
            enabled: true,
            container: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub color: String,
    pub launch_mode: LaunchMode,
    pub step_delay_ms: u32,
    pub is_pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    pub items: Vec<Item>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            description: None,
            icon: None,
            color: "#55555C".to_owned(),
            launch_mode: LaunchMode::Parallel,
            step_delay_ms: 2000,
            is_pinned: false,
            hotkey: None,
            items: Vec::new(),
        }
    }
}

impl Profile {
    /// The enabled items in order, each with the wait before it starts.
    pub fn schedule(&self) -> Vec<(u32, &Item)> {
        self.items
            .iter()
            .filter(|i| i.enabled)
            .enumerate()
            .map(|(index, item)| {
                let wait = match self.launch_mode {
                    LaunchMode::Parallel => 0,
                    LaunchMode::Sequential if index == 0 => 0,
                    LaunchMode::Sequential => self.step_delay_ms,
                    LaunchMode::Custom => item.delay_ms,
                };
                (wait, item)
            })
            .collect()
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Document {
    pub schema_version: u32,
    pub profiles: Vec<Profile>,
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    format!("{nanos:016x}{:08x}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn file() -> Option<PathBuf> {
    paths::data("profiles.json")
}

/// The profiles. A missing file is taken from Deck; an unreadable one gives an error so that it is
/// never overwritten with nothing.
pub fn load() -> Result<Vec<Profile>, String> {
    let Some(path) = file() else { return Ok(Vec::new()) };
    match std::fs::read(&path) {
        Ok(bytes) => parse(&bytes).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let imported = std::env::var_os("APPDATA")
                .and_then(|d| std::fs::read(PathBuf::from(d).join("Deck").join("profiles.json")).ok())
                .and_then(|bytes| parse(&bytes).ok())
                .unwrap_or_default();
            if !imported.is_empty() {
                let _ = save(&imported);
            }
            Ok(imported)
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn parse(bytes: &[u8]) -> Result<Vec<Profile>, serde_json::Error> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    serde_json::from_slice::<Document>(bytes).map(|d| d.profiles)
}

pub fn save(profiles: &[Profile]) -> std::io::Result<()> {
    let Some(path) = file() else { return Ok(()) };
    let document = Document { schema_version: 1, profiles: profiles.to_vec() };
    paths::write_atomic(&path, &serde_json::to_vec_pretty(&document)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_deck_file_and_schedules_it() {
        let json = br##"{"schemaVersion":1,"profiles":[{"id":"1","name":"work","color":"#55555C",
            "launchMode":"Sequential","stepDelayMs":2000,"isPinned":false,"items":[
            {"id":"a","name":"Steam","kind":"Executable","target":"E:\\steam.exe","delayMs":0,"windowState":"Normal",
             "runAsAdmin":false,"ifRunning":"Activate","enabled":true},
            {"id":"b","name":"off","kind":"Url","target":"https://x","enabled":false},
            {"id":"c","name":"Claude","kind":"StoreApp","target":"Claude_x!Claude","delayMs":3000}]}]}"##;
        let profiles = parse(json).unwrap();
        let schedule = profiles[0].schedule();
        assert_eq!(schedule.iter().map(|(w, i)| (*w, i.name.as_str())).collect::<Vec<_>>(), [(0, "Steam"), (2000, "Claude")]);
        assert!(schedule[1].1.enabled);

        let custom = Profile { launch_mode: LaunchMode::Custom, ..profiles[0].clone() };
        assert_eq!(custom.schedule()[1].0, 3000);
    }

    #[test]
    fn ids_do_not_repeat() {
        assert_ne!(new_id(), new_id());
    }
}
