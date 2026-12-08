//! "Always on top" for the active window, marked with a border in the accent colour.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmGetColorizationColor, DwmSetWindowAttribute};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const DEFAULT_BORDER: u32 = 0xFFFF_FFFF;

thread_local! {
    /// Windows we pinned, so that closing Barabashka leaves nothing stuck on top.
    static PINNED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

pub fn toggle_active() {
    // SAFETY: read-only queries.
    let window = unsafe { GetForegroundWindow() };
    if window.is_null() || is_shell(window) {
        return;
    }
    // SAFETY: as above.
    let pinned = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0;
    if set(window, !pinned) {
        PINNED.with_borrow_mut(|list| {
            list.retain(|&w| w != window as usize);
            if !pinned {
                list.push(window as usize);
            }
        });
        // SAFETY: no preconditions. A short sound confirms what happened.
        unsafe {
            windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(if pinned {
                MB_OK
            } else {
                MB_ICONASTERISK
            });
        }
    }
}

pub fn unpin_all() {
    for window in PINNED.take() {
        set(window as HWND, false);
    }
}

fn is_shell(window: HWND) -> bool {
    let mut class = [0u16; 64];
    // SAFETY: the buffer length is passed along.
    let len = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    matches!(
        String::from_utf16_lossy(&class[..len.max(0) as usize]).as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

/// False when Windows refused (an administrator window).
fn set(window: HWND, on: bool) -> bool {
    // SAFETY: calls on a window that may be gone; they then fail harmlessly.
    unsafe {
        let order = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        if SetWindowPos(window, order, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) == 0 {
            return false;
        }
        let color = if on { accent() } else { DEFAULT_BORDER };
        DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR as u32, (&raw const color).cast(), 4);
    }
    true
}

/// The accent colour as 0x00BBGGRR.
fn accent() -> u32 {
    let (mut argb, mut opaque) = (0u32, 0);
    // SAFETY: two valid out pointers.
    if unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) } != 0 {
        return 0x00D4_7800;
    }
    ((argb & 0xFF) << 16) | (argb & 0xFF00) | ((argb >> 16) & 0xFF)
}
