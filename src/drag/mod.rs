//! Alt + left button moves the window under the cursor, Alt + right button resizes it.
//!
//! `hooks` decides on its own thread whether a click starts a drag and swallows it; the window
//! is then moved here, on the main thread, so a slow application can never stall the mouse.

#[cfg(test)]
mod bench;
mod hooks;
mod window;

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_APP;

use crate::{app, findmouse, zones};

pub use hooks::{TAKEN_OVER, configure, start, suppress_menu, take_over};

const WM_DRAG_MOVE_START: u32 = WM_APP + 10;
const WM_DRAG_RESIZE_START: u32 = WM_APP + 11;
const WM_DRAG_UPDATE: u32 = WM_APP + 12;
const WM_DRAG_END: u32 = WM_APP + 13;
/// Left Ctrl was pressed twice / a key was pressed while the spotlight shows.
const WM_MOUSE_FIND: u32 = WM_APP + 14;
const WM_MOUSE_FOUND: u32 = WM_APP + 15;

thread_local! {
    static ACTIVE: RefCell<Option<window::Drag>> = const { RefCell::new(None) };
}

/// Messages posted by the hook thread to the main window. True when handled.
pub fn handle_message(msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    match msg {
        WM_DRAG_MOVE_START | WM_DRAG_RESIZE_START => {
            hooks::suppress_menu();
            let resizing = msg == WM_DRAG_RESIZE_START;
            let drag = window::Drag::begin(wparam as HWND, hooks::unpack(lparam), resizing);
            let started = drag.is_some();
            ACTIVE.set(drag);
            if started && !resizing {
                zones::begin(wparam as HWND);
            }
        }
        WM_DRAG_UPDATE => {
            let at = hooks::take_latest_point();
            // Taken out while it works: moving a window can dispatch further messages.
            if let Some(drag) = ACTIVE.take() {
                drag.update(at);
                ACTIVE.set(Some(drag));
                zones::tick(); // the zone timer can't fire while updates keep coming
            }
        }
        WM_DRAG_END => {
            if let Some(drag) = ACTIVE.take() {
                drag.update(hooks::unpack(lparam));
                drag.finish();
                zones::end(drag.window());
                suppress_menu();
            }
        }
        WM_MOUSE_FIND => findmouse::show(app::main_window()),
        WM_MOUSE_FOUND => findmouse::hide(),
        _ => return false,
    }
    true
}
