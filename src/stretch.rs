//! Games down to the bottom of the screen. When the window of a chosen program (Roblox, say) is
//! maximized, it also takes the strip Windows keeps for the taskbar, which here is a floating island
//! with empty space beside it. The taskbar stays visible on top of the game, unlike in real full
//! screen, and the window stays maximized: its buttons, double click on the title and Win+Down work
//! as always.
//!
//! Only the taskbar's side is taken: other bars that keep a strip of the screen (yasb on top, say)
//! stay visible.
//!
//! Windows keeps a maximized window to the work area, and moving it beyond is undone. So for a moment
//! the work area takes in the taskbar's strip, the window is grown, and the work area is put back: the
//! window keeps its size, other windows never notice. Should something make Windows lay the window out
//! again (another monitor, the taskbar moved, a screenshot), it comes back to the work area and is
//! grown again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::Rect;

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// A window is being grown: the work area is the whole monitor until it is done.
static GROWING: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct State {
    hook: usize,
    /// File names of the programs, in lower case ("robloxplayerbeta.exe").
    programs: Vec<String>,
    /// Program file names by process id, as far as they were looked up.
    names: HashMap<u32, Option<String>>,
}

/// Starts or stops watching windows; `programs` are file names such as "RobloxPlayerBeta.exe".
pub fn configure(programs: &[String]) {
    let programs: Vec<String> = programs.iter().map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect();
    let watch = !programs.is_empty();
    STATE.with_borrow_mut(|state| {
        state.programs = programs;
        // SAFETY: an out-of-context hook, called on this thread's message loop; removed with its handle.
        unsafe {
            if watch && state.hook == 0 {
                state.hook = SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    null_mut(),
                    Some(on_event),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                ) as usize;
            } else if !watch && state.hook != 0 {
                UnhookWinEvent(state.hook as HWINEVENTHOOK);
                state.hook = 0;
            }
        }
    });
    if watch {
        // A game already open and maximized.
        unsafe extern "system" fn each(window: HWND, _: LPARAM) -> i32 {
            check(window);
            1
        }
        // SAFETY: the callback only runs during this call.
        unsafe { EnumWindows(Some(each), 0) };
    }
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, _: u32, window: HWND, object: i32, child: i32, _: u32, _: u32) {
    // Only whole windows: the cursor and the caret move too, and much more often.
    if object == OBJID_WINDOW && child == CHILDID_SELF as i32 && !window.is_null() {
        check(window);
    }
}

fn window_rect(window: HWND) -> Option<Rect> {
    let mut rect: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer; fails for a window that is gone.
    (unsafe { GetWindowRect(window, &mut rect) } != 0).then(|| to_rect(rect))
}

/// Looks at a window that moved, was maximized or appeared.
fn check(window: HWND) {
    // SAFETY: queries on a window that may be gone; they then fail harmlessly.
    let ready = unsafe { GetAncestor(window, GA_ROOT) == window && IsWindowVisible(window) != 0 && IsZoomed(window) != 0 };
    if !ready || GROWING.load(Ordering::Acquire) {
        return;
    }
    let Some(rect) = window_rect(window) else { return };
    let Some((work, grown)) = areas_of(window) else { return };
    // Grown already, or nothing to grow into.
    if work == grown || rect.covers(&grown) || !STATE.with_borrow_mut(|state| listed(state, window)) {
        return;
    }
    grow(window);
}

/// The work area of the window's monitor, and that work area with the taskbar's strip taken in.
fn areas_of(window: HWND) -> Option<(Rect, Rect)> {
    let (monitor, work) = monitor_of(window)?;
    Some((work, taskbar_side(monitor, work, &taskbars()).map_or(work, |side| take_in(work, monitor, side))))
}

/// Grows the maximized window over the taskbar's strip while the work area takes it in. On a thread of
/// its own, so that a game busy loading cannot hold up the main one.
///
/// Moves of the window while it grows are not looked at (they are its own), so should Windows lay it
/// out again meanwhile (a screenshot, a bar that came back), that would go unseen: it is looked at once
/// more after a moment, and grown again if it has to.
fn grow(window: HWND) {
    if GROWING.swap(true, Ordering::AcqRel) {
        return;
    }
    let window = window as usize;
    std::thread::spawn(move || {
        let window = window as HWND;
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(250));
            }
            // SAFETY: queries on a window that may be gone; they then fail harmlessly.
            if unsafe { IsWindow(window) == 0 || IsZoomed(window) == 0 } {
                break;
            }
            let (Some(rect), Some((work, grown))) = (window_rect(window), areas_of(window)) else { break };
            if work == grown || rect.covers(&grown) {
                break;
            }
            let target = stretch_over(rect, work, grown);
            set_work_area(grown);
            // SAFETY: posted to the window's own thread; a window that is gone just ignores it.
            unsafe {
                SetWindowPos(
                    window,
                    null_mut(),
                    target.left,
                    target.top,
                    target.width(),
                    target.height(),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
                );
            }
            // Until the window has its size, a second at most.
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(20));
                if window_rect(window).is_none_or(|rect| rect == target) {
                    break;
                }
            }
            set_work_area(work);
        }
        GROWING.store(false, Ordering::Release);
    });
}

/// Which side of the monitor a strip of the taskbar keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

/// Where the taskbars are: the main one and those of the other monitors.
fn taskbars() -> Vec<Rect> {
    let mut found = Vec::new();
    for class in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let class: Vec<u16> = class.encode_utf16().chain([0]).collect();
        let mut window: HWND = null_mut();
        loop {
            // SAFETY: a nul-terminated class name; the windows found are only queried.
            window = unsafe { FindWindowExW(null_mut(), window, class.as_ptr(), std::ptr::null()) };
            if window.is_null() {
                break;
            }
            if unsafe { IsWindowVisible(window) } != 0 {
                found.extend(window_rect(window));
            }
        }
    }
    found
}

/// The side of the monitor whose strip of the work area a taskbar keeps, if one does.
fn taskbar_side(monitor: Rect, work: Rect, taskbars: &[Rect]) -> Option<Side> {
    taskbars.iter().find_map(|bar| {
        let on = bar.intersection(&monitor);
        if on.width() <= 0 || on.height() <= 0 {
            return None;
        }
        let side = if on.width() >= on.height() {
            if on.top + on.height() / 2 < monitor.top + monitor.height() / 2 { Side::Top } else { Side::Bottom }
        } else if on.left + on.width() / 2 < monitor.left + monitor.width() / 2 {
            Side::Left
        } else {
            Side::Right
        };
        // An auto-hidden taskbar keeps no strip.
        let keeps = match side {
            Side::Left => work.left > monitor.left,
            Side::Top => work.top > monitor.top,
            Side::Right => work.right < monitor.right,
            Side::Bottom => work.bottom < monitor.bottom,
        };
        keeps.then_some(side)
    })
}

/// The work area with the strip on `side` taken in, up to the edge of the monitor.
fn take_in(work: Rect, monitor: Rect, side: Side) -> Rect {
    match side {
        Side::Left => Rect { left: monitor.left, ..work },
        Side::Top => Rect { top: monitor.top, ..work },
        Side::Right => Rect { right: monitor.right, ..work },
        Side::Bottom => Rect { bottom: monitor.bottom, ..work },
    }
}

/// Sets the work area of the monitor the rectangle is on, telling no one: windows stay as they are.
fn set_work_area(area: Rect) {
    let mut rect = RECT { left: area.left, top: area.top, right: area.right, bottom: area.bottom };
    // SAFETY: a valid rectangle for SPI_SETWORKAREA to read.
    unsafe { SystemParametersInfoW(SPI_SETWORKAREA, 0, (&raw mut rect).cast(), 0) };
}

fn listed(state: &mut State, window: HWND) -> bool {
    let mut process = 0;
    // SAFETY: a valid out pointer.
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    let name = state
        .names
        .entry(process)
        .or_insert_with(|| {
            crate::launch::process_path(process).map(|p| p.rsplit('\\').next().unwrap_or(&p).to_lowercase())
        })
        .clone();
    name.is_some_and(|n| state.programs.contains(&n))
}

/// The whole monitor the window is on and its work area.
fn monitor_of(window: HWND) -> Option<(Rect, Rect)> {
    // SAFETY: a valid out pointer; the structure carries its size.
    unsafe {
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) != 0)
            .then(|| (to_rect(info.rcMonitor), to_rect(info.rcWork)))
    }
}

/// Programs with a window open now, to choose from: (file name, full path), by name.
pub fn running_programs() -> Vec<(String, String)> {
    unsafe extern "system" fn each(window: HWND, found: LPARAM) -> i32 {
        // SAFETY: `found` is the list passed to EnumWindows below; the rest are queries.
        unsafe {
            let found = &mut *(found as *mut Vec<u32>);
            let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
            if IsWindowVisible(window) != 0
                && GetWindow(window, GW_OWNER).is_null()
                && style & WS_EX_TOOLWINDOW == 0
                && GetWindowTextLengthW(window) > 0
            {
                let mut process = 0;
                GetWindowThreadProcessId(window, &mut process);
                found.push(process);
            }
        }
        1
    }
    let mut processes: Vec<u32> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe { EnumWindows(Some(each), &raw mut processes as LPARAM) };
    // Windows' own shell windows are no games.
    const SHELL: [&str; 5] = ["explorer.exe", "applicationframehost.exe", "textinputhost.exe", "systemsettings.exe", "barabashka.exe"];
    let mut programs: Vec<(String, String)> = processes
        .into_iter()
        .filter_map(crate::launch::process_path)
        .map(|path| (path.rsplit('\\').next().unwrap_or(&path).to_owned(), path))
        .filter(|(name, _)| !SHELL.contains(&name.to_lowercase().as_str()))
        .collect();
    programs.sort_by_key(|(name, _)| name.to_lowercase());
    programs.dedup_by_key(|(name, _)| name.to_lowercase());
    programs
}

fn to_rect(r: RECT) -> Rect {
    Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

/// The maximized window's rectangle grown from the work area to `grown`, its frame sticking out by as
/// much as before.
fn stretch_over(maximized: Rect, work: Rect, grown: Rect) -> Rect {
    Rect {
        left: grown.left - (work.left - maximized.left),
        top: grown.top - (work.top - maximized.top),
        right: grown.right + (maximized.right - work.right),
        bottom: grown.bottom + (maximized.bottom - work.bottom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_into_the_taskbar_strip() {
        let monitor = Rect { left: 0, top: 0, right: 2560, bottom: 1440 };
        let work = Rect { left: 0, top: 0, right: 2560, bottom: 1370 };
        let maximized = Rect { left: -8, top: -8, right: 2568, bottom: 1378 };
        assert_eq!(stretch_over(maximized, work, monitor), Rect { left: -8, top: -8, right: 2568, bottom: 1448 });
        // A taskbar on the left of a second monitor.
        let monitor = Rect { left: -1080, top: 0, right: 0, bottom: 1920 };
        let work = Rect { left: -1020, top: 0, right: 0, bottom: 1920 };
        let maximized = Rect { left: -1028, top: -8, right: 8, bottom: 1928 };
        assert_eq!(stretch_over(maximized, work, monitor), Rect { left: -1088, top: -8, right: 8, bottom: 1928 });
    }

    #[test]
    fn only_the_taskbar_strip_is_taken_and_other_bars_stay() {
        // A second monitor, yasb on top and the taskbar at the bottom.
        let monitor = Rect { left: -1080, top: -267, right: 0, bottom: 1653 };
        let work = Rect { left: -1080, top: -225, right: 0, bottom: 1583 };
        let taskbar = Rect { left: -1080, top: 1583, right: 0, bottom: 1653 };
        let main_taskbar = Rect { left: 0, top: 1370, right: 2560, bottom: 1440 };
        let side = taskbar_side(monitor, work, &[main_taskbar, taskbar]);
        assert_eq!(side, Some(Side::Bottom));
        let grown = take_in(work, monitor, Side::Bottom);
        assert_eq!(grown, Rect { bottom: 1653, ..work });
        let maximized = Rect { left: -1088, top: -233, right: 8, bottom: 1591 };
        assert_eq!(stretch_over(maximized, work, grown), Rect { left: -1088, top: -233, right: 8, bottom: 1661 });
    }

    #[test]
    fn an_auto_hidden_taskbar_keeps_nothing() {
        let monitor = Rect { left: 0, top: 0, right: 2560, bottom: 1440 };
        let taskbar = Rect { left: 0, top: 1438, right: 2560, bottom: 1440 };
        assert_eq!(taskbar_side(monitor, monitor, &[taskbar]), None);
    }
}
