//! A one-line text field: the text, the caret and a selection. Drawing is up to the view.
//!
//! The usual keys of Windows text boxes: Ctrl+A selects everything; Shift with the arrows, Home and End
//! selects; Ctrl with the arrows jumps by words; Ctrl+C, Ctrl+X and Ctrl+V copy, cut and paste;
//! Ctrl+Z undoes and Ctrl+Y redoes; Ctrl+Backspace and Ctrl+Delete erase a word. Typing replaces
//! the selection.

use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

const MAX_LENGTH: usize = 400;
const MAX_UNDO: usize = 100;

#[derive(Default)]
pub struct TextInput {
    chars: Vec<char>,
    caret: usize,
    /// Where the selection started; the caret is its other end. None (or at the caret): no selection.
    anchor: Option<usize>,
    /// Earlier states (text and caret), the last one first to come back on Ctrl+Z.
    undo: Vec<(Vec<char>, usize)>,
    redo: Vec<(Vec<char>, usize)>,
    /// The last change was typing: more typing joins it, so Ctrl+Z takes back a word, not a letter.
    typing: bool,
}

impl TextInput {
    pub fn new(text: &str) -> TextInput {
        let chars: Vec<char> = text.chars().collect();
        TextInput { caret: chars.len(), chars, ..TextInput::default() }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn before_caret(&self) -> String {
        self.chars[..self.caret].iter().collect()
    }

    /// The selected part as the text before its start and the text before its end, for drawing it.
    pub fn selection_bounds(&self) -> Option<(String, String)> {
        let (start, end) = self.selection()?;
        Some((self.chars[..start].iter().collect(), self.chars[..end].iter().collect()))
    }

    fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor.filter(|&a| a != self.caret)?;
        Some((anchor.min(self.caret), anchor.max(self.caret)))
    }

    fn selected_text(&self) -> Option<String> {
        self.selection().map(|(start, end)| self.chars[start..end].iter().collect())
    }

    /// Keeps the current state for Ctrl+Z before a change.
    fn remember(&mut self, typing: bool) {
        if !(typing && self.typing) {
            self.undo.push((self.chars.clone(), self.caret));
            if self.undo.len() > MAX_UNDO {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.typing = typing;
    }

    /// Removes the selection, if there is one. True when there was.
    fn erase_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else { return false };
        self.chars.drain(start..end);
        self.caret = start;
        self.anchor = None;
        true
    }

    pub fn insert(&mut self, text: &str) {
        self.erase_selection();
        self.anchor = None;
        for c in text.chars().take_while(|&c| c != '\r' && c != '\n') {
            if !c.is_control() && self.chars.len() < MAX_LENGTH {
                self.chars.insert(self.caret, c);
                self.caret += 1;
            }
        }
    }

    /// Where a word ends going left (`forward` false) or right from the caret.
    fn word_edge(&self, forward: bool) -> usize {
        let mut at = self.caret;
        if forward {
            // As in Windows: to the start of the next word, the spaces after this one included.
            while at < self.chars.len() && self.chars[at] != ' ' {
                at += 1;
            }
            while at < self.chars.len() && self.chars[at] == ' ' {
                at += 1;
            }
        } else {
            while at > 0 && self.chars[at - 1] == ' ' {
                at -= 1;
            }
            while at > 0 && self.chars[at - 1] != ' ' {
                at -= 1;
            }
        }
        at
    }

    /// Backspace or Delete: the selection, else a letter or (`whole_word`) a word on that side.
    fn erase(&mut self, forward: bool, whole_word: bool) {
        if self.selection().is_some() {
            self.remember(false);
            self.erase_selection();
            return;
        }
        let other = match (forward, whole_word) {
            (false, false) => self.caret.saturating_sub(1),
            (true, false) => (self.caret + 1).min(self.chars.len()),
            (_, true) => self.word_edge(forward),
        };
        let (start, end) = (self.caret.min(other), self.caret.max(other));
        if start == end {
            return;
        }
        self.remember(false);
        self.chars.drain(start..end);
        self.caret = start;
        self.anchor = None;
    }

    fn restore(&mut self, from_undo: bool) {
        let (from, to) = if from_undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((chars, caret)) = from.pop() else { return };
        to.push((std::mem::replace(&mut self.chars, chars), self.caret));
        self.caret = caret.min(self.chars.len());
        self.anchor = None;
        self.typing = false;
    }

    /// A WM_CHAR code, Ctrl+letter combinations included. True when the text, the caret or the
    /// selection changed: the field needs drawing again.
    pub fn character(&mut self, code: u32) -> bool {
        let before = (self.chars.clone(), self.caret, self.selection());
        match code {
            0x01 => {
                // Ctrl+A
                self.anchor = Some(0);
                self.caret = self.chars.len();
            }
            0x03 => {
                // Ctrl+C
                if let Some(text) = self.selected_text() {
                    crate::win::set_clipboard(&text);
                }
            }
            0x18 => {
                // Ctrl+X
                if let Some(text) = self.selected_text() {
                    crate::win::set_clipboard(&text);
                    self.remember(false);
                    self.erase_selection();
                }
            }
            0x16 => {
                // Ctrl+V
                if let Some(text) = clipboard_text() {
                    self.remember(false);
                    self.insert(&text);
                }
            }
            0x1A => self.restore(true),  // Ctrl+Z
            0x19 => self.restore(false), // Ctrl+Y
            0x08 => self.erase(false, false),
            0x7F => self.erase(false, true), // Ctrl+Backspace
            _ => {
                if let Some(c) = char::from_u32(code).filter(|c| !c.is_control()) {
                    self.remember(self.selection().is_none() && c != ' ');
                    self.insert(c.encode_utf8(&mut [0; 4]));
                }
            }
        }
        before != (self.chars.clone(), self.caret, self.selection())
    }

    /// A WM_KEYDOWN code, with Ctrl and Shift as they are held now. True when the text, the caret or
    /// the selection changed.
    pub fn key(&mut self, key: u16) -> bool {
        // SAFETY: no preconditions.
        let down = |k: u16| (unsafe { GetKeyState(i32::from(k)) }) < 0;
        self.key_with(key, down(VK_CONTROL), down(VK_SHIFT))
    }

    pub fn key_with(&mut self, key: u16, ctrl: bool, shift: bool) -> bool {
        let before = (self.chars.clone(), self.caret, self.selection());
        let target = match key {
            VK_LEFT if ctrl => Some(self.word_edge(false)),
            VK_RIGHT if ctrl => Some(self.word_edge(true)),
            // Without Shift an arrow first collapses a selection to its side.
            VK_LEFT => Some(match (shift, self.selection()) {
                (false, Some((start, _))) => start,
                _ => self.caret.saturating_sub(1),
            }),
            VK_RIGHT => Some(match (shift, self.selection()) {
                (false, Some((_, end))) => end,
                _ => (self.caret + 1).min(self.chars.len()),
            }),
            VK_HOME => Some(0),
            VK_END => Some(self.chars.len()),
            VK_DELETE => {
                self.erase(true, ctrl);
                None
            }
            _ => return false,
        };
        if let Some(target) = target {
            if shift {
                self.anchor.get_or_insert(self.caret);
            } else {
                self.anchor = None;
            }
            self.caret = target;
            self.typing = false;
        }
        before != (self.chars.clone(), self.caret, self.selection())
    }
}

pub fn clipboard_text() -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: the clipboard is closed again; the block is read within its reported size.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        let mut text = None;
        if !handle.is_null() {
            let data = GlobalLock(handle) as *const u16;
            if !data.is_null() {
                let units = std::slice::from_raw_parts(data, GlobalSize(handle) / 2);
                let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
                text = Some(String::from_utf16_lossy(&units[..len.min(MAX_LENGTH)]));
                GlobalUnlock(handle);
            }
        }
        CloseClipboard();
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(input: &mut TextInput, text: &str) {
        for c in text.chars() {
            input.character(c as u32);
        }
    }

    #[test]
    fn types_moves_and_erases() {
        let mut input = TextInput::new("привет мир");
        input.character(0x7F);
        assert_eq!(input.text(), "привет ");
        input.key_with(VK_HOME, false, false);
        input.character('!' as u32);
        input.key_with(VK_DELETE, false, false);
        assert_eq!(input.text(), "!ривет ");
        assert_eq!(input.before_caret(), "!");
        input.character(0x08);
        assert!(!input.character(0x08));
        assert_eq!(input.text(), "ривет ");
    }

    #[test]
    fn pasting_takes_the_first_line_only() {
        let mut input = TextInput::default();
        input.insert("one\r\ntwo");
        assert_eq!(input.text(), "one");
    }

    #[test]
    fn selects_and_replaces() {
        let mut input = TextInput::new("steam games");
        assert!(input.character(0x01), "Ctrl+A changed nothing");
        assert_eq!(input.selection_bounds(), Some((String::new(), "steam games".to_owned())));
        typed(&mut input, "zen");
        assert_eq!(input.text(), "zen");
        assert_eq!(input.selection_bounds(), None);

        // Shift+Ctrl+Left selects the last word; Backspace removes it.
        let mut input = TextInput::new("open the door");
        input.key_with(VK_LEFT, true, true);
        assert_eq!(input.selected_text().as_deref(), Some("door"));
        input.character(0x08);
        assert_eq!(input.text(), "open the ");
        // Ctrl+Left jumps a word; Shift+End selects to the end.
        input.key_with(VK_LEFT, true, false);
        input.key_with(VK_END, false, true);
        assert_eq!(input.selected_text().as_deref(), Some("the "));
        // An arrow without Shift collapses the selection.
        input.key_with(VK_LEFT, false, false);
        assert_eq!(input.before_caret(), "open ");
        assert_eq!(input.selection_bounds(), None);
        input.key_with(VK_DELETE, true, false);
        assert_eq!(input.text(), "open ");
    }

    #[test]
    fn undoes_and_redoes() {
        let mut input = TextInput::default();
        typed(&mut input, "hello world");
        input.character(0x7F);
        assert_eq!(input.text(), "hello ");
        input.character(0x1A);
        assert_eq!(input.text(), "hello world");
        input.character(0x1A);
        assert_eq!(input.text(), "hello ");
        input.character(0x1A);
        assert_eq!(input.text(), "hello");
        input.character(0x1A);
        assert_eq!(input.text(), "");
        assert!(!input.character(0x1A), "nothing more to undo");
        input.character(0x19);
        assert_eq!(input.text(), "hello");
    }
}
