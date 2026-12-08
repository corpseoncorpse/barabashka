//! A window that paints itself on a canvas. The view is created with the window and dropped with it,
//! so a closed palette or settings window holds no memory.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::canvas::Canvas;
use crate::geometry::Rect;
use crate::win::wide;

const CLASS_NAME: &str = "Barabashka.View";

pub trait View {
    fn paint(&mut self, window: HWND, canvas: &mut Canvas);
    /// Some(result) when handled, otherwise the default processing applies.
    fn message(&mut self, window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT>;
}

type Shared = Rc<RefCell<dyn View>>;

/// Creates a hidden window for the view. `area` is in physical pixels.
pub fn create(view: Shared, title: &str, ex_style: u32, style: u32, area: Rect) -> HWND {
    static CLASS: OnceLock<u16> = OnceLock::new();
    let class = wide(CLASS_NAME);
    // SAFETY: the class name outlives registration and creation; the boxed view is owned by the
    // window from WM_NCCREATE until WM_NCDESTROY.
    unsafe {
        CLASS.get_or_init(|| {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(view_proc),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: class.as_ptr(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                style: CS_DBLCLKS,
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc)
        });
        let boxed = Box::into_raw(Box::new(view));
        CreateWindowExW(
            ex_style,
            class.as_ptr(),
            wide(title).as_ptr(),
            style,
            area.left,
            area.top,
            area.width(),
            area.height(),
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            boxed.cast(),
        )
    }
}

pub fn scale(window: HWND) -> f32 {
    // SAFETY: no preconditions.
    unsafe { GetDpiForWindow(window) }.max(96) as f32 / 96.0
}

/// The work area and scale of the monitor the cursor is on.
pub fn monitor_under_cursor() -> (Rect, f32) {
    // SAFETY: valid out pointers throughout.
    unsafe {
        let mut cursor = POINT { x: 0, y: 0 };
        GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut other) = (96, 96);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other);
        let w = info.rcWork;
        (Rect { left: w.left, top: w.top, right: w.right, bottom: w.bottom }, dpi as f32 / 96.0)
    }
}

pub fn repaint(window: HWND) {
    // SAFETY: no preconditions.
    unsafe { InvalidateRect(window, null(), 0) };
}

/// The point in a mouse message, in client pixels.
pub fn point(lparam: LPARAM) -> (i32, i32) {
    (i32::from(lparam as u16 as i16), i32::from((lparam >> 16) as u16 as i16))
}

/// After a window closes: returns the freed heap and the pages the program no longer touches to
/// Windows, so the memory a closed settings window or palette used stops counting against us.
fn give_back_memory() {
    // SAFETY: the process's own heap and handle; both calls only release unused memory.
    unsafe {
        HeapCompact(GetProcessHeap(), 0);
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

unsafe extern "system" fn view_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the user data is null or the Box created in `create`.
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let stored = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut Shared;
        if stored.is_null() {
            return DefWindowProcW(window, msg, wparam, lparam);
        }
        // Our own reference: the view survives even if the window is destroyed while it works.
        let view: Shared = (*stored).clone();
        match msg {
            WM_NCDESTROY => {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                drop(Box::from_raw(stored));
                let result = DefWindowProcW(window, msg, wparam, lparam);
                drop(view);
                give_back_memory();
                result
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                // Busy view (a message dispatched from inside its own call): leave it for later.
                let Ok(mut view) = view.try_borrow_mut() else {
                    return DefWindowProcW(window, msg, wparam, lparam);
                };
                let mut paint: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(window, &mut paint);
                let mut client: RECT = std::mem::zeroed();
                GetClientRect(window, &mut client);
                if let Some(mut canvas) = Canvas::new(client.right, client.bottom, scale(window)) {
                    view.paint(window, &mut canvas);
                    canvas.present(dc);
                }
                EndPaint(window, &paint);
                0
            }
            _ => {
                let handled = view.try_borrow_mut().ok().and_then(|mut v| v.message(window, msg, wparam, lparam));
                handled.unwrap_or_else(|| DefWindowProcW(window, msg, wparam, lparam))
            }
        }
    }
}
