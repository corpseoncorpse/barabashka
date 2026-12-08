//! The notify icon and its menu.

mod menu;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::win::{copy_wide, wide};

pub const WM_TRAY: u32 = WM_APP + 1;

const ICON_SIZE: i32 = 32;

static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// Explorer broadcasts this after a restart; the icon has to be added again.
fn taskbar_created() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    // SAFETY: the name is a valid NUL-terminated string.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) })
}

pub fn handle_message(hwnd: HWND, msg: u32, lparam: LPARAM) -> bool {
    if msg == WM_TRAY {
        let mouse = (lparam & 0xFFFF) as u32;
        if mouse == WM_LBUTTONUP || mouse == WM_RBUTTONUP {
            menu::toggle();
        }
        return true;
    }
    if msg == taskbar_created() {
        add(hwnd);
        return true;
    }
    false
}

fn icon_data(hwnd: HWND, flags: u32) -> NOTIFYICONDATAW {
    // SAFETY: NOTIFYICONDATAW is plain data; all-zero is a valid start.
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data.uFlags = flags;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = icon();
    copy_wide("Barabashka", &mut data.szTip);
    data
}

/// A notification from the icon. Callable from any thread.
pub fn notify(title: &str, text: &str) {
    let mut data = icon_data(WINDOW.load(Ordering::SeqCst) as HWND, NIF_INFO);
    copy_wide(title, &mut data.szInfoTitle);
    copy_wide(text, &mut data.szInfo);
    data.dwInfoFlags = NIIF_WARNING;
    // SAFETY: data is fully initialised.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

pub fn add(hwnd: HWND) {
    WINDOW.store(hwnd as usize, Ordering::SeqCst);
    taskbar_created();
    let data = icon_data(hwnd, NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
    // SAFETY: data is fully initialised.
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
}

pub fn remove(hwnd: HWND) {
    let data = icon_data(hwnd, 0);
    // SAFETY: data is fully initialised.
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

/// Barabashka's icon, drawn in code: a little white ghost with two eyes.
fn icon() -> HICON {
    static ICON: OnceLock<usize> = OnceLock::new();
    *ICON.get_or_init(|| create_icon() as usize) as HICON
}

fn create_icon() -> HICON {
    let pixels = crate::ui::ghost::pixels(ICON_SIZE, false);

    // SAFETY: both bitmaps match the stated sizes and are released after the icon copies them.
    unsafe {
        let color = CreateBitmap(ICON_SIZE, ICON_SIZE, 1, 32, pixels.as_ptr().cast());
        let mask_bits = [0u8; (ICON_SIZE * ICON_SIZE / 8) as usize];
        let mask = CreateBitmap(ICON_SIZE, ICON_SIZE, 1, 1, mask_bits.as_ptr().cast());
        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}
