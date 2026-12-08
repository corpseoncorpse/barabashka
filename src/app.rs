//! Putting the settings into effect and acting on global hotkeys. Runs on the main thread.

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY;

use crate::hotkey::{self, Hotkey};
use crate::{drag, findmouse, launch, palette, prefs, profiles, settings, stretch, topmost, tray, zones};

// Ids 1 and 2 belong to the zones.
const HOTKEY_PALETTE: i32 = 3;
pub const HOTKEY_TOP: i32 = 4;
const HOTKEY_PROFILE: i32 = 100;

thread_local! {
    static MAIN: Cell<usize> = const { Cell::new(0) };
    /// Ids of the profiles with a hotkey, in the order of their hotkey ids.
    static PROFILE_KEYS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Combinations another program holds, caught by the keyboard hook instead; for the settings window.
    static TAKEN_OVER: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn main_window() -> HWND {
    MAIN.get() as HWND
}

pub fn start(main: HWND) {
    MAIN.set(main as usize);
    drag::start(main);
    apply();
}

/// Re-reads settings and profiles; called after any change.
pub fn apply() {
    let main = main_window();
    let settings = settings::load();
    drag::configure(settings.alt_drag, settings.find_mouse);
    if !settings.find_mouse {
        findmouse::hide();
    }
    zones::configure(main, &settings);
    stretch::configure(&settings.full_height);
    register(main, &settings);
}

fn register(main: HWND, settings: &settings::Settings) {
    release_hotkeys();
    let mut caught = Vec::new();
    let mut take = |text: &str, id: i32| {
        if let Some(hotkey) = Hotkey::parse(text)
            && !hotkey.register(main, id)
        {
            caught.push((hotkey.modifiers, hotkey.key, id));
        }
    };
    take(&settings.palette_hotkey, HOTKEY_PALETTE);
    take(&settings.top_hotkey, HOTKEY_TOP);

    let mut ids = Vec::new();
    match profiles::load() {
        Ok(list) => {
            for profile in list {
                if let Some(text) = &profile.hotkey {
                    take(text, HOTKEY_PROFILE + ids.len() as i32);
                    ids.push(profile.id);
                }
            }
        }
        Err(error) => tray::notify("Профили не читаются", &error),
    }
    PROFILE_KEYS.set(ids);
    let texts = caught.iter().map(|&(modifiers, key, _)| Hotkey { modifiers, key }.text()).collect();
    TAKEN_OVER.set(texts);
    drag::take_over(caught);
}

/// Frees the combinations, e.g. while a new one is being typed.
pub fn release_hotkeys() {
    let main = main_window();
    hotkey::unregister(main, HOTKEY_PALETTE);
    hotkey::unregister(main, HOTKEY_TOP);
    for index in 0..PROFILE_KEYS.with_borrow(Vec::len) {
        hotkey::unregister(main, HOTKEY_PROFILE + index as i32);
    }
    drag::take_over(Vec::new());
}

/// Combinations another program holds, which Barabashka catches before it.
pub fn taken_over_hotkeys() -> Vec<String> {
    TAKEN_OVER.with_borrow(Clone::clone)
}

pub fn open_settings() {
    prefs::open();
}

pub fn edit_profile(id: &str) {
    prefs::open_profile(id);
}

pub fn run_profile(id: &str) {
    // By id, or by name for the command line.
    if let Ok(list) = profiles::load()
        && let Some(profile) = list.iter().find(|p| p.id == id).or_else(|| list.iter().find(|p| p.name == id)).cloned()
    {
        launch::profile(profile);
    }
}

/// True when handled.
pub fn handle_message(msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    if msg != WM_HOTKEY {
        return false;
    }
    if lparam == drag::TAKEN_OVER {
        // The key was swallowed, so Alt or Win alone would seem released: no menu bar, no Start.
        drag::suppress_menu();
    }
    let id = wparam as i32;
    match id {
        HOTKEY_PALETTE => palette::toggle(),
        HOTKEY_TOP => topmost::toggle_active(),
        _ if id >= HOTKEY_PROFILE => {
            if let Some(profile) = PROFILE_KEYS.with_borrow(|ids| ids.get((id - HOTKEY_PROFILE) as usize).cloned()) {
                run_profile(&profile);
            }
        }
        _ => return false,
    }
    true
}
