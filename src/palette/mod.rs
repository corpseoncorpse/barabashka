//! The command palette (Alt+Space): type a few letters, press Enter. Profiles, installed applications
//! and our own settings; a calculation shows its answer on top. Ctrl+K lists what else can be done
//! with the chosen line (open its folder, run as administrator, copy…), and those shortcuts work
//! without the list too. The window and its icons exist only while it is open.

pub mod calc;
pub mod search;
pub mod shell;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::Rect;
use crate::profiles::{self, IfRunning, Item, Kind, Profile};
use crate::ui::canvas::{Align, Canvas, Family, Weight};
use crate::ui::input::TextInput;
use crate::ui::view::{self, View};
use crate::ui::{ghost, glass};
use crate::{app, launch, paths, settings};

const WM_APPS_READY: u32 = WM_APP + 1;
const TITLE: &str = "Barabashka: палитра";

// Design pixels.
const WIDTH: i32 = 640;
const INPUT_HEIGHT: i32 = 50;
const ROW_HEIGHT: i32 = 40;
const ROWS: usize = 8;
const PADDING: i32 = 8;
const ICON: i32 = 24;
const HEADER_HEIGHT: i32 = 30;
/// Height of the list at most: it scrolls beyond.
const LIST_HEIGHT: i32 = ROWS as i32 * ROW_HEIGHT;
/// The bar under the list: what Enter does, and Ctrl+K.
const FOOTER_HEIGHT: i32 = 40;
/// The actions of a line (Ctrl+K): a glass panel of its own beside the palette.
const PANEL_WIDTH: i32 = 272;
/// Between the palette and the panel of actions.
const PANEL_GAP: i32 = 8;
const PANEL_HEADER: i32 = 36;
const MENU_ROW: i32 = 50;
const MENU_PADDING: i32 = 6;
/// How many recent choices are shown above everything else.
const RECENT: usize = 5;
const CALCULATOR: char = '\u{E8EF}';
/// Behind selected text in a field.
pub const SELECTION: u32 = 0x8C00_78D4;
/// "ReturnKey" of Segoe Fluent Icons: the bent arrow printed on the Enter key.
const ENTER_SIGN: char = '\u{E751}';

/// A line of the list: a section title, or an index into `entries`.
#[derive(Clone, Copy, PartialEq)]
enum Row {
    Header(&'static str),
    Entry(usize),
}

impl Row {
    fn height(self) -> i32 {
        match self {
            Row::Header(_) => HEADER_HEIGHT,
            Row::Entry(_) => ROW_HEIGHT,
        }
    }
}

#[derive(Clone)]
enum Action {
    Profile(String),
    App(String),
    Settings,
    /// The answer to the query, as it is copied.
    Calc { expression: String, answer: String },
}

/// Something that can be done with a line of the list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Command {
    Open,
    Admin,
    Explorer,
    CopyPath,
    EditProfile,
    CopyAnswer,
    CopyWithExpression,
}

impl Command {
    fn label(self, action: &Action) -> &'static str {
        match self {
            Command::Open => match action {
                Action::Profile(_) => "Запустить профиль",
                _ => "Открыть",
            },
            Command::Admin => "Запустить от администратора",
            Command::Explorer => "Открыть в проводнике",
            Command::CopyPath => "Копировать путь",
            Command::EditProfile => "Изменить профиль",
            Command::CopyAnswer => "Копировать ответ",
            Command::CopyWithExpression => "Копировать вместе с примером",
        }
    }

    fn glyph(self) -> char {
        match self {
            Command::Open => '\u{E768}',
            Command::Admin => '\u{EA18}',
            Command::Explorer => '\u{E838}',
            Command::CopyPath | Command::CopyAnswer | Command::CopyWithExpression => '\u{E8C8}',
            Command::EditProfile => '\u{E70F}',
        }
    }

    fn keys(self) -> &'static str {
        match self {
            Command::Open | Command::CopyAnswer => "Enter",
            Command::Admin => "Ctrl+Shift+Enter",
            Command::Explorer => "Ctrl+Shift+E",
            Command::CopyPath | Command::CopyWithExpression => "Ctrl+Shift+C",
            Command::EditProfile => "Ctrl+E",
        }
    }

    /// The command a key press asks for, if it is one of the shortcuts. Some keys mean different
    /// commands for different lines; the caller keeps the one the line has.
    fn from_keys(key: u16, ctrl: bool, shift: bool) -> &'static [Command] {
        match (key, ctrl, shift) {
            (VK_RETURN, false, false) => &[Command::Open, Command::CopyAnswer],
            (VK_RETURN, true, true) => &[Command::Admin],
            (0x45, true, true) => &[Command::Explorer],
            (0x43, true, true) => &[Command::CopyPath, Command::CopyWithExpression],
            (0x45, true, false) => &[Command::EditProfile],
            _ => &[],
        }
    }
}

/// The open list of actions (Ctrl+K) for one line.
struct Menu {
    entry: usize,
    commands: Vec<Command>,
    selected: usize,
}

struct Entry {
    title: String,
    kind: &'static str,
    action: Action,
    /// 0xRRGGBB behind the first letter, for entries without an icon of their own.
    color: u32,
}

impl Entry {
    fn usage_key(&self) -> String {
        match &self.action {
            Action::Profile(id) => format!("profile:{id}"),
            Action::App(id) => format!("app:{id}"),
            Action::Settings => "settings".to_owned(),
            Action::Calc { .. } => String::new(),
        }
    }
}

/// The last list of applications; refreshed in the background every time the palette opens.
static APPS: Mutex<Option<Arc<Vec<shell::App>>>> = Mutex::new(None);

thread_local! {
    static OPEN: Cell<usize> = const { Cell::new(0) };
}

struct Palette {
    input: TextInput,
    entries: Vec<Entry>,
    /// What is shown, best first; with an empty query the recent choices come first under a title.
    rows: Vec<Row>,
    /// Index into `rows`; always an entry when there is one.
    selected: usize,
    /// The first row shown.
    scroll: usize,
    /// Usage keys of the latest choices, newest first.
    recent: Vec<String>,
    profiles: Vec<Profile>,
    usage: HashMap<String, u32>,
    icons: HashMap<String, Option<Vec<u32>>>,
    /// Where each application's program is on disk, as far as it was looked up.
    paths: HashMap<String, Option<String>>,
    menu: Option<Menu>,
    /// Where the footer's "Ctrl+K" part begins, in client pixels, as last drawn.
    footer_split: i32,
    /// Where the pointer was last seen, so that a resting mouse does not take the selection.
    pointer: (i32, i32),
    /// Top-left corner and scale of the window on its monitor.
    origin: (i32, i32),
    scale: f32,
    /// The monitor's work area, so that the panel of actions stays on it.
    work: Rect,
    /// The panel of actions while it is shown (a window of its own), and the palette's own window.
    panel: HWND,
    window: HWND,
    /// This palette as the panel reaches it.
    me: Weak<RefCell<Palette>>,
}

/// The window of the actions beside the palette. It never takes the focus: the keys stay with the
/// palette, which also tells it what to show.
struct ActionsPanel {
    palette: Weak<RefCell<Palette>>,
}

impl View for ActionsPanel {
    fn paint(&mut self, _window: HWND, canvas: &mut Canvas) {
        let Some(palette) = self.palette.upgrade() else { return };
        // Busy only while it handles a message of its own; it repaints the panel after.
        if let Ok(mut palette) = palette.try_borrow_mut() {
            palette.paint_menu(canvas);
        };
    }

    fn message(&mut self, window: HWND, msg: u32, _wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        if msg == WM_MOUSEACTIVATE {
            return Some(MA_NOACTIVATE as LRESULT);
        }
        if !matches!(msg, WM_MOUSEMOVE | WM_LBUTTONUP) {
            return None;
        }
        let palette = self.palette.upgrade()?;
        let mut palette = palette.try_borrow_mut().ok()?;
        let row = palette.menu_row_at(view::point(lparam));
        let menu = palette.menu.as_mut()?;
        match (msg, row) {
            (WM_MOUSEMOVE, Some(row)) if row != menu.selected => {
                menu.selected = row;
                view::repaint(window);
            }
            (WM_LBUTTONUP, Some(row)) => {
                let (entry, command) = (menu.entry, menu.commands[row]);
                let owner = palette.window;
                palette.execute(owner, entry, command);
            }
            _ => {}
        }
        Some(0)
    }
}

pub fn toggle() {
    let open = OPEN.get() as HWND;
    // SAFETY: queries and calls on our own window.
    unsafe {
        if !open.is_null() && IsWindow(open) != 0 {
            DestroyWindow(open);
            OPEN.set(0);
            return;
        }
    }
    open_window();
}

fn open_window() {
    let (work, scale) = view::monitor_under_cursor();
    let width = (WIDTH as f32 * scale) as i32;
    let origin = (work.left + (work.width() - width) / 2, work.top + work.height() * 3 / 10);

    let usage = read_json("usage.json");
    let mut palette = Palette {
        input: TextInput::default(),
        entries: Vec::new(),
        rows: Vec::new(),
        selected: 0,
        scroll: 0,
        recent: read_json("recent.json"),
        profiles: profiles::load().unwrap_or_default(),
        usage,
        icons: HashMap::new(),
        paths: HashMap::new(),
        menu: None,
        footer_split: 0,
        pointer: (-1, -1),
        origin,
        scale,
        work,
        panel: std::ptr::null_mut(),
        window: std::ptr::null_mut(),
        me: Weak::new(),
    };
    palette.collect();
    let height = palette.height();

    let palette = Rc::new(RefCell::new(palette));
    palette.borrow_mut().me = Rc::downgrade(&palette);
    let window = view::create(
        palette.clone(),
        TITLE,
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        WS_POPUP,
        Rect { left: origin.0, top: origin.1, right: origin.0 + width, bottom: origin.1 + height },
    );
    if window.is_null() {
        return;
    }
    palette.borrow_mut().window = window;
    OPEN.set(window as usize);
    glass::apply(window, glass::tint(settings::load().glass), glass::BORDER_NONE);
    // SAFETY: our own window; we may take the foreground after the user's key press.
    unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        SetFocus(window);
    }
    refresh_apps(window);
}

fn refresh_apps(window: HWND) {
    let window = window as usize;
    let _ = std::thread::Builder::new().name("apps".into()).spawn(move || {
        let apps = Arc::new(shell::installed_apps());
        if let Ok(mut cache) = APPS.lock() {
            *cache = Some(apps);
        }
        // SAFETY: posting; fails harmlessly if the palette is gone.
        unsafe { PostMessageW(window as HWND, WM_APPS_READY, 0, 0) };
    });
}

fn read_json<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    paths::data(name).and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_json<T: serde::Serialize>(name: &str, value: &T) {
    if let (Some(path), Ok(json)) = (paths::data(name), serde_json::to_vec(value)) {
        let _ = paths::write_atomic(&path, &json);
    }
}

pub fn color_of(hex: &str) -> u32 {
    u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x55555C) & 0x00FF_FFFF
}

impl Palette {
    /// Rebuilds the list of everything that can be chosen, then searches it.
    fn collect(&mut self) {
        let mut entries: Vec<Entry> = self
            .profiles
            .iter()
            .map(|p| Entry {
                title: p.name.clone(),
                kind: "профиль",
                action: Action::Profile(p.id.clone()),
                color: color_of(&p.color),
            })
            .collect();
        if let Some(apps) = APPS.lock().ok().and_then(|c| c.clone()) {
            entries.extend(apps.iter().map(|a| Entry {
                title: a.name.clone(),
                kind: "приложение",
                action: Action::App(a.id.clone()),
                color: 0x55555C,
            }));
        }
        entries.push(Entry {
            title: "Настройки Barabashka".to_owned(),
            kind: "команда",
            action: Action::Settings,
            color: 0x55555C,
        });
        self.entries = entries;
        self.search();
    }

    fn search(&mut self) {
        let query = self.input.text();
        self.menu = None;
        // A calculation answers on top of everything.
        self.entries.retain(|e| !matches!(e.action, Action::Calc { .. }));
        let answer = calc::evaluate(&query).map(|answer| {
            self.entries.push(Entry {
                title: format!("= {}", answer.shown()),
                kind: "калькулятор",
                action: Action::Calc { expression: query.trim().to_owned(), answer: answer.plain() },
                color: 0x55555C,
            });
            self.entries.len() - 1
        });
        let mut ranked: Vec<(i32, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !matches!(entry.action, Action::Calc { .. }))
            .filter_map(|(index, entry)| {
                let score = search::score(&entry.title, &query)?;
                let used = self.usage.get(&entry.usage_key()).map_or(0, |&n| n.min(30) as i32 * 8);
                let own = if matches!(entry.action, Action::Profile(_)) { 60 } else { 0 };
                Some((score + used + own, index))
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.0.cmp(&a.0).then_with(|| self.entries[a.1].title.to_lowercase().cmp(&self.entries[b.1].title.to_lowercase()))
        });
        let order: Vec<usize> = ranked.into_iter().map(|(_, index)| index).collect();
        let recent: Vec<usize> = if query.is_empty() {
            self.recent
                .iter()
                .filter_map(|key| self.entries.iter().position(|e| &e.usage_key() == key))
                .take(RECENT)
                .collect()
        } else {
            Vec::new()
        };
        self.rows.clear();
        self.rows.extend(answer.map(Row::Entry));
        if !recent.is_empty() {
            self.rows.push(Row::Header("Недавние"));
            self.rows.extend(recent.iter().map(|&i| Row::Entry(i)));
            self.rows.push(Row::Header("Все"));
        }
        self.rows.extend(order.into_iter().filter(|i| !recent.contains(i)).map(Row::Entry));
        self.scroll = 0;
        self.selected = 0;
        self.step(1, false);
    }

    /// The entry chosen now.
    fn current(&self) -> Option<usize> {
        match self.rows.get(self.selected) {
            Some(Row::Entry(index)) => Some(*index),
            _ => None,
        }
    }

    /// Moves the selection to the next entry in `direction` (±1); from a title it lands on the
    /// nearest entry. Wraps around at the ends when `wrap`. False when there was nowhere to go.
    fn step(&mut self, direction: isize, wrap: bool) -> bool {
        let count = self.rows.len() as isize;
        let mut at = self.selected as isize;
        if matches!(self.rows.get(self.selected), Some(Row::Header(_))) {
            at -= direction; // the title itself is not a stop
        }
        for _ in 0..count {
            at += direction;
            if wrap {
                at = at.rem_euclid(count);
            } else if !(0..count).contains(&at) {
                return false;
            }
            if let Row::Entry(_) = self.rows[at as usize] {
                self.selected = at as usize;
                return true;
            }
        }
        false
    }

    /// The rows shown, each with its top in design pixels under the query.
    fn visible(&self) -> Vec<(usize, i32)> {
        let mut y = 0;
        let mut shown = Vec::new();
        for (i, row) in self.rows.iter().enumerate().skip(self.scroll) {
            if y + row.height() > LIST_HEIGHT {
                break;
            }
            shown.push((i, y));
            y += row.height();
        }
        shown
    }

    /// The farthest the list can scroll: its end just fits.
    fn last_scroll(&self) -> usize {
        let mut height = 0;
        for (i, row) in self.rows.iter().enumerate().rev() {
            height += row.height();
            if height > LIST_HEIGHT {
                return i + 1;
            }
        }
        0
    }

    fn px(&self, design: i32) -> i32 {
        (design as f32 * self.scale).round() as i32
    }

    /// Height of the list part in design pixels.
    fn list_height(&self) -> i32 {
        let all: i32 = self.rows.iter().map(|r| r.height()).sum();
        if self.rows.is_empty() { ROW_HEIGHT } else { all.min(LIST_HEIGHT) + PADDING / 2 }
    }

    fn height(&self) -> i32 {
        self.px(INPUT_HEIGHT + self.list_height() + FOOTER_HEIGHT)
    }

    /// Where the panel of actions goes, in screen pixels: right of the palette, as high as it (or as its
    /// actions), on the left when the monitor ends first.
    fn panel_area(&self) -> Option<Rect> {
        let menu = self.menu.as_ref()?;
        let width = self.px(PANEL_WIDTH);
        let height = self.height().max(self.px(PANEL_HEADER + menu.commands.len() as i32 * MENU_ROW + MENU_PADDING));
        let mut left = self.origin.0 + self.px(WIDTH + PANEL_GAP);
        if left + width > self.work.right {
            left = self.origin.0 - self.px(PANEL_GAP) - width;
        }
        Some(Rect { left, top: self.origin.1, right: left + width, bottom: self.origin.1 + height })
    }

    /// Shows, moves or hides the panel of actions to match `menu`.
    fn sync_panel(&mut self) {
        let area = self.panel_area();
        // SAFETY: our own windows; destroying the panel does not call back into the palette.
        unsafe {
            match area {
                None if !self.panel.is_null() => {
                    DestroyWindow(self.panel);
                    self.panel = std::ptr::null_mut();
                }
                None => {}
                Some(area) if self.panel.is_null() => {
                    let panel = view::create(
                        Rc::new(RefCell::new(ActionsPanel { palette: self.me.clone() })),
                        "Barabashka: действия",
                        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                        WS_POPUP,
                        area,
                    );
                    if panel.is_null() {
                        return;
                    }
                    // Owned by the palette: above it, and gone with it.
                    SetWindowLongPtrW(panel, GWLP_HWNDPARENT, self.window as isize);
                    glass::apply(panel, glass::tint(settings::load().glass), glass::BORDER_NONE);
                    ShowWindow(panel, SW_SHOWNOACTIVATE);
                    self.panel = panel;
                }
                Some(area) => {
                    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                    SetWindowPos(self.panel, std::ptr::null_mut(), area.left, area.top, area.width(), area.height(), flags);
                    view::repaint(self.panel);
                }
            }
        }
    }

    /// The action under a point of the panel.
    fn menu_row_at(&self, (x, y): (i32, i32)) -> Option<usize> {
        let first = self.px(PANEL_HEADER);
        let row = (y - first).div_euclid(self.px(MENU_ROW).max(1));
        (x >= 0 && x < self.px(PANEL_WIDTH) && y >= first && (row as usize) < self.menu.as_ref()?.commands.len())
            .then_some(row as usize)
    }

    /// What can be done with an entry; the first is what Enter does.
    fn commands(&mut self, index: usize) -> Vec<Command> {
        match &self.entries[index].action {
            Action::App(id) => {
                let id = id.clone();
                let path = self.paths.entry(id.clone()).or_insert_with(|| shell::app_path(&id));
                let mut list = vec![Command::Open, Command::Admin];
                if path.is_some() {
                    list.extend([Command::Explorer, Command::CopyPath]);
                }
                list
            }
            Action::Profile(_) => vec![Command::Open, Command::EditProfile],
            Action::Settings => vec![Command::Open],
            Action::Calc { .. } => vec![Command::CopyAnswer, Command::CopyWithExpression],
        }
    }

    fn primary(action: &Action) -> Command {
        if matches!(action, Action::Calc { .. }) { Command::CopyAnswer } else { Command::Open }
    }

    fn open_menu(&mut self, window: HWND) {
        self.menu = match (self.menu.take(), self.current()) {
            (None, Some(entry)) => Some(Menu { entry, commands: self.commands(entry), selected: 0 }),
            _ => None,
        };
        self.update(window);
    }

    /// Shows a changed list: scrolls to the selection and fits the window to the number of rows.
    fn update(&mut self, window: HWND) {
        // The selection in view; with the title of its section when that is just above.
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if self.scroll > 0 && self.scroll == self.selected && matches!(self.rows[self.scroll - 1], Row::Header(_)) {
            self.scroll -= 1;
        }
        while self.scroll < self.selected && !self.visible().iter().any(|&(i, _)| i == self.selected) {
            self.scroll += 1;
        }
        // SAFETY: our own window.
        unsafe {
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                self.origin.0,
                self.origin.1,
                self.px(WIDTH),
                self.height(),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        view::repaint(window);
        self.sync_panel();
    }

    /// The entry row under client pixel `y`.
    fn row_at(&self, y: i32) -> Option<usize> {
        self.visible().into_iter().find_map(|(i, top)| {
            let row = self.rows[i];
            let (from, to) = (self.px(INPUT_HEIGHT + top), self.px(INPUT_HEIGHT + top + row.height()));
            (matches!(row, Row::Entry(_)) && y >= from && y < to).then_some(i)
        })
    }

    /// Does `command` with the entry, if the entry has that command, and closes the palette.
    fn execute(&mut self, window: HWND, index: usize, command: Command) -> bool {
        if !self.commands(index).contains(&command) {
            return false;
        }
        let entry = &self.entries[index];
        let (key, action, title) = (entry.usage_key(), entry.action.clone(), entry.title.clone());
        if matches!(command, Command::Open | Command::Admin) {
            *self.usage.entry(key.clone()).or_default() += 1;
            write_json("usage.json", &self.usage);
            self.recent.retain(|k| k != &key);
            self.recent.insert(0, key);
            self.recent.truncate(20);
            write_json("recent.json", &self.recent);
        }
        let path = || match &action {
            Action::App(id) => self.paths.get(id).cloned().flatten(),
            _ => None,
        };
        match (command, &action) {
            (Command::Open | Command::Admin, Action::App(id)) => launch::single(Item {
                name: title,
                kind: Kind::StoreApp,
                target: id.clone(),
                run_as_admin: command == Command::Admin,
                if_running: IfRunning::StartNew,
                ..Item::default()
            }),
            (Command::Open, Action::Profile(id)) => app::run_profile(id),
            (Command::Open, Action::Settings) => app::open_settings(),
            (Command::EditProfile, Action::Profile(id)) => app::edit_profile(id),
            (Command::Explorer, _) => {
                if let Some(path) = path() {
                    show_in_explorer(&path);
                }
            }
            (Command::CopyPath, _) => {
                if let Some(path) = path() {
                    crate::win::set_clipboard(&path);
                }
            }
            (Command::CopyAnswer, Action::Calc { answer, .. }) => _ = crate::win::set_clipboard(answer),
            (Command::CopyWithExpression, Action::Calc { expression, answer }) => {
                crate::win::set_clipboard(&format!("{expression} = {answer}"));
            }
            _ => return false,
        }
        close(window);
        true
    }
}

/// Opens the folder with the file selected.
fn show_in_explorer(path: &str) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
}

/// Width of one key cap; `small` ones go under the labels of the actions.
fn cap_width(canvas: &mut Canvas, key: &str, small: bool) -> i32 {
    let (font, pad, least) = if small { (10, 10, 20) } else { (11, 12, 22) };
    if key == "Enter" {
        canvas.px(if small { 26 } else { 30 })
    } else {
        (canvas.styled_width(key, font, Weight::Semibold) + canvas.px(pad)).max(canvas.px(least))
    }
}

/// How wide `keycaps` draws a combination.
fn keycaps_width(canvas: &mut Canvas, combination: &str, small: bool) -> i32 {
    combination.split('+').map(|key| cap_width(canvas, key, small) + canvas.px(4)).sum::<i32>() - canvas.px(4)
}

/// Draws key caps ("Ctrl+Shift+E") ending at `right`, centred on `middle`; returns where they begin.
fn keycaps(canvas: &mut Canvas, right: i32, middle: i32, combination: &str, small: bool) -> i32 {
    let (half, font, sign) = if small { (9, 10, 12) } else { (11, 11, 14) };
    let mut x = right;
    for key in combination.split('+').rev() {
        let width = cap_width(canvas, key, small);
        x -= width;
        let cap = Rect { left: x, top: middle - canvas.px(half), right: x + width, bottom: middle + canvas.px(half) };
        canvas.fill(cap, canvas.px(4), 0x1AFF_FFFF);
        canvas.stroke(cap, canvas.px(4), 1, 0x1FFF_FFFF);
        if key == "Enter" {
            // Enter keeps its sign, as on the key itself: the "return" arrow of Segoe Fluent Icons.
            canvas.glyph(cap, ENTER_SIGN, sign, 0xF2FF_FFFF);
        } else {
            canvas.styled(cap, key, Family::Ui, font, Weight::Semibold, 0xD9FF_FFFF, Align::Center);
        }
        x -= canvas.px(4);
    }
    x + canvas.px(4)
}

impl Palette {
    /// The bar at the bottom: Barabashka on the left; what Enter does and Ctrl+K on the right.
    fn paint_footer(&mut self, canvas: &mut Canvas, width: i32, height: i32) {
        let top = height - canvas.px(FOOTER_HEIGHT);
        canvas.fill(Rect { left: 1, top, right: width - 1, bottom: height - 1 }, 0, 0x0DFF_FFFF);
        canvas.fill(Rect { left: 1, top, right: width - 1, bottom: top + 1 }, 0, 0x1FFF_FFFF);
        let middle = top + canvas.px(FOOTER_HEIGHT) / 2;
        let ghost_size = canvas.px(16);
        let ghost = self.icons.entry("ghost16".into()).or_insert_with(|| Some(ghost::pixels(ghost_size, true)));
        if let Some(pixels) = ghost {
            canvas.image(canvas.px(16), middle - ghost_size / 2, ghost_size, pixels);
        }
        let name = Rect { left: canvas.px(40), top, right: width / 2, bottom: height };
        canvas.text(name, "Barabashka", 12, false, 0x80FF_FFFF, Align::Left);

        let Some(index) = self.current() else { return };
        let label_color = 0xD9FF_FFFF;
        let mut x = keycaps(canvas, width - canvas.px(14), middle, "Ctrl+K", false);
        let label = "Действия";
        let label_width = canvas.text_width(label, 12, false);
        x -= canvas.px(8) + label_width;
        canvas.text(Rect { left: x, top, right: x + label_width + 2, bottom: height }, label, 12, false, label_color, Align::Left);
        self.footer_split = x - canvas.px(8);
        x -= canvas.px(16);
        canvas.fill(Rect { left: x, top: middle - canvas.px(8), right: x + 1, bottom: middle + canvas.px(8) }, 0, 0x33FF_FFFF);
        let primary = Palette::primary(&self.entries[index].action);
        x = keycaps(canvas, x - canvas.px(16), middle, primary.keys(), false);
        let label = primary.label(&self.entries[index].action);
        let label_width = canvas.text_width(label, 12, false);
        x -= canvas.px(8) + label_width;
        canvas.text(Rect { left: x, top, right: x + label_width + 2, bottom: height }, label, 12, false, label_color, Align::Left);
    }

    /// The panel of actions, filling its canvas: the line's name, then each action with its keys under it.
    fn paint_menu(&mut self, canvas: &mut Canvas) {
        let Some(menu) = self.menu.as_ref() else { return };
        let (width, height) = canvas.size();
        let rect = Rect { left: 0, top: 0, right: width, bottom: height };
        canvas.stroke(rect, canvas.px(8), 1, 0x42FF_FFFF);
        let entry = &self.entries[menu.entry];
        let header = Rect { left: rect.left + canvas.px(18), top: rect.top, right: rect.right - canvas.px(14), bottom: rect.top + canvas.px(PANEL_HEADER) };
        canvas.styled(header, &format!("Действия · {}", entry.title), Family::Ui, 12, Weight::Semibold, 0x99FF_FFFF, Align::Left);
        let action = entry.action.clone();
        let commands = menu.commands.clone();
        let selected = menu.selected;
        for (i, command) in commands.iter().enumerate() {
            let top = rect.top + canvas.px(PANEL_HEADER + i as i32 * MENU_ROW);
            let row = Rect { left: rect.left + canvas.px(6), top, right: rect.right - canvas.px(6), bottom: top + canvas.px(MENU_ROW) - canvas.px(2) };
            if i == selected {
                canvas.fill(row, canvas.px(6), 0x21FF_FFFF);
            }
            let icon = Rect { left: row.left + canvas.px(6), top, right: row.left + canvas.px(32), bottom: row.bottom };
            canvas.glyph(icon, command.glyph(), 15, 0xFFFF_FFFF);
            let text_left = row.left + canvas.px(42);
            let label = Rect { left: text_left, top: top + canvas.px(5), right: row.right - canvas.px(8), bottom: top + canvas.px(25) };
            canvas.text(label, command.label(&action), 13, false, 0xFFFF_FFFF, Align::Left);
            let width = keycaps_width(canvas, command.keys(), true);
            keycaps(canvas, text_left + width, top + canvas.px(35), command.keys(), true);
        }
    }
}

fn close(window: HWND) {
    // SAFETY: posted, so the window is destroyed outside its own handler.
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
}

impl View for Palette {
    fn paint(&mut self, _window: HWND, canvas: &mut Canvas) {
        let width = canvas.px(WIDTH);
        let height = self.height();
        let whole = Rect { left: 0, top: 0, right: width, bottom: height };
        canvas.stroke(whole, canvas.px(8), 1, 0x42FF_FFFF);

        // The query.
        let (left, right) = (canvas.px(20), width - canvas.px(20));
        let line = Rect { left, top: 0, right, bottom: canvas.px(INPUT_HEIGHT) };
        let query = self.input.text();
        if let Some((start, end)) = self.input.selection_bounds() {
            let from = (left + canvas.text_width(&start, 16, false)).min(right);
            let to = (left + canvas.text_width(&end, 16, false)).min(right);
            let band = Rect { left: from, top: canvas.px(INPUT_HEIGHT / 2 - 13), right: to, bottom: canvas.px(INPUT_HEIGHT / 2 + 13) };
            canvas.fill(band, canvas.px(3), SELECTION);
        }
        if query.is_empty() {
            canvas.text(line, "Приложение, профиль или пример: 15*340", 16, false, 0x80FF_FFFF, Align::Left);
        } else {
            canvas.text(line, &query, 16, false, 0xFFFF_FFFF, Align::Left);
        }
        let caret = left + canvas.text_width(&self.input.before_caret(), 16, false);
        let bar = Rect { left: caret.min(right), top: canvas.px(INPUT_HEIGHT / 2 - 10), right: caret.min(right) + canvas.px(1).max(1), bottom: canvas.px(INPUT_HEIGHT / 2 + 10) };
        canvas.fill(bar, 0, 0xE6FF_FFFF);
        let rule = canvas.px(INPUT_HEIGHT) - 1;
        canvas.fill(Rect { left: 1, top: rule, right: width - 1, bottom: rule + 1 }, 0, 0x26FF_FFFF);

        if self.rows.is_empty() {
            let row = Rect { left, top: canvas.px(INPUT_HEIGHT), right, bottom: canvas.px(INPUT_HEIGHT + ROW_HEIGHT) };
            canvas.text(row, "Ничего не найдено", 13, false, 0x99FF_FFFF, Align::Left);
        }
        let icon_size = canvas.px(ICON);
        let list_right = width;
        for (position, offset) in self.visible() {
            let top = canvas.px(INPUT_HEIGHT + offset);
            let bottom = top + canvas.px(self.rows[position].height());
            let index = match self.rows[position] {
                Row::Header(title) => {
                    let line = Rect { left: canvas.px(20), top: top + canvas.px(8), right, bottom };
                    canvas.styled(line, title, Family::Ui, 12, Weight::Semibold, 0x99FF_FFFF, Align::Left);
                    continue;
                }
                Row::Entry(index) => index,
            };
            if position == self.selected {
                let back = Rect { left: canvas.px(PADDING), top: top + 1, right: list_right - canvas.px(PADDING), bottom: bottom - 1 };
                canvas.fill(back, canvas.px(6), 0x21FF_FFFF);
            }
            let entry = &self.entries[index];
            let icon_left = canvas.px(18);
            let icon_top = top + (bottom - top - icon_size) / 2;
            let icon = match &entry.action {
                Action::App(id) => self.icons.entry(id.clone()).or_insert_with(|| shell::icon(id, icon_size)).as_deref(),
                // Our own: the ghost.
                Action::Settings => {
                    self.icons.entry(String::new()).or_insert_with(|| Some(ghost::pixels(icon_size, true))).as_deref()
                }
                Action::Profile(_) | Action::Calc { .. } => None,
            };
            let tile = Rect { left: icon_left, top: icon_top, right: icon_left + icon_size, bottom: icon_top + icon_size };
            if let Some(pixels) = icon {
                canvas.image(icon_left, icon_top, icon_size, pixels);
            } else if let Action::Calc { .. } = entry.action {
                canvas.fill(tile, canvas.px(7), 0xFF00_0000 | entry.color);
                canvas.glyph(tile, CALCULATOR, 14, 0xFFFF_FFFF);
            } else {
                canvas.fill(tile, canvas.px(7), 0xFF00_0000 | entry.color);
                let letter: String = entry.title.chars().next().into_iter().flat_map(char::to_uppercase).collect();
                canvas.text(tile, &letter, 13, true, 0xFFFF_FFFF, Align::Center);
            }
            let kind_left = width - canvas.px(130);
            let name = Rect { left: icon_left + icon_size + canvas.px(12), top, right: kind_left, bottom };
            let big = matches!(entry.action, Action::Calc { .. });
            canvas.text(name, &entry.title, if big { 16 } else { 14 }, big, 0xFFFF_FFFF, Align::Left);
            let kind = Rect { left: kind_left, top, right: width - canvas.px(20), bottom };
            canvas.text(kind, entry.kind, 12, false, 0x80FF_FFFF, Align::Right);
        }
        self.paint_footer(canvas, width, height);
    }

    fn message(&mut self, window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APPS_READY => {
                // The list grows under the selection: keep the same entry chosen.
                let chosen = self.current().map(|c| (self.entries[c].title.clone(), self.entries[c].usage_key()));
                let menu_open = self.menu.is_some();
                self.collect();
                if let Some(at) = chosen.and_then(|(title, key)| {
                    self.rows.iter().position(|&r| {
                        matches!(r, Row::Entry(i) if self.entries[i].title == title && self.entries[i].usage_key() == key)
                    })
                }) {
                    self.selected = at;
                    if menu_open {
                        self.open_menu(window);
                    }
                }
                self.update(window);
            }
            WM_CHAR => {
                let code = wparam as u32;
                // Enter, Escape and Tab arrive here too; they are handled as keys. With Shift a Ctrl
                // letter is one of the palette's own shortcuts (Ctrl+Shift+C), not the field's.
                // SAFETY: no preconditions.
                let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
                let text = self.input.text();
                if !matches!(code, 0x0D | 0x0A | 0x1B | 0x09)
                    && !(shift && code < 0x20)
                    && self.input.character(code)
                {
                    if text != self.input.text() {
                        self.search();
                    }
                    self.update(window);
                }
            }
            WM_KEYDOWN => {
                // SAFETY: no preconditions.
                let down = |key: u16| (unsafe { GetKeyState(i32::from(key)) }) < 0;
                let (key, ctrl, shift) = (wparam as u16, down(VK_CONTROL), down(VK_SHIFT));
                if key == 0x4B && ctrl {
                    self.open_menu(window); // Ctrl+K opens and closes it
                    return Some(0);
                }
                if let Some(menu) = &mut self.menu {
                    let count = menu.commands.len();
                    match key {
                        VK_ESCAPE => self.menu = None,
                        VK_DOWN | VK_TAB => menu.selected = (menu.selected + 1) % count,
                        VK_UP => menu.selected = (menu.selected + count - 1) % count,
                        VK_RETURN if !ctrl && !shift => {
                            let (entry, command) = (menu.entry, menu.commands[menu.selected]);
                            self.execute(window, entry, command);
                            return Some(0);
                        }
                        _ => {}
                    }
                    if matches!(key, VK_ESCAPE | VK_DOWN | VK_TAB | VK_UP) {
                        self.update(window);
                        return Some(0);
                    }
                }
                // A shortcut of the chosen line.
                if let Some(entry) = self.current()
                    && Command::from_keys(key, ctrl, shift).iter().any(|&c| self.execute(window, entry, c))
                {
                    return Some(0);
                }
                match key {
                    VK_ESCAPE => close(window),
                    VK_DOWN => _ = self.step(1, true),
                    VK_UP => _ = self.step(-1, true),
                    VK_TAB => _ = self.step(if shift { -1 } else { 1 }, true),
                    VK_NEXT => (0..ROWS).take_while(|_| self.step(1, false)).for_each(drop),
                    VK_PRIOR => (0..ROWS).take_while(|_| self.step(-1, false)).for_each(drop),
                    key => {
                        let text = self.input.text();
                        if self.input.key(key) && text != self.input.text() {
                            self.search();
                        }
                    }
                }
                self.update(window);
            }
            WM_MOUSEMOVE => {
                let at = view::point(lparam);
                if at != self.pointer {
                    let first = self.pointer == (-1, -1);
                    self.pointer = at;
                    if self.menu.is_some() {
                        // The keys and the pointer work the panel of actions.
                    } else if let Some(row) = self.row_at(at.1).filter(|&row| !first && row != self.selected) {
                        self.selected = row;
                        view::repaint(window);
                    }
                }
            }
            WM_MOUSEWHEEL if self.menu.is_some() => {}
            WM_MOUSEWHEEL => {
                let up = (wparam >> 16) as u16 as i16 > 0;
                self.scroll = if up { self.scroll.saturating_sub(1) } else { (self.scroll + 1).min(self.last_scroll()) };
                // The selection stays among what is shown.
                let shown: Vec<usize> = self.visible().into_iter().map(|(i, _)| i).filter(|&i| matches!(self.rows[i], Row::Entry(_))).collect();
                if !shown.contains(&self.selected)
                    && let Some(&nearest) = if up { shown.last() } else { shown.first() }
                {
                    self.selected = nearest;
                }
                view::repaint(window);
            }
            WM_LBUTTONUP => {
                let at = view::point(lparam);
                if self.menu.is_some() {
                    // A click on another line of the list shows that line's actions; anywhere else in
                    // the palette closes the panel.
                    if let Some(row) = self.row_at(at.1) {
                        self.selected = row;
                        self.menu = None;
                        self.open_menu(window);
                    } else {
                        self.menu = None;
                        self.update(window);
                    }
                } else if at.1 >= self.height() - self.px(FOOTER_HEIGHT) {
                    // The footer: "Действия" opens the list, the left of it does what Enter does.
                    if at.0 >= self.footer_split {
                        self.open_menu(window);
                    } else if let Some(entry) = self.current() {
                        let primary = Palette::primary(&self.entries[entry].action);
                        self.execute(window, entry, primary);
                    }
                } else if let Some(row) = self.row_at(at.1) {
                    self.selected = row;
                    if let Some(entry) = self.current() {
                        let primary = Palette::primary(&self.entries[entry].action);
                        self.execute(window, entry, primary);
                    }
                }
            }
            WM_RBUTTONUP => {
                // A right click on a line opens its actions, as a context menu would.
                if let Some(row) = self.row_at(view::point(lparam).1) {
                    self.selected = row;
                    self.menu = None;
                    self.open_menu(window);
                }
            }
            // Clicking anywhere else closes it.
            WM_ACTIVATE if (wparam & 0xFFFF) as u32 == WA_INACTIVE => close(window),
            // Releasing Alt must not put the window into menu mode.
            WM_SYSCOMMAND if wparam & 0xFFF0 == SC_KEYMENU as usize => {}
            WM_DESTROY => OPEN.set(0),
            _ => return None,
        }
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the palette off screen: `cargo test preview -- --ignored`, then `python tools/preview.py`.
    #[test]
    #[ignore = "writes a picture"]
    fn preview_palette() {
        let apps = ["Steam", "Telegram Desktop", "Visual Studio Code", "Блокнот", "Obsidian"]
            .iter()
            .map(|n| shell::App { name: (*n).to_owned(), id: (*n).to_owned() })
            .collect();
        *APPS.lock().unwrap() = Some(Arc::new(apps));
        let mut palette = Palette {
            input: TextInput::default(),
            entries: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            scroll: 0,
            recent: vec!["app:Obsidian".into(), "profile:".into()],
            profiles: vec![
                Profile { name: "work Работа".into(), color: "#55555C".into(), ..Profile::default() },
                Profile { name: "gaming Играть".into(), color: "#8A3FBF".into(), ..Profile::default() },
            ],
            usage: HashMap::new(),
            icons: HashMap::new(),
            paths: HashMap::new(),
            menu: None,
            footer_split: 0,
            pointer: (-1, -1),
            origin: (0, 0),
            scale: 1.5,
            work: Rect { left: 0, top: 0, right: 1920, bottom: 1080 },
            panel: std::ptr::null_mut(),
            window: std::ptr::null_mut(),
            me: Weak::new(),
        };
        palette.collect();
        let draw = |palette: &mut Palette, name: &str| {
            let mut canvas = Canvas::new(palette.px(WIDTH), palette.height(), 1.5).unwrap();
            palette.paint(std::ptr::null_mut(), &mut canvas);
            canvas.dump(std::path::Path::new(&format!("target/preview-{name}.raw")), 0x3A3A40);
        };
        draw(&mut palette, "palette");
        // The actions of an application, as Ctrl+K shows them.
        palette.input = TextInput::new("tele");
        palette.search();
        let entry = palette.current().unwrap();
        let commands = vec![Command::Open, Command::Admin, Command::Explorer, Command::CopyPath];
        palette.menu = Some(Menu { entry, commands, selected: 2 });
        draw(&mut palette, "palette-list");
        let area = palette.panel_area().unwrap();
        let mut canvas = Canvas::new(area.width(), area.height(), 1.5).unwrap();
        palette.paint_menu(&mut canvas);
        canvas.dump(std::path::Path::new("target/preview-palette-actions.raw"), 0x3A3A40);
        palette.input = TextInput::new("1500+15%");
        palette.search();
        palette.input.character(0x01); // Ctrl+A: the selection shows
        draw(&mut palette, "palette-calc");
    }
}
