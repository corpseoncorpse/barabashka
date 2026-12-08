//! A key combination such as "Ctrl+Alt+1": parsing, formatting and global registration.
//! The text form is the one Deck stores, so profiles carry their hotkeys over.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hotkey {
    /// MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN.
    pub modifiers: u32,
    pub key: u16,
}

const MODIFIERS: [(&str, u32); 4] = [("Ctrl", MOD_CONTROL), ("Alt", MOD_ALT), ("Shift", MOD_SHIFT), ("Win", MOD_WIN)];

const NAMED: [(&str, u16); 32] = [
    ("Space", 0x20),
    ("Enter", 0x0D),
    ("Tab", 0x09),
    ("Backspace", 0x08),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("NumMul", 0x6A),
    ("NumAdd", 0x6B),
    ("NumSub", 0x6D),
    ("NumDiv", 0x6F),
    (";", 0xBA),
    ("=", 0xBB),
    (",", 0xBC),
    ("-", 0xBD),
    (".", 0xBE),
    ("/", 0xBF),
    ("`", 0xC0),
    ("[", 0xDB),
    ("\\", 0xDC),
    ("]", 0xDD),
    ("'", 0xDE),
    ("Pause", 0x13),
    ("PrintScreen", 0x2C),
    ("Esc", 0x1B),
];

pub fn key_name(key: u16) -> Option<String> {
    match key {
        0x30..=0x39 | 0x41..=0x5A => Some((key as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num{}", key - 0x60)),
        0x70..=0x87 => Some(format!("F{}", key - 0x6F)),
        _ => NAMED.iter().find(|(_, k)| *k == key).map(|(n, _)| (*n).to_owned()),
    }
}

fn key_by_name(name: &str) -> Option<u16> {
    let alias = match name.to_ascii_lowercase().as_str() {
        "del" => "delete",
        "return" => "enter",
        "pgup" => "pageup",
        "pgdn" => "pagedown",
        "ins" => "insert",
        "escape" => "esc",
        other => return (0x08..=0xFEu16).find(|&k| key_name(k).is_some_and(|n| n.eq_ignore_ascii_case(other))),
    };
    key_by_name(alias)
}

impl Hotkey {
    /// A usable global hotkey has Ctrl, Alt or Win (Shift alone would steal typing); function keys
    /// type nothing, so they may do with Shift, and F13–F24 with nothing at all.
    pub fn is_valid(self) -> bool {
        let strong = self.modifiers & (MOD_CONTROL | MOD_ALT | MOD_WIN) != 0;
        let function = (0x70..=0x87).contains(&self.key);
        key_name(self.key).is_some() && (strong || (function && (self.modifiers != 0 || self.key >= 0x7C)))
    }

    pub fn parse(text: &str) -> Option<Hotkey> {
        let mut modifiers = 0;
        let mut key = None;
        for part in text.split('+') {
            let part = part.trim();
            let modifier = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => MOD_CONTROL,
                "alt" => MOD_ALT,
                "shift" => MOD_SHIFT,
                "win" | "windows" => MOD_WIN,
                _ => 0,
            };
            if modifier != 0 {
                if key.is_some() || modifiers & modifier != 0 {
                    return None; // modifiers come first, each once
                }
                modifiers |= modifier;
            } else if key.is_none() {
                key = Some(key_by_name(part)?);
            } else {
                return None;
            }
        }
        let hotkey = Hotkey { modifiers, key: key? };
        hotkey.is_valid().then_some(hotkey)
    }

    pub fn text(self) -> String {
        let mut parts: Vec<String> =
            MODIFIERS.iter().filter(|(_, m)| self.modifiers & m != 0).map(|(n, _)| (*n).to_owned()).collect();
        parts.push(key_name(self.key).unwrap_or_else(|| format!("0x{:02X}", self.key)));
        parts.join("+")
    }

    /// False when another program already holds the combination.
    pub fn register(self, window: HWND, id: i32) -> bool {
        // SAFETY: registering for a window of this thread.
        unsafe { RegisterHotKey(window, id, self.modifiers | MOD_NOREPEAT, u32::from(self.key)) != 0 }
    }
}

pub fn unregister(window: HWND, id: i32) {
    // SAFETY: unknown ids just fail.
    unsafe { UnregisterHotKey(window, id) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_the_text_form() {
        for text in ["Ctrl+Alt+1", "Alt+Space", "Ctrl+Win+T", "Shift+F5", "F13", "Ctrl+Shift+Alt+Win+;"] {
            let hotkey = Hotkey::parse(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(Hotkey::parse(&hotkey.text()), Some(hotkey));
        }
        assert_eq!(Hotkey::parse("control + shift + del").unwrap().text(), "Ctrl+Shift+Delete");
    }

    #[test]
    fn refuses_what_would_steal_typing_or_is_not_a_combination() {
        for text in ["", "A", "Shift+A", "F5", "Ctrl+", "Ctrl+Alt", "1+Ctrl", "Ctrl+Ctrl+1", "Ctrl+A+B", "Ctrl+Nope"] {
            assert_eq!(Hotkey::parse(text), None, "{text}");
        }
    }
}
