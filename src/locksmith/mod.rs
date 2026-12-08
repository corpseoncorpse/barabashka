//! The File Locksmith window: who uses the chosen file or folder, with a button to end each process.

mod scan;

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{Receiver, channel};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::ui::panel::{self, Area, Confirm, FAINT, Panel, Style, TITLE_HEIGHT, Ui, WHITE};
use crate::ui::view;

const WM_SCANNED: u32 = WM_APP + 1;
const TIMER_COLLECT: usize = 1;
const WIDTH: i32 = 720;
const HEIGHT: i32 = 520;
const ROW: i32 = 62;
const LIST_TOP: i32 = TITLE_HEIGHT + 44;

thread_local! {
    /// Paths gathered while Explorer starts one process per selected file.
    static PENDING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OPEN: Cell<usize> = const { Cell::new(0) };
}

/// Another path to look at. Several arriving together share one window.
pub fn request(main: HWND, path: String) {
    PENDING.with_borrow_mut(|list| list.push(path));
    // SAFETY: our own timer; setting it again restarts the wait.
    unsafe { SetTimer(main, TIMER_COLLECT_ID, 350, None) };
}

const TIMER_COLLECT_ID: usize = 10 + TIMER_COLLECT;

pub fn handle_message(main: HWND, msg: u32, wparam: WPARAM) -> bool {
    if msg != WM_TIMER || wparam != TIMER_COLLECT_ID {
        return false;
    }
    // SAFETY: our own timer.
    unsafe { KillTimer(main, TIMER_COLLECT_ID) };
    let paths = PENDING.take();
    if !paths.is_empty() {
        open(paths);
    }
    true
}

fn open(paths: Vec<String>) {
    let old = OPEN.get() as HWND;
    // SAFETY: our own window, if it is still there.
    unsafe {
        if !old.is_null() && IsWindow(old) != 0 {
            DestroyWindow(old);
        }
    }
    let locksmith = Locksmith { paths, found: None, failed: false, results: None, confirm: Confirm::default(), ended: None, scroll: 0, note: String::new() };
    let window = panel::open(locksmith, WIDTH, HEIGHT);
    OPEN.set(window as usize);
    if !window.is_null() {
        // The first scan starts once the window is up.
        // SAFETY: posting to our own window.
        unsafe { PostMessageW(window, WM_APP + 2, 0, 0) };
    }
}

#[derive(Clone, PartialEq)]
pub enum Action {
    Refresh,
    End(u32),
}

struct Locksmith {
    paths: Vec<String>,
    /// None while looking.
    found: Option<Vec<scan::Holder>>,
    /// The last look could not be taken, so nothing is known.
    failed: bool,
    results: Option<Receiver<Option<Vec<scan::Holder>>>>,
    /// The process whose button was pressed once.
    confirm: Confirm<u32>,
    /// A process just told to end: the next scan lets it finish first.
    ended: Option<scan::Ending>,
    scroll: usize,
    note: String,
}

impl Locksmith {
    fn rows() -> usize {
        ((HEIGHT - LIST_TOP - 36) / ROW) as usize
    }

    fn scan(&mut self, window: HWND) {
        if self.results.is_some() {
            return;
        }
        let (send, receive) = channel();
        self.results = Some(receive);
        self.found = None;
        self.failed = false;
        self.confirm.reset();
        let ended = self.ended.take();
        let paths = self.paths.clone();
        let window_id = window as usize;
        let _ = std::thread::Builder::new().name("locksmith".into()).spawn(move || {
            if let Some(ended) = ended {
                ended.wait();
            }
            let _ = send.send(scan::holders(&paths));
            // SAFETY: posting; fails harmlessly if the window is gone.
            unsafe { PostMessageW(window_id as HWND, WM_SCANNED, 0, 0) };
        });
        view::repaint(window);
    }

    fn subject(&self) -> String {
        match self.paths.as_slice() {
            [one] => one.clone(),
            [first, rest @ ..] => format!("{first}  и ещё {}", rest.len()),
            [] => String::new(),
        }
    }
}

impl Panel for Locksmith {
    type Action = Action;

    fn title(&self) -> String {
        "Кто занимает файл?".to_owned()
    }

    fn draw(&mut self, ui: &mut Ui<Action>, width: i32, height: i32) {
        ui.text(Area(20, TITLE_HEIGHT, width - 150, 32), &self.subject(), 13, FAINT);
        ui.button(Area(width - 112, TITLE_HEIGHT + 2, 92, 28), "Обновить", Style::Normal, Action::Refresh);
        let status = Area(20, height - 34, width - 40, 24);
        let Some(found) = &self.found else {
            let state = if self.failed { "Не получилось проверить. Нажмите «Обновить»." } else { "Ищу…" };
            ui.text(Area(20, LIST_TOP, width - 40, 32), state, 14, WHITE);
            return;
        };
        if found.is_empty() {
            ui.text(Area(20, LIST_TOP, width - 40, 32), "Никто не держит: файл свободен.", 14, WHITE);
        }
        for (i, holder) in found.iter().skip(self.scroll).take(Self::rows()).enumerate() {
            let top = LIST_TOP + i as i32 * ROW;
            ui.panel(Area(12, top, width - 24, ROW - 6), 0x14FF_FFFF);
            ui.heading(Area(24, top + 6, width - 180, 22), &holder.name);
            let mut detail = format!("PID {} · {}", holder.id, holder.files.first().map_or("", String::as_str));
            if holder.count > 1 {
                detail.push_str(&format!("  (+{})", holder.count - 1));
            }
            ui.text(Area(24, top + 30, width - 180, 20), &detail, 12, FAINT);
            let (label, style) = if self.confirm.is_armed(&holder.id) {
                ("Точно?", Style::Danger)
            } else {
                ("Завершить", Style::Normal)
            };
            ui.button(Area(width - 128, top + 13, 104, 30), label, style, Action::End(holder.id));
        }
        let mut note = self.note.clone();
        if note.is_empty() {
            note = format!("Процессов: {}. Запущенные от администратора здесь не видны.", found.len());
        }
        ui.text(status, &note, 12, FAINT);
    }

    fn act(&mut self, window: HWND, action: Action) {
        match action {
            Action::Refresh => {
                self.note.clear();
                self.scan(window);
            }
            // Ending a process loses its unsaved work: a second, deliberate click does it.
            Action::End(id) => {
                if !self.confirm.press(id) {
                    return;
                }
                let Some(holder) = self.found.iter().flatten().find(|h| h.id == id) else { return };
                self.ended = scan::terminate(holder.id, holder.started);
                self.note = if self.ended.is_some() {
                    String::new()
                } else {
                    "Не получилось завершить: не хватает прав или процесса уже нет.".to_owned()
                };
                self.scan(window);
            }
        }
    }

    fn message(&mut self, window: HWND, msg: u32, wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            m if m == WM_APP + 2 => self.scan(window),
            WM_SCANNED => {
                if let Some(found) = self.results.as_ref().and_then(|r| r.try_recv().ok()) {
                    let count = found.as_ref().map_or(0, Vec::len);
                    self.scroll = self.scroll.min(count.saturating_sub(Self::rows()));
                    self.failed = found.is_none();
                    self.found = found;
                    self.results = None;
                    view::repaint(window);
                }
            }
            WM_MOUSEWHEEL => {
                let step = if (wparam >> 16) as u16 as i16 > 0 { -1 } else { 1 };
                let count = self.found.as_ref().map_or(0, Vec::len);
                self.scroll = self.scroll.saturating_add_signed(step).min(count.saturating_sub(Self::rows()));
                view::repaint(window);
            }
            _ => return None,
        }
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "writes a picture"]
    fn preview_locksmith() {
        let holder = |id, name: &str, file: &str, count| scan::Holder { id, started: 0, name: name.into(), files: vec![file.into()], count };
        let mut locksmith = Locksmith {
            paths: vec![r"C:\Users\me\Documents\отчёт.docx".into()],
            found: Some(vec![
                holder(1234, "WINWORD.EXE", r"C:\Users\me\Documents\отчёт.docx", 1),
                holder(88, "explorer.exe", r"C:\Users\me\Documents", 3),
            ]),
            failed: false,
            results: None,
            confirm: Confirm::armed(88),
            ended: None,
            scroll: 0,
            note: String::new(),
        };
        panel::preview(&mut locksmith, WIDTH, HEIGHT, "target/preview-locksmith.raw");
    }
}
