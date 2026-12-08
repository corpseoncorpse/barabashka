//! Zones as in FancyZones: hold Shift while dragging a window (by its title bar or with Alt) to see
//! them, release over one to fill it. Ctrl stretches the selection over several. Win+PageUp/PageDown
//! switches between the windows in one zone.
//!
//! Everything runs on the main thread. Between drags there is only a WinEvent subscription; the
//! 16 ms timer exists while a window is being dragged.
//!
//! Windows calls here may dispatch other messages before returning, so `STATE` is never borrowed
//! across a call that touches another application's window.

mod config;
mod edit;
mod editor;
mod layout;
mod monitors;
mod overlay;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::{Point, Rect};
use crate::settings::{Glass, Settings};

/// A window's own move loop started / ended (the window is in wparam).
const WM_MOVE_STARTED: u32 = WM_APP + 20;
const WM_MOVE_ENDED: u32 = WM_APP + 21;
const TIMER_DRAG: usize = 1;
const TIMER_DISPLAY: usize = 2;
const HOTKEY_PREVIOUS: i32 = 1;
const HOTKEY_NEXT: i32 = 2;

/// Where a window was put, to switch between neighbours and to put it back after a display change.
#[derive(Clone)]
struct Placement {
    monitor: String,
    instance: String,
    zones: Vec<usize>,
}

struct Session {
    window: usize,
    shown: Option<Shown>,
}

struct Shown {
    monitor: usize,
    placement: Placement,
    rects: Vec<Rect>,
    radius: i32,
    /// The first selection since Ctrl was pressed.
    anchor: Option<Vec<usize>>,
    overlay: overlay::Overlay,
}

#[derive(Default)]
struct State {
    glass: Glass,
    config: config::Config,
    session: Option<Session>,
    placed: HashMap<usize, Placement>,
}

thread_local! {
    static MAIN: Cell<usize> = const { Cell::new(0) };
    static EVENT_HOOK: Cell<usize> = const { Cell::new(0) };
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Applies the settings; called at start and whenever they change.
pub fn configure(main: HWND, settings: &Settings) {
    MAIN.set(main as usize);
    STATE.with_borrow_mut(|state| {
        state.glass = settings.glass;
        state.session = None;
        if settings.zones {
            state.config = config::load();
        }
    });

    let hook = EVENT_HOOK.get();
    // SAFETY: the hook and the hotkeys belong to this thread and window.
    unsafe {
        if settings.zones && hook == 0 {
            let hook = SetWinEventHook(
                EVENT_SYSTEM_MOVESIZESTART,
                EVENT_SYSTEM_MOVESIZEEND,
                null_mut(),
                Some(on_move_size),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            EVENT_HOOK.set(hook as usize);
            // Another program may hold these; zones still work without them.
            RegisterHotKey(main, HOTKEY_PREVIOUS, MOD_WIN | MOD_NOREPEAT, u32::from(VK_PRIOR));
            RegisterHotKey(main, HOTKEY_NEXT, MOD_WIN | MOD_NOREPEAT, u32::from(VK_NEXT));
        } else if !settings.zones && hook != 0 {
            UnhookWinEvent(hook as HWINEVENTHOOK);
            EVENT_HOOK.set(0);
            UnregisterHotKey(main, HOTKEY_PREVIOUS);
            UnregisterHotKey(main, HOTKEY_NEXT);
            KillTimer(main, TIMER_DRAG);
        }
    }
}

fn enabled() -> bool {
    EVENT_HOOK.get() != 0
}

/// Timer, hotkey and display messages of the main window. True when handled.
pub fn handle_message(msg: u32, wparam: WPARAM, _lparam: LPARAM) -> bool {
    match msg {
        WM_MOVE_STARTED => {
            if !is_resizing(wparam as HWND) {
                begin(wparam as HWND);
            }
        }
        WM_MOVE_ENDED => end(wparam as HWND),
        WM_TIMER if wparam == TIMER_DRAG => tick(),
        WM_TIMER if wparam == TIMER_DISPLAY => {
            // SAFETY: our own timer.
            unsafe { KillTimer(MAIN.get() as HWND, TIMER_DISPLAY) };
            put_back_all();
        }
        WM_HOTKEY if wparam == HOTKEY_PREVIOUS as usize => switch_window(false),
        WM_HOTKEY if wparam == HOTKEY_NEXT as usize => switch_window(true),
        // Monitors or the work area changed: wait for things to settle, then put windows back.
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE if msg == WM_DISPLAYCHANGE || wparam == SPI_SETWORKAREA as usize => {
            if enabled() {
                // SAFETY: our own timer; setting it again restarts the countdown.
                unsafe { SetTimer(MAIN.get() as HWND, TIMER_DISPLAY, 1000, None) };
            }
        }
        _ => return false,
    }
    true
}

unsafe extern "system" fn on_move_size(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW || window.is_null() {
        return;
    }
    // Only queued here: this callback can arrive in the middle of another Windows call of ours, and
    // handling start and end through the queue keeps them in order.
    let msg = if event == EVENT_SYSTEM_MOVESIZESTART { WM_MOVE_STARTED } else { WM_MOVE_ENDED };
    // SAFETY: posting to our own window.
    unsafe { PostMessageW(MAIN.get() as HWND, msg, window as WPARAM, 0) };
}

/// The same event announces moving and resizing; the spot under the cursor tells them apart.
fn is_resizing(window: HWND) -> bool {
    let mut cursor = POINT { x: 0, y: 0 };
    let mut hit = 0usize;
    // SAFETY: valid out pointers; the timeout keeps a hung window from stalling us.
    unsafe {
        GetCursorPos(&mut cursor);
        let at = ((cursor.x as u16 as u32) | ((cursor.y as u16 as u32) << 16)) as LPARAM;
        SendMessageTimeoutW(window, WM_NCHITTEST, 0, at, SMTO_ABORTIFHUNG, 50, &mut hit);
    }
    (HTLEFT..=HTBOTTOMRIGHT).contains(&(hit as u32))
}

/// Only ordinary resizable windows go into zones.
fn can_be_placed(window: HWND) -> bool {
    // SAFETY: read-only queries.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        style & WS_THICKFRAME != 0 && ex_style & WS_EX_TOOLWINDOW == 0
    }
}

/// A window started moving (title bar or Alt-drag).
pub fn begin(window: HWND) {
    if !enabled() || !can_be_placed(window) {
        return;
    }
    STATE.with_borrow_mut(|state| state.session = Some(Session { window: window as usize, shown: None }));
    // SAFETY: our own timer.
    unsafe { SetTimer(MAIN.get() as HWND, TIMER_DRAG, 16, None) };
    tick();
}

/// Follows the cursor: shows, updates or hides the zones according to Shift and Ctrl.
pub fn tick() {
    let down = |key: u16| (unsafe { GetAsyncKeyState(i32::from(key)) }) < 0;
    let (shift, ctrl, alt) = (down(VK_SHIFT), down(VK_CONTROL), down(VK_MENU));
    let mut cursor = POINT { x: 0, y: 0 };
    // SAFETY: a valid out pointer.
    unsafe { GetCursorPos(&mut cursor) };
    let at = Point { x: cursor.x, y: cursor.y };

    let mut first_shown_with_alt = false;
    STATE.with(|state| {
        let Ok(mut state) = state.try_borrow_mut() else { return };
        let State { glass, config, session, .. } = &mut *state;
        let Some(session) = session else { return };
        if !shift {
            session.shown = None;
            return;
        }
        let Some(monitor) = monitors::at(at) else { return };
        if session.shown.as_ref().is_none_or(|s| s.monitor != monitor.handle) {
            first_shown_with_alt = alt && session.shown.is_none();
            session.shown = None; // the old rectangles go before new ones appear
            let grid = config.layout_for(&monitor.name, &monitor.instance, monitor.vertical());
            let rects = grid.zones(monitor.work_area);
            let overlay = overlay::Overlay::show(&rects, session.window as HWND, *glass);
            session.shown = Some(Shown {
                monitor: monitor.handle,
                placement: Placement { monitor: monitor.name, instance: monitor.instance, zones: Vec::new() },
                rects,
                radius: grid.radius,
                anchor: None,
                overlay,
            });
        }
        let Some(shown) = &mut session.shown else { return };
        let under = layout::zones_at(&shown.rects, at, shown.radius);
        let chosen = if ctrl {
            let anchor = shown.anchor.get_or_insert_with(|| under.clone());
            layout::spanning(&shown.rects, anchor, &under)
        } else {
            shown.anchor = None;
            under
        };
        shown.overlay.select(&chosen);
        shown.placement.zones = chosen;
    });

    // Alt+Shift released on its own switches the keyboard language; a harmless key in between stops that.
    if first_shown_with_alt {
        crate::drag::suppress_menu();
    }
}

/// A move or resize ended: put the window into the selected zones, if any.
pub fn end(window: HWND) {
    if STATE.with_borrow(|s| s.session.as_ref().is_none_or(|s| s.window != window as usize)) {
        // Resized by hand: it has left its zone, and a display change mustn't pull it back.
        STATE.with_borrow_mut(|s| s.placed.remove(&(window as usize)));
        return;
    }
    tick();
    // SAFETY: our own timer.
    unsafe { KillTimer(MAIN.get() as HWND, TIMER_DRAG) };

    let target = STATE.with_borrow_mut(|state| {
        let shown = state.session.take().and_then(|s| s.shown);
        let chosen = shown.and_then(|s| Some((layout::union(&s.rects, &s.placement.zones)?, s.placement)));
        match &chosen {
            Some((_, placement)) => state.placed.insert(window as usize, placement.clone()),
            None => state.placed.remove(&(window as usize)),
        };
        chosen.map(|(rect, _)| rect)
    });
    if let Some(rect) = target {
        place(window, rect);
    }
}

/// A monitor and its layout, for the settings window.
pub struct MonitorInfo {
    pub name: String,
    pub instance: String,
    pub width: i32,
    pub height: i32,
    pub layout: String,
    pub zones: usize,
    /// The zones, from the work area's top left corner.
    pub rects: Vec<Rect>,
}

/// Zones of a typical layout, for pictures of the settings.
#[cfg(test)]
pub fn preview_rects() -> Vec<Rect> {
    let grid = layout::Grid {
        name: String::new(),
        rows: vec![6573, 3427],
        columns: vec![3380, 3286, 3334],
        cells: vec![vec![0, 2, 4], vec![1, 3, 5]],
        spacing: 0,
        radius: 0,
    };
    grid.zones(Rect { left: 0, top: 0, right: 2560, bottom: 1400 })
}

pub fn monitor_list() -> Vec<MonitorInfo> {
    let config = config::load();
    monitors::all()
        .into_iter()
        .map(|m| {
            let grid = config.layout_for(&m.name, &m.instance, m.vertical());
            let area = m.work_area;
            MonitorInfo {
                rects: grid.zones(area).into_iter().map(|r| r.offset(-area.left, -area.top)).collect(),
                width: m.work_area.width(),
                height: m.work_area.height(),
                zones: grid.zones(m.work_area).len(),
                layout: grid.name,
                name: m.name,
                instance: m.instance,
            }
        })
        .collect()
}

pub use editor::open as open_editor;

/// The zones of the monitor at `at`, for the tests with real input.
#[cfg(test)]
pub fn zones_for_test(at: Point) -> Vec<Rect> {
    let monitor = monitors::at(at).unwrap();
    config::load().layout_for(&monitor.name, &monitor.instance, monitor.vertical()).zones(monitor.work_area)
}

/// Makes the visible frame of the window fill `target`.
fn place(window: HWND, target: Rect) {
    // SAFETY: calls on another application's window; if it is gone they just fail.
    unsafe {
        if IsHungAppWindow(window) != 0 {
            return;
        }
        if IsZoomed(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        // Twice: moving to a monitor with other scaling changes the size of the invisible borders.
        for _ in 0..2 {
            let mut outer: RECT = std::mem::zeroed();
            let mut visible: RECT = std::mem::zeroed();
            let has_frame = GetWindowRect(window, &mut outer) != 0
                && DwmGetWindowAttribute(
                    window,
                    DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                    (&raw mut visible).cast(),
                    size_of::<RECT>() as u32,
                ) == 0;
            let (left, top, right, bottom) = if has_frame {
                (visible.left - outer.left, visible.top - outer.top, outer.right - visible.right, outer.bottom - visible.bottom)
            } else {
                (0, 0, 0, 0)
            };
            SetWindowPos(
                window,
                null_mut(),
                target.left - left,
                target.top - top,
                target.width() + left + right,
                target.height() + top + bottom,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

/// Win+PageDown / PageUp: the next window sharing a zone with the active one.
fn switch_window(forward: bool) {
    // SAFETY: no preconditions.
    let active = unsafe { GetForegroundWindow() } as usize;
    let next = STATE.with_borrow_mut(|state| {
        // SAFETY: read-only queries.
        state.placed.retain(|&w, _| unsafe { IsWindow(w as HWND) } != 0);
        let here = state.placed.get(&active)?.clone();
        let mut group: Vec<usize> = state
            .placed
            .iter()
            .filter(|(_, p)| p.monitor == here.monitor && p.instance == here.instance)
            .filter(|(_, p)| p.zones.iter().any(|z| here.zones.contains(z)))
            .map(|(&w, _)| w)
            // SAFETY: read-only queries.
            .filter(|&w| unsafe { IsWindowVisible(w as HWND) != 0 && IsIconic(w as HWND) == 0 })
            .collect();
        group.sort_unstable();
        let index = group.iter().position(|&w| w == active)?;
        let step = if forward { 1 } else { group.len() - 1 };
        Some(group[(index + step) % group.len()])
    });
    if let Some(window) = next.filter(|&w| w != active) {
        // SAFETY: allowed because the hotkey press is ours.
        unsafe { SetForegroundWindow(window as HWND) };
    }
}

/// After monitors changed, windows return to their zones where their monitor is still there.
fn put_back_all() {
    let moves: Vec<(usize, Rect)> = STATE.with_borrow_mut(|state| {
        // SAFETY: read-only queries.
        state.placed.retain(|&w, _| unsafe { IsWindow(w as HWND) } != 0);
        // Minimized, maximized and Win+arrow-snapped windows are left alone: Windows looks after them.
        // SAFETY: read-only queries.
        let untouched = |w: usize| unsafe {
            IsIconic(w as HWND) != 0 || IsZoomed(w as HWND) != 0 || IsWindowArranged(w as HWND) != 0
        };
        state
            .placed
            .iter()
            .filter(|&(&w, _)| !untouched(w))
            .filter_map(|(&window, p)| {
                let monitor = monitors::by_id(&p.monitor, &p.instance)?;
                let grid = state.config.layout_for(&p.monitor, &p.instance, monitor.vertical());
                Some((window, layout::union(&grid.zones(monitor.work_area), &p.zones)?))
            })
            .collect()
    });
    for (window, rect) in moves {
        place(window as HWND, rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizing_takes_a_window_out_of_its_zone() {
        let placement = Placement { monitor: String::new(), instance: String::new(), zones: vec![0] };
        STATE.with_borrow_mut(|s| s.placed.insert(77, placement));
        end(77 as HWND); // a move or resize that was not a zone drag
        assert!(STATE.with_borrow(|s| s.placed.is_empty()));
    }
}
