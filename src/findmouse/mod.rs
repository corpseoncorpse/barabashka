//! Find My Mouse: after a double press of left Ctrl the screen dims and a spotlight closes in on the
//! cursor. A key, a click or a few seconds of rest end it. The look follows PowerToys' defaults.
//!
//! Two click-through windows: the dimming one has a round hole, the spotlight fills it. They live on a
//! thread of their own, only while the spotlight is shown, which draws one frame per refresh of the
//! screen (DwmFlush): a timer ticks at 64 Hz at best and out of step with the display, which stutters.

pub mod gesture;

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::Point;
use crate::win::wide;

const CLASS_DIM: &str = "Barabashka.Spotlight";
const CLASS_LIGHT: &str = "Barabashka.Spotlight.Light";
const RADIUS: f32 = 100.0;
const INITIAL_ZOOM: f32 = 9.0;
const ANIMATION: Duration = Duration::from_millis(500);
const ALPHA: f32 = 128.0;
const REST: Duration = Duration::from_secs(6);

/// Read by the keyboard hook: any key ends a shown spotlight.
pub static SHOWN: AtomicBool = AtomicBool::new(false);
/// Asks the spotlight thread to finish.
static STOP: AtomicBool = AtomicBool::new(false);
/// The spotlight thread is running (it may still be tearing down).
static RUNNING: AtomicBool = AtomicBool::new(false);

struct Spotlight {
    dim: HWND,
    light: HWND,
    started: Instant,
    moved: Instant,
    cursor: Point,
    /// What was applied last.
    radius: i32,
    alpha: u8,
    scale: f32,
}

fn cursor() -> Point {
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: a valid out pointer.
    unsafe { GetCursorPos(&mut at) };
    Point { x: at.x, y: at.y }
}

/// Games use Ctrl too: stay out of the way of full-screen ones and of a hidden cursor.
fn in_a_game() -> bool {
    let mut state = 0;
    let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    // SAFETY: valid out structures.
    unsafe {
        (SHQueryUserNotificationState(&mut state) == 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN)
            || (GetCursorInfo(&mut info) != 0 && info.flags & CURSOR_SHOWING == 0)
    }
}

/// A click-through layered popup whose class paints it `color` (0x00BBGGRR): Windows fills it after
/// each change of its shape, with no drawing of ours.
fn window(class_name: &str, color: u32) -> HWND {
    let class = wide(class_name);
    // SAFETY: registering the class (again is refused harmlessly) and creating a popup from it.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: class.as_ptr(),
            hbrBackground: CreateSolidBrush(color),
            ..std::mem::zeroed()
        };
        if RegisterClassExW(&wc) == 0 {
            DeleteObject(wc.hbrBackground);
        }
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null_mut(),
        )
    }
}

/// Starts the spotlight at the cursor, unless one is shown or a game is in front.
pub fn show(_main: HWND) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    if in_a_game() {
        RUNNING.store(false, Ordering::SeqCst);
        return;
    }
    STOP.store(false, Ordering::SeqCst);
    SHOWN.store(true, Ordering::SeqCst);
    let started = std::thread::Builder::new().name("spotlight".into()).stack_size(256 * 1024).spawn(run);
    if started.is_err() {
        SHOWN.store(false, Ordering::SeqCst);
        RUNNING.store(false, Ordering::SeqCst);
    }
}

pub fn hide() {
    SHOWN.store(false, Ordering::SeqCst);
    STOP.store(true, Ordering::SeqCst);
}

/// The spotlight's thread: its windows, a frame per screen refresh, then cleaning up.
fn run() {
    let at = cursor();
    // SAFETY: querying the monitor under the cursor.
    let scale = unsafe {
        let monitor = MonitorFromPoint(POINT { x: at.x, y: at.y }, MONITOR_DEFAULTTONEAREST);
        let (mut dpi, mut other) = (96, 96);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other);
        dpi as f32 / 96.0
    };
    let now = Instant::now();
    let mut spotlight = Spotlight {
        dim: window(CLASS_DIM, 0),
        light: window(CLASS_LIGHT, 0x00FF_FFFF),
        started: now,
        moved: now,
        cursor: at,
        radius: 0,
        alpha: 0,
        scale,
    };
    while !STOP.load(Ordering::SeqCst) && frame(&mut spotlight) {
        // SAFETY: a plain message pump for this thread's windows.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            // Waits for the next composition of the screen; when it can't, about one 120 Hz frame.
            if DwmFlush() < 0 {
                std::thread::sleep(Duration::from_millis(8));
            }
        }
    }
    // SAFETY: our own windows, destroyed on the thread that made them.
    unsafe {
        DestroyWindow(spotlight.dim);
        DestroyWindow(spotlight.light);
    }
    SHOWN.store(false, Ordering::SeqCst);
    RUNNING.store(false, Ordering::SeqCst);
}

/// One step: grow darker, close in, follow the cursor. False when it is time to stop.
fn frame(state: &mut Spotlight) -> bool {
    let now = Instant::now();
    let pressed = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .iter()
        // SAFETY: no preconditions.
        .any(|&button| (unsafe { GetAsyncKeyState(i32::from(button)) }) < 0);
    let at = cursor();
    if at != state.cursor {
        state.moved = now;
    }
    if pressed || now.duration_since(state.moved) > REST {
        return false;
    }

    let progress = (now.duration_since(state.started).as_secs_f32() / ANIMATION.as_secs_f32()).min(1.0);
    let eased = 1.0 - (1.0 - progress).powi(3);
    let radius = (RADIUS * state.scale * (INITIAL_ZOOM - (INITIAL_ZOOM - 1.0) * eased)).round() as i32;
    let alpha = (ALPHA * eased.max(0.15)) as u8;
    let (moved, resized) = (at != state.cursor || state.radius == 0, radius != state.radius);
    let faded = alpha != state.alpha;
    (state.cursor, state.radius, state.alpha) = (at, radius, alpha);

    let (dim, light) = (state.dim, state.light);
    // SAFETY: our own windows; SetWindowRgn takes ownership of the regions passed to it.
    unsafe {
        if moved || resized {
            let (left, top) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
            let (width, height) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
            let (x, y) = (at.x - left, at.y - top);
            let hole = CreateEllipticRgn(x - radius, y - radius, x + radius, y + radius);
            let around = CreateRectRgn(0, 0, width, height);
            CombineRgn(around, around, hole, RGN_DIFF);
            DeleteObject(hole);
            SetWindowRgn(dim, around, 1);
            SetWindowPos(dim, HWND_TOPMOST, left, top, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        if resized {
            SetWindowRgn(light, CreateEllipticRgn(0, 0, 2 * radius, 2 * radius), 1);
        }
        if moved || resized {
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(light, HWND_TOPMOST, at.x - radius, at.y - radius, 2 * radius, 2 * radius, flags);
        }
        if faded {
            for window in [dim, light] {
                SetLayeredWindowAttributes(window, 0, alpha, LWA_ALPHA);
            }
        }
    }
    true
}
