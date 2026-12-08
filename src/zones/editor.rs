//! The zone editor: the monitor's zones full size. Click splits a zone (Shift: horizontally), dragging
//! a line moves it, right-clicking a line merges what it separates.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::edit::{self, FULL, Line, Zone};
use super::layout::Grid;
use super::{config, monitors};
use crate::geometry::Rect;
use crate::ui::canvas::{Align, Canvas};
use crate::ui::view::{self, View};
use crate::ui::{glass, panel};
use crate::{app, settings};

const TITLE: &str = "Barabashka: редактор зон";
/// How close to a line (design pixels) counts as being on it.
const GRAB: i32 = 8;

thread_local! {
    static OPEN: Cell<usize> = const { Cell::new(0) };
}

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Save,
    Cancel,
    Less,
    More,
}

struct Editor {
    monitor: String,
    instance: String,
    work: Rect,
    grid: Grid,
    zones: Vec<Zone>,
    mouse: (i32, i32),
    dragging: Option<Line>,
    /// The buttons as last drawn.
    buttons: Vec<(Rect, Button)>,
    scale: f32,
}

/// Opens the editor over the monitor with this name and connection.
pub fn open(monitor: &str, instance: &str) {
    let old = OPEN.get() as HWND;
    // SAFETY: our own window.
    unsafe {
        if !old.is_null() && IsWindow(old) != 0 {
            panel::show(old);
            return;
        }
    }
    let Some(found) = monitors::by_id(monitor, instance) else { return };
    let grid = config::load().layout_for(monitor, instance, found.vertical());
    let editor = Rc::new(RefCell::new(Editor {
        monitor: monitor.to_owned(),
        instance: instance.to_owned(),
        work: found.work_area,
        zones: edit::from_grid(&grid),
        grid,
        mouse: (-100, -100),
        dragging: None,
        buttons: Vec::new(),
        scale: 1.0,
    }));
    let window = view::create(editor, TITLE, WS_EX_TOPMOST | WS_EX_APPWINDOW, WS_POPUP, found.work_area);
    if window.is_null() {
        return;
    }
    OPEN.set(window as usize);
    glass::apply(window, glass::tint(settings::load().glass), glass::BORDER_NONE);
    panel::show(window);
}

fn shift() -> bool {
    // SAFETY: no preconditions.
    (unsafe { GetKeyState(i32::from(VK_SHIFT)) }) < 0
}

impl Editor {
    /// Client pixels to layout units.
    fn units(&self, (x, y): (i32, i32)) -> (u32, u32) {
        let unit = |v: i32, length: i32| (i64::from(v.clamp(0, length)) * i64::from(FULL) / i64::from(length.max(1))) as u32;
        (unit(x, self.work.width()), unit(y, self.work.height()))
    }

    fn pixels(&self, x: u32, y: u32) -> (i32, i32) {
        let pixel = |v: u32, length: i32| (i64::from(v) * i64::from(length) / i64::from(FULL)) as i32;
        (pixel(x, self.work.width()), pixel(y, self.work.height()))
    }

    fn rect(&self, zone: &Zone) -> Rect {
        let (left, top) = self.pixels(zone.left, zone.top);
        let (right, bottom) = self.pixels(zone.right, zone.bottom);
        Rect { left, top, right, bottom }
    }

    fn line_at(&self, at: (i32, i32), joined: bool) -> Option<Line> {
        let grab = (GRAB as f32 * self.scale) as i32;
        edit::lines(&self.zones, joined).into_iter().find(|line| {
            let (position, along) = if line.vertical { (at.0, at.1) } else { (at.1, at.0) };
            let (fixed, start, end) = if line.vertical {
                (self.pixels(line.at, 0).0, self.pixels(0, line.start).1, self.pixels(0, line.end).1)
            } else {
                (self.pixels(0, line.at).1, self.pixels(line.start, 0).0, self.pixels(line.end, 0).0)
            };
            (position - fixed).abs() <= grab && along >= start && along < end
        })
    }

    fn button_at(&self, (x, y): (i32, i32)) -> Option<Button> {
        self.buttons.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|b| b.1)
    }

    fn zone_at(&self, at: (i32, i32)) -> Option<usize> {
        let (x, y) = self.units(at);
        self.zones.iter().position(|z| x >= z.left && x < z.right && y >= z.top && y < z.bottom)
    }

    /// Snaps a position to half a percent, so that lines made in different places line up.
    fn snapped(value: u32) -> u32 {
        (value + 25) / 50 * 50
    }

    fn save(&self) {
        let mut config = config::load();
        config.set(&self.monitor, &self.instance, edit::to_grid(&self.zones, &self.grid));
        match config::save(&config) {
            Ok(()) => app::apply(),
            Err(error) => crate::tray::notify("Зоны не сохранились", &error.to_string()),
        }
    }
}

fn close(window: HWND) {
    // SAFETY: posted, so the window dies outside its own handler.
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
}

impl View for Editor {
    fn paint(&mut self, _window: HWND, canvas: &mut Canvas) {
        self.scale = canvas.scale;
        let gap = canvas.px(4).max(self.grid.spacing / 2);
        let radius = canvas.px(8);
        for (index, zone) in self.zones.iter().enumerate() {
            let r = self.rect(zone);
            let inner = Rect { left: r.left + gap, top: r.top + gap, right: r.right - gap, bottom: r.bottom - gap };
            canvas.fill(inner, radius, 0x24FF_FFFF);
            canvas.stroke(inner, radius, canvas.px(1).max(1), 0x70FF_FFFF);
            canvas.text(inner, &(index + 1).to_string(), 44, false, 0xE6FF_FFFF, Align::Center);
        }

        // What a click would do here.
        if self.dragging.is_none() && self.button_at(self.mouse).is_none() {
            let thick = canvas.px(2).max(2);
            if let Some(line) = self.line_at(self.mouse, true) {
                let (a, b) = if line.vertical {
                    (self.pixels(line.at, line.start), self.pixels(line.at, line.end))
                } else {
                    (self.pixels(line.start, line.at), self.pixels(line.end, line.at))
                };
                canvas.fill(Rect { left: a.0 - thick, top: a.1 - thick, right: b.0 + thick, bottom: b.1 + thick }, 0, 0xD0FF_FFFF);
            } else if let Some(index) = self.zone_at(self.mouse) {
                let r = self.rect(&self.zones[index]);
                let cut = if shift() {
                    Rect { left: r.left + gap, top: self.mouse.1, right: r.right - gap, bottom: self.mouse.1 + thick }
                } else {
                    Rect { left: self.mouse.0, top: r.top + gap, right: self.mouse.0 + thick, bottom: r.bottom - gap }
                };
                canvas.fill(cut, 0, 0x90FF_FFFF);
            }
        }

        // Toolbar.
        let (bar_width, bar_height) = (canvas.px(640), canvas.px(92));
        let left = (self.work.width() - bar_width) / 2;
        let top = self.work.height() - bar_height - canvas.px(24);
        let bar = Rect { left, top, right: left + bar_width, bottom: top + bar_height };
        canvas.fill(bar, radius, 0xE81C_1C1F);
        canvas.stroke(bar, radius, 1, 0x42FF_FFFF);
        let hint = Rect { left, top: top + canvas.px(8), right: left + bar_width, bottom: top + canvas.px(36) };
        canvas.text(
            hint,
            "Клик — разделить (с Shift горизонтально) · тянуть линию — двигать · правый клик по линии — объединить",
            12,
            false,
            panel::FAINT,
            Align::Center,
        );
        self.buttons.clear();
        let row = top + canvas.px(46);
        let spacing = format!("Отступ: {}", self.grid.spacing);
        for (x, width, label, button) in [
            (20, 34, "−", Some(Button::Less)),
            (60, 110, spacing.as_str(), None),
            (176, 34, "+", Some(Button::More)),
            (396, 100, "Отмена", Some(Button::Cancel)),
            (508, 112, "Сохранить", Some(Button::Save)),
        ] {
            let r = Rect { left: left + canvas.px(x), top: row, right: left + canvas.px(x + width), bottom: row + canvas.px(32) };
            if let Some(button) = button {
                let hovered = self.mouse.0 >= r.left && self.mouse.0 < r.right && self.mouse.1 >= r.top && self.mouse.1 < r.bottom;
                let fill = match (button, hovered) {
                    (Button::Save, _) => 0x60FF_FFFF,
                    (_, true) => 0x40FF_FFFF,
                    _ => 0x20FF_FFFF,
                };
                canvas.fill(r, canvas.px(6), fill);
                self.buttons.push((r, button));
            }
            canvas.text(r, label, 13, false, panel::WHITE, Align::Center);
        }
    }

    fn message(&mut self, window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_MOUSEMOVE => {
                self.mouse = view::point(lparam);
                if let Some(line) = self.dragging {
                    let (x, y) = self.units(self.mouse);
                    let to = Self::snapped(if line.vertical { x } else { y });
                    self.dragging = Some(edit::move_line(&mut self.zones, line, to));
                }
                view::repaint(window);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let at = view::point(lparam);
                self.mouse = at;
                if let Some(button) = self.button_at(at) {
                    match button {
                        Button::Save => {
                            self.save();
                            close(window);
                        }
                        Button::Cancel => close(window),
                        Button::Less => self.grid.spacing = (self.grid.spacing - 2).max(0),
                        Button::More => self.grid.spacing = (self.grid.spacing + 2).min(64),
                    }
                } else if let Some(line) = self.line_at(at, true) {
                    self.dragging = Some(line);
                    // SAFETY: our own window.
                    unsafe { SetCapture(window) };
                } else if let Some(index) = self.zone_at(at) {
                    let (x, y) = self.units(at);
                    let across = shift();
                    edit::split(&mut self.zones, index, !across, Self::snapped(if across { y } else { x }));
                }
                view::repaint(window);
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                if self.dragging.take().is_some() && msg == WM_LBUTTONUP {
                    // SAFETY: releasing our capture.
                    unsafe { ReleaseCapture() };
                }
                view::repaint(window);
            }
            WM_RBUTTONUP => {
                if let Some(line) = self.line_at(view::point(lparam), false) {
                    edit::merge(&mut self.zones, line);
                    view::repaint(window);
                }
            }
            WM_KEYDOWN if wparam as u16 == VK_ESCAPE => close(window),
            WM_KEYDOWN if wparam as u16 == VK_RETURN => {
                self.save();
                close(window);
            }
            // The preview line turns with Shift.
            WM_KEYDOWN | WM_KEYUP if wparam as u16 == VK_SHIFT => view::repaint(window),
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
    fn preview_editor() {
        let grid = Grid {
            name: "Google".into(),
            rows: vec![6573, 3427],
            columns: vec![3380, 3286, 3334],
            cells: vec![vec![0, 2, 4], vec![1, 3, 5]],
            spacing: 0,
            radius: 10,
        };
        let mut editor = Editor {
            monitor: String::new(),
            instance: String::new(),
            work: Rect { left: 0, top: 0, right: 1280, bottom: 720 },
            zones: edit::from_grid(&grid),
            grid,
            mouse: (200, 200),
            dragging: None,
            buttons: Vec::new(),
            scale: 1.0,
        };
        let mut canvas = Canvas::new(1280, 720, 1.0).unwrap();
        editor.paint(std::ptr::null_mut(), &mut canvas);
        canvas.dump(std::path::Path::new("target/preview-editor.raw"), 0x2A2A2E);
        assert_eq!(editor.buttons.len(), 4);
    }
}
