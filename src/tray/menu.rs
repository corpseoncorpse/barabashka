//! The tray icon's menu: a small glass window in the style of the palette, instead of the plain
//! Win32 popup. Profiles to start, the features as switches (the menu stays open while toggling),
//! then the palette, the settings and Exit. Closes when it loses focus or on Esc.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::Rect;
use crate::ui::canvas::{Align, Canvas, Family, Weight};
use crate::ui::glass;
use crate::ui::view::{self, View};
use crate::{app, palette, profiles, settings};

const TITLE: &str = "Barabashka: меню";

// Design pixels.
const WIDTH: i32 = 300;
const PAD: i32 = 6;
const HEADER: i32 = 34;
const ROW: i32 = 36;
const SEPARATOR: i32 = 9;

const WHITE: u32 = 0xFFFF_FFFF;
const FAINT: u32 = 0xA6FF_FFFF;
const DIM: u32 = 0x73FF_FFFF;

thread_local! {
    static OPEN: Cell<usize> = const { Cell::new(0) };
    /// When the menu last closed: a click on the icon that closed it must not open it again.
    static CLOSED_AT: Cell<u32> = const { Cell::new(0) };
}

#[derive(Clone, Copy, PartialEq)]
enum Feature {
    AltDrag,
    Zones,
    FindMouse,
}

enum Item {
    Profile { id: String, name: String, color: u32, hotkey: Option<String> },
    Switch(Feature),
    Palette,
    Settings,
    Restart,
    Exit,
    Separator,
}

impl Item {
    fn height(&self) -> i32 {
        if matches!(self, Item::Separator) { SEPARATOR } else { ROW }
    }
}

struct Menu {
    items: Vec<Item>,
    settings: settings::Settings,
    /// The highlighted row, by mouse or arrows.
    selected: Option<usize>,
}

/// Opens the menu by the cursor, or closes it when it is open.
pub fn toggle() {
    let open = OPEN.get() as HWND;
    // SAFETY: queries and calls on our own window.
    unsafe {
        if !open.is_null() && IsWindow(open) != 0 {
            DestroyWindow(open);
            OPEN.set(0);
            return;
        }
        if GetTickCount().wrapping_sub(CLOSED_AT.get()) < 300 {
            return;
        }
    }
    show();
}

fn items() -> Vec<Item> {
    let mut items = Vec::new();
    let list = profiles::load().unwrap_or_default();
    for profile in &list {
        items.push(Item::Profile {
            id: profile.id.clone(),
            name: profile.name.clone(),
            color: palette::color_of(&profile.color),
            hotkey: profile.hotkey.clone(),
        });
    }
    if !list.is_empty() {
        items.push(Item::Separator);
    }
    items.extend([Item::Switch(Feature::AltDrag), Item::Switch(Feature::Zones), Item::Switch(Feature::FindMouse)]);
    items.push(Item::Separator);
    items.extend([Item::Palette, Item::Settings, Item::Restart, Item::Exit]);
    items
}

fn show() {
    let menu = Menu { items: items(), settings: settings::load(), selected: None };
    let (work, scale) = view::monitor_under_cursor();
    let px = |v: i32| (v as f32 * scale).round() as i32;
    let (width, height) = (px(WIDTH), px(menu.design_height()));
    let mut cursor = POINT { x: 0, y: 0 };
    // SAFETY: a valid out pointer.
    unsafe { GetCursorPos(&mut cursor) };
    // Above and to the left of the cursor, as a tray menu opens, but always on the work area.
    let left = (cursor.x - width).clamp(work.left, (work.right - width).max(work.left));
    let top = (cursor.y - height).clamp(work.top, (work.bottom - height).max(work.top));

    let window = view::create(
        Rc::new(RefCell::new(menu)),
        TITLE,
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        WS_POPUP,
        Rect { left, top, right: left + width, bottom: top + height },
    );
    if window.is_null() {
        return;
    }
    OPEN.set(window as usize);
    glass::apply(window, glass::tint(settings::load().glass), glass::BORDER_NONE);
    // SAFETY: our own window. The click on the icon lets us take the foreground.
    unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        SetFocus(window);
    }
}

fn close(window: HWND) {
    // SAFETY: posted, so the window is destroyed outside its own handler.
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
}

impl Menu {
    fn design_height(&self) -> i32 {
        PAD + HEADER + self.items.iter().map(Item::height).sum::<i32>() + PAD
    }

    /// Top of each row in design pixels.
    fn tops(&self) -> Vec<i32> {
        let mut y = PAD + HEADER;
        self.items
            .iter()
            .map(|item| {
                let top = y;
                y += item.height();
                top
            })
            .collect()
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        let tops = self.tops();
        self.items.iter().enumerate().position(|(i, item)| {
            !matches!(item, Item::Separator) && y >= tops[i] as f32 && y < (tops[i] + item.height()) as f32
        })
    }

    fn is_on(&self, feature: Feature) -> bool {
        match feature {
            Feature::AltDrag => self.settings.alt_drag,
            Feature::Zones => self.settings.zones,
            Feature::FindMouse => self.settings.find_mouse,
        }
    }

    fn move_selection(&mut self, step: isize) {
        let count = self.items.len() as isize;
        let mut index = self.selected.map_or(if step > 0 { -1 } else { count }, |s| s as isize);
        for _ in 0..count {
            index = (index + step).rem_euclid(count);
            if !matches!(self.items[index as usize], Item::Separator) {
                self.selected = Some(index as usize);
                return;
            }
        }
    }

    fn activate(&mut self, window: HWND, index: usize) {
        match &self.items[index] {
            Item::Switch(feature) => {
                // Re-read, so a change made in the settings window meanwhile is not undone.
                let mut settings = settings::load();
                match feature {
                    Feature::AltDrag => settings.alt_drag = !settings.alt_drag,
                    Feature::Zones => settings.zones = !settings.zones,
                    Feature::FindMouse => settings.find_mouse = !settings.find_mouse,
                }
                settings::save(&settings);
                self.settings = settings;
                app::apply();
                view::repaint(window); // stays open: several switches in a row
            }
            Item::Profile { id, .. } => {
                let id = id.clone();
                close(window);
                app::run_profile(&id);
            }
            Item::Palette => {
                close(window);
                palette::toggle();
            }
            Item::Settings => {
                close(window);
                app::open_settings();
            }
            Item::Restart => {
                close(window);
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg("--restart").spawn();
                    // SAFETY: the main window; destroying it ends the program.
                    unsafe { PostMessageW(app::main_window(), WM_CLOSE, 0, 0) };
                }
            }
            Item::Exit => {
                close(window);
                // SAFETY: the main window; destroying it ends the program.
                unsafe { PostMessageW(app::main_window(), WM_CLOSE, 0, 0) };
            }
            Item::Separator => {}
        }
    }
}

/// A switch 32×16, as in the settings but smaller.
fn switch(canvas: &mut Canvas, right: i32, middle: i32, on: bool) {
    let scale = canvas.scale;
    let px = |v: i32| (v as f32 * scale).round() as i32;
    let track = Rect { left: right - px(32), top: middle - px(8), right, bottom: middle + px(8) };
    let round = px(8);
    if on {
        canvas.fill(track, round, 0xEBFF_FFFF);
        let knob = Rect { left: track.right - px(14), top: middle - px(6), right: track.right - px(2), bottom: middle + px(6) };
        let r = px(6);
        canvas.fill(knob, r, 0xFF1C_1C1F);
    } else {
        canvas.fill(track, round, 0x0AFF_FFFF);
        canvas.stroke(track, round, 1, 0x99FF_FFFF);
        let knob = Rect { left: track.left + px(4), top: middle - px(4), right: track.left + px(12), bottom: middle + px(4) };
        let r = px(4);
        canvas.fill(knob, r, 0xCCFF_FFFF);
    }
}

/// "Ctrl+Alt+1" as it reads in the menu.
fn readable(combination: &str) -> String {
    combination.replace("Space", "Пробел").replace("PageUp", "PgUp").replace("PageDown", "PgDn").replace('+', " + ")
}

impl View for Menu {
    fn paint(&mut self, _window: HWND, canvas: &mut Canvas) {
        let (width, _) = canvas.size();
        let scale = canvas.scale;
        let px = |v: i32| (v as f32 * scale).round() as i32;
        let whole = Rect { left: 0, top: 0, right: width, bottom: canvas.size().1 };
        canvas.stroke(whole, px(8), 1, 0x42FF_FFFF);

        let mark = px(18);
        let mark_top = px(PAD) + (px(HEADER) - mark) / 2;
        canvas.image(px(14), mark_top, mark, &crate::ui::ghost::pixels(mark, true));
        let header = Rect { left: px(40), top: px(PAD), right: width - px(16), bottom: px(PAD + HEADER) };
        canvas.styled(header, "Barabashka", Family::Ui, 12, Weight::Semibold, FAINT, Align::Left);

        let tops = self.tops();
        let inside = |top: i32, height: i32| Rect { left: px(PAD), top: px(top), right: width - px(PAD), bottom: px(top + height) };
        for (i, item) in self.items.iter().enumerate() {
            let row = inside(tops[i], item.height());
            if let Item::Separator = item {
                let y = (row.top + row.bottom) / 2;
                canvas.fill(Rect { left: row.left + px(8), top: y, right: row.right - px(8), bottom: y + 1 }, 0, 0x1FFF_FFFF);
                continue;
            }
            if self.selected == Some(i) {
                canvas.fill(row, px(6), if matches!(item, Item::Exit) { 0xFFC4_2B1C } else { 0x21FF_FFFF });
            }
            let middle = (row.top + row.bottom) / 2;
            let icon = Rect { left: row.left + px(10), top: row.top, right: row.left + px(30), bottom: row.bottom };
            let label = Rect { left: row.left + px(42), top: row.top, right: row.right - px(12), bottom: row.bottom };
            let right = Rect { left: row.left + px(150), top: row.top, right: row.right - px(12), bottom: row.bottom };
            let glyph = |canvas: &mut Canvas, glyph: char| canvas.glyph(icon, glyph, 14, WHITE);
            match item {
                Item::Profile { name, color, hotkey, .. } => {
                    let tile = Rect { left: icon.left, top: middle - px(10), right: icon.left + px(20), bottom: middle + px(10) };
                    canvas.fill(tile, px(5), 0xFF00_0000 | color);
                    let letter: String = name.chars().next().into_iter().flat_map(char::to_uppercase).collect();
                    canvas.text(tile, &letter, 11, true, WHITE, Align::Center);
                    let hint = hotkey.as_deref().map(readable).unwrap_or_default();
                    let hint_width = (canvas.text_width(&hint, 12, false) as f32 / canvas.scale).ceil() as i32;
                    let label = Rect { right: label.right - px(hint_width + 8), ..label };
                    canvas.text(label, name, 14, false, WHITE, Align::Left);
                    canvas.text(right, &hint, 12, false, DIM, Align::Right);
                }
                Item::Switch(feature) => {
                    let (symbol, text) = match feature {
                        Feature::AltDrag => ('\u{E7C2}', "Alt-перетаскивание"),
                        Feature::Zones => ('\u{F0E2}', "Зоны"),
                        Feature::FindMouse => ('\u{E962}', "Найти мышь"),
                    };
                    glyph(canvas, symbol);
                    canvas.text(label, text, 14, false, WHITE, Align::Left);
                    switch(canvas, row.right - px(12), middle, self.is_on(*feature));
                }
                Item::Palette => {
                    glyph(canvas, '\u{E721}');
                    canvas.text(label, "Палитра", 14, false, WHITE, Align::Left);
                    canvas.text(right, &readable(&self.settings.palette_hotkey), 12, false, DIM, Align::Right);
                }
                Item::Settings => {
                    glyph(canvas, '\u{E713}');
                    canvas.text(label, "Настройки", 14, false, WHITE, Align::Left);
                }
                Item::Restart => {
                    glyph(canvas, '\u{E72C}');
                    canvas.text(label, "Перезапустить", 14, false, WHITE, Align::Left);
                }
                Item::Exit => {
                    glyph(canvas, '\u{E7E8}');
                    canvas.text(label, "Выход", 14, false, WHITE, Align::Left);
                }
                Item::Separator => {}
            }
        }
    }

    fn message(&mut self, window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let scale = view::scale(window);
        match msg {
            WM_MOUSEMOVE => {
                let row = self.row_at(view::point(lparam).1 as f32 / scale);
                if row.is_some() && row != self.selected {
                    self.selected = row;
                    view::repaint(window);
                }
            }
            WM_LBUTTONUP => {
                if let Some(row) = self.row_at(view::point(lparam).1 as f32 / scale) {
                    self.activate(window, row);
                }
            }
            WM_KEYDOWN => {
                match wparam as u16 {
                    VK_ESCAPE => close(window),
                    VK_DOWN | VK_TAB => self.move_selection(1),
                    VK_UP => self.move_selection(-1),
                    VK_RETURN | VK_SPACE => {
                        if let Some(row) = self.selected {
                            self.activate(window, row);
                        }
                    }
                    _ => {}
                }
                view::repaint(window);
            }
            // Clicking anywhere else closes it.
            WM_ACTIVATE if (wparam & 0xFFFF) as u32 == WA_INACTIVE => close(window),
            WM_DESTROY => {
                OPEN.set(0);
                // SAFETY: no preconditions.
                CLOSED_AT.set(unsafe { GetTickCount() });
            }
            _ => return None,
        }
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the menu off screen: `cargo test preview -- --ignored`, then `python tools/preview.py`.
    #[test]
    #[ignore = "writes a picture"]
    fn preview_tray_menu() {
        let mut items = vec![
            Item::Profile { id: "w".into(), name: "work Работа".into(), color: 0x55555C, hotkey: Some("Ctrl+Alt+1".into()) },
            Item::Profile { id: "g".into(), name: "gaming Играть".into(), color: 0x8E44C9, hotkey: None },
            Item::Separator,
        ];
        items.extend([Item::Switch(Feature::AltDrag), Item::Switch(Feature::Zones), Item::Switch(Feature::FindMouse)]);
        items.extend([Item::Separator, Item::Palette, Item::Settings, Item::Restart, Item::Exit]);
        let settings = settings::Settings { find_mouse: false, ..settings::Settings::default() };
        let mut menu = Menu { items, settings, selected: Some(4) };
        let (width, height) = (WIDTH * 3 / 2, menu.design_height() * 3 / 2);
        let mut canvas = Canvas::new(width, height, 1.5).unwrap();
        menu.paint(std::ptr::null_mut(), &mut canvas);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/preview-tray.raw");
        canvas.dump(&path, 0x2A2A2E);
    }
}
