//! The frame shared by our ordinary windows: glass, a title bar that drags, a close button, and
//! widgets that are drawn anew on every paint and remember where they can be clicked.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::canvas::{Align, Canvas, Family, Weight};
use super::view::{self, View};
use super::glass;
use crate::geometry::Rect;

pub const TITLE_HEIGHT: i32 = 44;

pub const WHITE: u32 = 0xFFFF_FFFF;
/// Secondary text.
pub const FAINT: u32 = 0xA6FF_FFFF;
/// Hints and placeholders.
pub const DIM: u32 = 0x73FF_FFFF;
const FILL: u32 = 0x12FF_FFFF;
const FILL_HOVER: u32 = 0x1FFF_FFFF;
const EDGE: u32 = 0x14FF_FFFF;
/// The "accent": a light button with dark text, as the palette's selection is light.
const ACCENT: u32 = 0xEBFF_FFFF;
const ACCENT_HOVER: u32 = 0xFFFF_FFFF;
const ON_ACCENT: u32 = 0xFF1C_1C1F;
const DANGER: u32 = 0xFFC4_2B1C;
const DANGER_HOVER: u32 = 0xFFD8_3B2B;

#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    Normal,
    /// The main action of a page, or the chosen one of several.
    Selected,
    Danger,
    /// No background until hovered.
    Quiet,
}

/// A rectangle in design pixels: left, top, width, height.
#[derive(Clone, Copy)]
pub struct Area(pub i32, pub i32, pub i32, pub i32);

pub struct Ui<'a, A: Clone + PartialEq> {
    pub canvas: &'a mut Canvas,
    hits: &'a mut Vec<(Rect, A)>,
    hover: Option<&'a A>,
}

impl<A: Clone + PartialEq> Ui<'_, A> {
    pub fn rect(&self, area: Area) -> Rect {
        let Area(x, y, w, h) = area;
        let (left, top) = (self.canvas.px(x), self.canvas.px(y));
        Rect { left, top, right: self.canvas.px(x + w), bottom: self.canvas.px(y + h) }
    }

    /// Makes an area clickable. True while the pointer is over it.
    pub fn hotspot(&mut self, area: Area, action: A) -> bool {
        let mut rect = self.rect(area);
        // Only the visible part reacts.
        if let Some(clip) = self.canvas.clip() {
            rect = rect.intersection(&clip);
        }
        if rect.width() <= 0 || rect.height() <= 0 {
            return false;
        }
        let hovered = self.hover == Some(&action);
        self.hits.push((rect, action));
        hovered
    }

    pub fn text(&mut self, area: Area, text: &str, size: i32, color: u32) {
        let rect = self.rect(area);
        self.canvas.text(rect, text, size, false, color, Align::Left);
    }

    pub fn styled(&mut self, area: Area, text: &str, size: i32, weight: Weight, color: u32, align: Align) {
        let rect = self.rect(area);
        self.canvas.styled(rect, text, Family::Ui, size, weight, color, align);
    }

    pub fn glyph(&mut self, area: Area, glyph: char, size: i32, color: u32) {
        let rect = self.rect(area);
        self.canvas.glyph(rect, glyph, size, color);
    }

    pub fn heading(&mut self, area: Area, text: &str) {
        self.styled(area, text, 14, Weight::Semibold, WHITE, Align::Left);
    }

    /// The big title of a page.
    pub fn title(&mut self, area: Area, text: &str) {
        self.styled(area, text, 28, Weight::Semibold, WHITE, Align::Left);
    }

    pub fn panel(&mut self, area: Area, color: u32) {
        let rect = self.rect(area);
        let radius = self.canvas.px(8);
        self.canvas.fill(rect, radius, color);
    }

    /// A group of settings: a slightly lighter, rounded surface with a fine edge.
    pub fn card(&mut self, area: Area) {
        let rect = self.rect(area);
        let radius = self.canvas.px(8);
        self.canvas.fill(rect, radius, 0x0DFF_FFFF);
        self.canvas.stroke(rect, radius, 1, EDGE);
    }

    /// A one-pixel line across `width` at `y`.
    pub fn rule(&mut self, x: i32, y: i32, width: i32) {
        let mut rect = self.rect(Area(x, y, width, 0));
        rect.bottom = rect.top + 1;
        self.canvas.fill(rect, 0, 0x12FF_FFFF);
    }

    fn surface(&mut self, area: Area, style: Style, hovered: bool) -> u32 {
        let rect = self.rect(area);
        let radius = self.canvas.px(6);
        let (fill, text) = match style {
            Style::Danger => (if hovered { DANGER_HOVER } else { DANGER }, WHITE),
            Style::Selected => (if hovered { ACCENT_HOVER } else { ACCENT }, ON_ACCENT),
            Style::Normal => (if hovered { FILL_HOVER } else { FILL }, WHITE),
            Style::Quiet => (if hovered { FILL_HOVER } else { 0 }, WHITE),
        };
        if fill != 0 {
            self.canvas.fill(rect, radius, fill);
        }
        if style == Style::Normal {
            self.canvas.stroke(rect, radius, 1, EDGE);
        }
        text
    }

    pub fn button(&mut self, area: Area, label: &str, style: Style, action: A) {
        let hovered = self.hotspot(area, action);
        let color = self.surface(area, style, hovered);
        let rect = self.rect(area);
        self.canvas.text(rect, label, 13, false, color, Align::Center);
    }

    /// A button with an icon before its label.
    pub fn icon_button(&mut self, area: Area, glyph: char, label: &str, style: Style, action: A) {
        let hovered = self.hotspot(area, action);
        let color = self.surface(area, style, hovered);
        let Area(x, y, w, h) = area;
        if label.is_empty() {
            self.glyph(area, glyph, 14, color);
            return;
        }
        let text = self.canvas.text_width(label, 13, false);
        let content = 16 + 8 + (text as f32 / self.canvas.scale).ceil() as i32;
        let left = x + (w - content).max(0) / 2;
        self.glyph(Area(left, y, 16, h), glyph, 14, color);
        let rect = self.rect(Area(left + 24, y, w - (left - x) - 24, h));
        self.canvas.text(rect, label, 13, false, color, Align::Left);
    }

    /// An on/off switch, 40×20, as in Windows 11.
    pub fn switch(&mut self, x: i32, y: i32, on: bool, action: A) {
        let area = Area(x, y, 40, 20);
        let hovered = self.hotspot(area, action);
        let track = self.rect(area);
        let radius = self.canvas.px(10);
        if on {
            self.canvas.fill(track, radius, if hovered { ACCENT_HOVER } else { ACCENT });
            let knob = self.rect(Area(x + 23, y + 3, 14, 14));
            let round = self.canvas.px(7);
            self.canvas.fill(knob, round, ON_ACCENT);
        } else {
            self.canvas.fill(track, radius, if hovered { 0x1AFF_FFFF } else { 0x0AFF_FFFF });
            self.canvas.stroke(track, radius, 1, 0x99FF_FFFF);
            let knob = self.rect(Area(x + 5, y + 5, 10, 10));
            let round = self.canvas.px(5);
            self.canvas.fill(knob, round, 0xCCFF_FFFF);
        }
    }

    /// Choices side by side in one frame; the chosen one is light.
    pub fn segmented(&mut self, area: Area, choices: &[(&str, bool, A)]) {
        let Area(x, y, w, h) = area;
        let rect = self.rect(area);
        let radius = self.canvas.px(6);
        self.canvas.fill(rect, radius, FILL);
        self.canvas.stroke(rect, radius, 1, EDGE);
        let part = w / choices.len().max(1) as i32;
        for (i, (label, chosen, action)) in choices.iter().enumerate() {
            let piece = Area(x + i as i32 * part + 2, y + 2, part - 4, h - 4);
            let hovered = self.hotspot(piece, action.clone());
            let style = if *chosen { Style::Selected } else { Style::Quiet };
            let color = self.surface(piece, style, hovered);
            let rect = self.rect(piece);
            self.canvas.text(rect, label, 13, false, color, Align::Center);
        }
    }

    /// Keys of a combination as little caps ("Ctrl" "Alt" "1"), right-aligned to `right`, centred on
    /// `middle`. Returns the left edge.
    pub fn keycaps(&mut self, right: i32, middle: i32, combination: &str, dark: bool) -> i32 {
        let mut x = right;
        for key in combination.split('+').rev() {
            let label = cap_label(key);
            let width = self.cap_width(label);
            x -= width;
            let cap = Area(x, middle - 12, width, 24);
            let rect = self.rect(cap);
            let radius = self.canvas.px(4);
            let (fill, edge, color) = if dark { (0x1A1C_1C1F, 0x331C_1C1F, ON_ACCENT) } else { (0x1AFF_FFFF, 0x26FF_FFFF, WHITE) };
            self.canvas.fill(rect, radius, fill);
            self.canvas.stroke(rect, radius, 1, edge);
            self.canvas.styled(rect, label, Family::Ui, 12, Weight::Semibold, color, Align::Center);
            x -= 4;
        }
        x + 4
    }

    /// How wide `keycaps` draws the combination.
    pub fn keycaps_width(&mut self, combination: &str) -> i32 {
        let caps: Vec<&str> = combination.split('+').map(cap_label).collect();
        caps.iter().map(|label| self.cap_width(label) + 4).sum::<i32>() - 4
    }

    fn cap_width(&mut self, label: &str) -> i32 {
        let text = (self.canvas.styled_width(label, 12, Weight::Semibold) as f32 / self.canvas.scale).ceil() as i32;
        (text + 16).max(26)
    }

    /// An entry of a side navigation: icon, label, and a light bar when it is the current one.
    pub fn nav(&mut self, area: Area, glyph: char, label: &str, current: bool, action: A) {
        let hovered = self.hotspot(area, action);
        let rect = self.rect(area);
        let radius = self.canvas.px(6);
        if current || hovered {
            self.canvas.fill(rect, radius, if current { 0x17FF_FFFF } else { 0x0DFF_FFFF });
        }
        let Area(x, y, w, h) = area;
        if current {
            let bar = self.rect(Area(x, y + h / 2 - 8, 3, 16));
            let round = self.canvas.px(2);
            self.canvas.fill(bar, round, WHITE);
        }
        self.glyph(Area(x + 12, y, 20, h), glyph, 16, WHITE);
        self.styled(Area(x + 44, y, w - 48, h), label, 14, Weight::Normal, WHITE, Align::Left);
    }

    /// A row of a card: icon, title and description on the left. Returns the vertical middle.
    pub fn row(&mut self, area: Area, glyph: Option<char>, title: &str, description: &str, description_color: u32) -> i32 {
        let Area(x, y, w, h) = area;
        let mut left = x + 16;
        if let Some(glyph) = glyph {
            self.glyph(Area(left, y, 20, h), glyph, 18, WHITE);
            left += 36;
        }
        let width = w - (left - x) - 16;
        if description.is_empty() {
            self.text(Area(left, y, width, h), title, 14, WHITE);
        } else {
            self.text(Area(left, y + h / 2 - 20, width, 22), title, 14, WHITE);
            self.text(Area(left, y + h / 2 + 1, width, 18), description, 12, description_color);
        }
        y + h / 2
    }
}

/// A button that must be pressed twice. The second press counts only once the first one's "sure?" can
/// have been read: both halves of a double-click, however fast one keeps clicking, never confirm.
pub struct Confirm<T: PartialEq> {
    armed: Option<(T, Instant)>,
}

impl<T: PartialEq> Default for Confirm<T> {
    fn default() -> Self {
        Confirm { armed: None }
    }
}

impl<T: PartialEq> Confirm<T> {
    pub fn is_armed(&self, what: &T) -> bool {
        self.armed.as_ref().is_some_and(|(armed, _)| armed == what)
    }

    /// True when this press confirms the action.
    pub fn press(&mut self, what: T) -> bool {
        // SAFETY: no preconditions.
        let double = Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }));
        self.press_at(what, Instant::now(), double)
    }

    fn press_at(&mut self, what: T, now: Instant, double: Duration) -> bool {
        let confirmed = self.armed.as_ref().is_some_and(|(armed, at)| *armed == what && now.duration_since(*at) > double);
        self.armed = if confirmed { None } else { Some((what, now)) };
        confirmed
    }

    #[cfg(test)]
    pub fn armed(what: T) -> Self {
        Confirm { armed: Some((what, Instant::now())) }
    }

    pub fn reset(&mut self) {
        self.armed = None;
    }
}

pub trait Panel: 'static {
    type Action: Clone + PartialEq;
    fn title(&self) -> String;
    /// Whether the title is written in the title bar; a panel that shows its own name says no.
    fn caption(&self) -> bool {
        true
    }
    /// Draws the content under the title bar. The window is `width`×`height` design pixels.
    fn draw(&mut self, ui: &mut Ui<Self::Action>, width: i32, height: i32);
    fn act(&mut self, window: HWND, action: Self::Action);
    /// Keys, characters, the wheel and anything else; Some when handled.
    fn message(&mut self, _window: HWND, _msg: u32, _wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
        None
    }
}

#[derive(Clone, PartialEq)]
enum Hit<A> {
    Close,
    Inner(A),
}

struct Frame<P: Panel> {
    panel: P,
    hits: Vec<(Rect, Hit<P::Action>)>,
    hover: Option<Hit<P::Action>>,
    width: i32,
    height: i32,
    /// Physical pixels per design pixel, as last painted.
    scale: f32,
}

/// What a key cap says for a key of a combination.
fn cap_label(key: &str) -> &str {
    match key {
        "Space" => "Пробел",
        "PageUp" => "PgUp",
        "PageDown" => "PgDn",
        other => other,
    }
}

/// The monitor's scale, or less when `design` would not fit into `size` pixels.
fn fitting_scale(scale: f32, size: (i32, i32), design: (i32, i32)) -> f32 {
    scale.min(size.0 as f32 / design.0 as f32).min(size.1 as f32 / design.1 as f32)
}

impl<P: Panel> Frame<P> {
    fn hit(&self, x: i32, y: i32) -> Option<Hit<P::Action>> {
        // The last drawn lies on top.
        self.hits.iter().rev().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|h| h.1.clone())
    }
}

impl<P: Panel> View for Frame<P> {
    fn paint(&mut self, _window: HWND, canvas: &mut Canvas) {
        let (width, height) = (self.width, self.height);
        // On a narrow screen the window got less than it asked for: draw smaller, so nothing is cut off.
        canvas.scale = fitting_scale(canvas.scale, canvas.size(), (width, height));
        self.scale = canvas.scale;
        let whole = Rect { left: 0, top: 0, right: canvas.px(width), bottom: canvas.px(height) };
        let radius = canvas.px(8);
        canvas.stroke(whole, radius, 1, 0x42FF_FFFF);
        if self.panel.caption() {
            let title = Rect { left: canvas.px(16), top: 0, right: canvas.px(width - 60), bottom: canvas.px(36) };
            canvas.text(title, &self.panel.title(), 12, false, FAINT, Align::Left);
        }

        self.hits.clear();
        let mut inner: Vec<(Rect, P::Action)> = Vec::new();
        {
            let hover = match &self.hover {
                Some(Hit::Inner(action)) => Some(action),
                _ => None,
            };
            let mut ui = Ui { canvas, hits: &mut inner, hover };
            self.panel.draw(&mut ui, width, height);
        }
        self.hits.extend(inner.into_iter().map(|(r, a)| (r, Hit::Inner(a))));

        canvas.set_clip(None);
        // As in Windows 11: a wide button in the corner that turns red.
        let close = Rect { left: canvas.px(width - 46), top: 0, right: canvas.px(width), bottom: canvas.px(32) };
        if self.hover == Some(Hit::Close) {
            canvas.fill(close, 0, DANGER);
        }
        canvas.glyph(close, '\u{E8BB}', 10, WHITE);
        self.hits.push((close, Hit::Close));
    }

    fn message(&mut self, window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            // The title bar moves the window, except where something can be clicked.
            WM_NCHITTEST => {
                let (x, y) = view::point(lparam);
                let mut at = POINT { x, y };
                // SAFETY: a valid point.
                unsafe { ScreenToClient(window, &mut at) };
                let in_title = at.y < (TITLE_HEIGHT as f32 * self.scale) as i32;
                Some(if in_title && self.hit(at.x, at.y).is_none() { HTCAPTION } else { HTCLIENT } as LRESULT)
            }
            WM_MOUSEMOVE => {
                let (x, y) = view::point(lparam);
                let hover = self.hit(x, y);
                if hover != self.hover {
                    self.hover = hover;
                    view::repaint(window);
                }
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: window,
                    dwHoverTime: 0,
                };
                // SAFETY: a valid structure; asks for WM_MOUSELEAVE.
                unsafe { TrackMouseEvent(&mut track) };
                self.panel.message(window, msg, wparam, lparam).or(Some(0))
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                self.hover = None;
                view::repaint(window);
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = view::point(lparam);
                match self.hit(x, y) {
                    // SAFETY: posted, so the window dies outside its own handler.
                    Some(Hit::Close) => unsafe {
                        PostMessageW(window, WM_CLOSE, 0, 0);
                    },
                    Some(Hit::Inner(action)) => {
                        self.panel.act(window, action);
                        view::repaint(window);
                    }
                    None => {}
                }
                self.panel.message(window, msg, wparam, lparam).or(Some(0))
            }
            WM_DPICHANGED => {
                // SAFETY: lparam points to the suggested rectangle.
                unsafe {
                    let r = &*(lparam as *const RECT);
                    SetWindowPos(window, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER);
                }
                view::repaint(window);
                Some(0)
            }
            _ => {
                if let Some(result) = self.panel.message(window, msg, wparam, lparam) {
                    return Some(result);
                }
                if msg == WM_KEYDOWN && wparam as u16 == VK_ESCAPE {
                    // SAFETY: as above.
                    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
                    return Some(0);
                }
                None
            }
        }
    }
}

/// Opens a window of `width`×`height` design pixels in the middle of the monitor under the cursor.
pub fn open<P: Panel>(panel: P, width: i32, height: i32) -> HWND {
    let (work, scale) = view::monitor_under_cursor();
    let px = |v: i32| (v as f32 * scale).round() as i32;
    let (w, h) = (px(width).min(work.width()), px(height).min(work.height()));
    let (left, top) = (work.left + (work.width() - w) / 2, work.top + (work.height() - h) / 2);
    let title = panel.title();
    let frame = Frame { panel, hits: Vec::new(), hover: None, width, height, scale };
    let window = view::create(
        Rc::new(RefCell::new(frame)),
        &title,
        WS_EX_APPWINDOW,
        WS_POPUP,
        Rect { left, top, right: left + w, bottom: top + h },
    );
    if !window.is_null() {
        glass::apply(window, glass::tint(crate::settings::load().glass), glass::BORDER_NONE);
        show(window);
    }
    window
}

pub fn show(window: HWND) {
    // SAFETY: our own window.
    unsafe {
        ShowWindow(window, if IsIconic(window) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(window);
        SetFocus(window);
    }
}

/// Draws a panel off screen into `path`, for looking at it (see tools/preview.py).
#[cfg(test)]
pub fn preview<P: Panel>(panel: &mut P, width: i32, height: i32, path: &str) {
    let mut canvas = Canvas::new(width * 3 / 2, height * 3 / 2, 1.5).unwrap();
    let mut hits = Vec::new();
    let title = panel.title();
    if panel.caption() {
        let name = Rect { left: canvas.px(16), top: 0, right: width, bottom: canvas.px(36) };
        canvas.text(name, &title, 12, false, FAINT, Align::Left);
    }
    panel.draw(&mut Ui { canvas: &mut canvas, hits: &mut hits, hover: None }, width, height);
    canvas.dump(std::path::Path::new(path), 0x2A2A2E);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_double_click_does_not_confirm() {
        let (start, double) = (Instant::now(), Duration::from_millis(500));
        let at = |ms| start + Duration::from_millis(ms);
        let mut confirm = Confirm::default();
        assert!(!confirm.press_at(1, at(0), double));
        assert!(!confirm.press_at(1, at(150), double), "second half of a double-click");
        assert!(!confirm.press_at(1, at(600), double), "still clicking fast");
        assert!(confirm.press_at(1, at(1200), double));
        assert!(!confirm.press_at(2, at(2000), double), "another button starts over");
        assert!(!confirm.press_at(1, at(3000), double));
    }

    #[test]
    fn a_narrow_window_is_drawn_smaller() {
        assert_eq!(fitting_scale(1.0, (880, 640), (880, 640)), 1.0);
        assert_eq!(fitting_scale(1.5, (1320, 960), (880, 640)), 1.5);
        assert!(fitting_scale(1.5, (1080, 960), (880, 640)) < 1.23);
    }
}
