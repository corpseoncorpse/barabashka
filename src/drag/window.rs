//! Which windows may be dragged, and moving them.

use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, POINT, RECT};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::{Edges, Point, Rect, resize, resize_edges, restore_under_cursor};

const MIN_SIZE: (i32, i32) = (160, 100);

/// Shell surfaces that must never move.
const FIXED_CLASSES: [&str; 6] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
];

fn rect_of(r: RECT) -> Rect {
    Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn window_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: r is a valid out pointer.
    (unsafe { GetWindowRect(hwnd, &mut r) } != 0).then(|| rect_of(r))
}

fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: the buffer length is passed along.
    let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn is_fullscreen(hwnd: HWND, rect: Rect) -> bool {
    // SAFETY: info is initialised with its size.
    unsafe {
        if IsZoomed(hwnd) != 0 {
            return false;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) != 0
            && rect.covers(&rect_of(info.rcMonitor))
    }
}

/// Whether a process runs as administrator. None when Windows won't even say.
fn elevated(process: u32) -> Option<bool> {
    // SAFETY: both handles are closed; the structure's size is passed along.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if process.is_null() {
            return None;
        }
        let mut token: HANDLE = null_mut();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token) != 0;
        CloseHandle(process);
        if !opened {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut used = 0;
        let size = size_of::<TOKEN_ELEVATION>() as u32;
        let ok = GetTokenInformation(token, TokenElevation, (&raw mut elevation).cast(), size, &mut used) != 0;
        CloseHandle(token);
        ok.then_some(elevation.TokenIsElevated != 0)
    }
}

/// Windows doesn't let an ordinary program move an administrator's window: leave such a click alone.
fn out_of_reach(hwnd: HWND) -> bool {
    static WE_ARE_ELEVATED: OnceLock<bool> = OnceLock::new();
    // SAFETY: no preconditions.
    if *WE_ARE_ELEVATED.get_or_init(|| elevated(unsafe { GetCurrentProcessId() }) == Some(true)) {
        return false;
    }
    let mut process = 0;
    // SAFETY: a valid out pointer.
    unsafe { GetWindowThreadProcessId(hwnd, &mut process) };
    elevated(process) != Some(false)
}

/// The top-level window under `at` that may be dragged. Runs inside the mouse hook: only cheap calls
/// that don't wait for the other application.
pub fn target_at(at: Point, resizing: bool) -> Option<HWND> {
    // SAFETY: read-only queries on whatever window is under the cursor.
    unsafe {
        let child = WindowFromPoint(POINT { x: at.x, y: at.y });
        if child.is_null() {
            return None;
        }
        let hwnd = GetAncestor(child, GA_ROOT);
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsHungAppWindow(hwnd) != 0 {
            return None;
        }

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        // Panels, docks and pop-ups: tool windows without a title bar.
        if ex_style & WS_EX_TOOLWINDOW != 0 && style & WS_CAPTION != WS_CAPTION {
            return None;
        }
        if resizing && style & WS_THICKFRAME == 0 {
            return None;
        }
        if FIXED_CLASSES.contains(&class_name(hwnd).as_str()) {
            return None;
        }
        // Games and full-screen video keep their Alt clicks.
        if is_fullscreen(hwnd, window_rect(hwnd)?) {
            return None;
        }
        if out_of_reach(hwnd) {
            return None;
        }
        Some(hwnd)
    }
}

pub struct Drag {
    hwnd: HWND,
    from: Point,
    start: Rect,
    /// None while moving.
    edges: Option<Edges>,
    /// The rectangle last sent to the window.
    applied: Cell<Rect>,
}

impl Drag {
    pub fn begin(hwnd: HWND, from: Point, resizing: bool) -> Option<Drag> {
        let mut start = window_rect(hwnd)?;
        // SAFETY: calls on a window handle; a window that has closed meanwhile just makes them fail.
        unsafe {
            if IsZoomed(hwnd) != 0 {
                if resizing {
                    // Leave the maximized state but stay the same size, then resize from there.
                    ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let mut placement: WINDOWPLACEMENT = std::mem::zeroed();
                    placement.length = size_of::<WINDOWPLACEMENT>() as u32;
                    if GetWindowPlacement(hwnd, &mut placement) == 0 {
                        return None;
                    }
                    let normal = rect_of(placement.rcNormalPosition);
                    start = restore_under_cursor(start, (normal.width(), normal.height()), from);
                    ShowWindow(hwnd, SW_RESTORE);
                }
                set_rect(hwnd, start, 0);
            }
            SetForegroundWindow(hwnd);
            // What Windows tells a window when its frame is dragged: terminals, browsers and the like
            // use cheaper redrawing until the matching "exit".
            SendNotifyMessageW(hwnd, WM_ENTERSIZEMOVE, 0, 0);
        }
        let edges = resizing.then(|| resize_edges(start, from));
        Some(Drag { hwnd, from, start, edges, applied: Cell::new(start) })
    }

    #[cfg(test)]
    pub fn new(hwnd: HWND, from: Point, edges: Option<Edges>) -> Option<Drag> {
        let start = window_rect(hwnd)?;
        Some(Drag { hwnd, from, start, edges, applied: Cell::new(start) })
    }

    /// Moves or resizes to follow the cursor. Returns only after the application has taken the new
    /// rectangle and the screen has shown a frame: positions that arrive meanwhile are skipped, so
    /// the window never has a backlog to replay behind the mouse.
    pub fn update(&self, at: Point) {
        // SAFETY: a query; waiting on a hung application would freeze the tray with it.
        if unsafe { IsHungAppWindow(self.hwnd) } != 0 {
            return;
        }
        let (dx, dy) = (at.x - self.from.x, at.y - self.from.y);
        let (rect, flags) = match self.edges {
            // Moving never sends a size, so a window crossing to a monitor with other scaling can adjust itself.
            None => (self.start.offset(dx, dy), SWP_NOSIZE),
            Some(edges) => (resize(self.start, edges, dx, dy, MIN_SIZE), 0),
        };
        // The same rectangle again would only make the application lay itself out for nothing.
        if self.applied.replace(rect) == rect {
            return;
        }
        set_rect(self.hwnd, rect, flags);
        // SAFETY: no preconditions; waits for the next composed frame.
        unsafe { DwmFlush() };
    }

    pub fn window(&self) -> HWND {
        self.hwnd
    }

    pub fn finish(&self) {
        // SAFETY: a notification that never blocks.
        unsafe { SendNotifyMessageW(self.hwnd, WM_EXITSIZEMOVE, 0, 0) };
    }
}

fn set_rect(hwnd: HWND, r: Rect, extra: u32) {
    // SAFETY: a window that has closed meanwhile just makes the call fail.
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            r.left,
            r.top,
            r.width(),
            r.height(),
            SWP_NOZORDER | SWP_NOACTIVATE | extra,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_who_runs_as_administrator() {
        // SAFETY: no preconditions.
        let own = elevated(unsafe { GetCurrentProcessId() });
        assert!(own.is_some());
        // "System" (4) is above everyone who isn't elevated.
        if own == Some(false) {
            assert_ne!(elevated(4), Some(false));
        }
    }
}
