//! The glass rectangles shown while a window is dragged: one small window per zone. Blur and tint are
//! done by the desktop compositor, so no screen-sized bitmaps are held, and nothing exists between drags.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DWMWA_TRANSITIONS_FORCEDISABLED;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::Rect;
use crate::settings::Glass;
use crate::ui::glass::{self, set_attribute};
use crate::win::wide;

const CLASS_NAME: &str = "Barabashka.Zone";
/// Visual gap between neighbouring zones.
const INSET: i32 = 4;
/// 0xAABBGGRR tint and 0x00BBGGRR border colours: colourless glass, white when selected.
const TINT_SELECTED: glass::Tint = glass::acrylic(0x3DFF_FFFF);
const BORDER_IDLE: u32 = 0x0080_7C7C;
const BORDER_SELECTED: u32 = 0x00FF_FFFF;

pub struct Overlay {
    windows: Vec<HWND>,
    selected: Vec<usize>,
    tint: glass::Tint,
}

impl Overlay {
    /// Shows the zones just under `above`, so the dragged window stays on top of them.
    pub fn show(zones: &[Rect], above: HWND, glass: Glass) -> Overlay {
        let tint = glass::tint(glass);
        let windows = zones.iter().enumerate().map(|(i, &zone)| create(zone, i + 1, above, tint)).collect();
        Overlay { windows, selected: Vec::new(), tint }
    }

    pub fn select(&mut self, chosen: &[usize]) {
        if self.selected == chosen {
            return;
        }
        for (i, &window) in self.windows.iter().enumerate() {
            let on = chosen.contains(&i);
            if on != self.selected.contains(&i) {
                paint_glass(window, if on { TINT_SELECTED } else { self.tint }, on);
            }
        }
        self.selected = chosen.to_vec();
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        for &window in &self.windows {
            // SAFETY: our own windows, destroyed on the thread that created them.
            unsafe { DestroyWindow(window) };
        }
    }
}

fn register_class() {
    static CLASS: OnceLock<u16> = OnceLock::new();
    CLASS.get_or_init(|| {
        let name = wide(CLASS_NAME);
        // SAFETY: the name is only read during registration.
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(zone_proc),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: name.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc)
        }
    });
}

fn create(zone: Rect, number: usize, above: HWND, tint: glass::Tint) -> HWND {
    register_class();
    // SAFETY: creating, styling and showing our own window.
    unsafe {
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            wide(CLASS_NAME).as_ptr(),
            null(),
            WS_POPUP,
            zone.left + INSET,
            zone.top + INSET,
            (zone.width() - 2 * INSET).max(1),
            (zone.height() - 2 * INSET).max(1),
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null_mut(),
        );
        SetWindowLongPtrW(window, GWLP_USERDATA, number as isize);
        set_attribute(window, DWMWA_TRANSITIONS_FORCEDISABLED, 1);
        paint_glass(window, tint, false);
        SetWindowPos(window, above, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        UpdateWindow(window);
        window
    }
}

fn paint_glass(window: HWND, tint: glass::Tint, selected: bool) {
    glass::apply(window, tint, if selected { BORDER_SELECTED } else { BORDER_IDLE });
}

unsafe extern "system" fn zone_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: handling messages of our own window.
    unsafe {
        match msg {
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut paint: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(window, &mut paint);
                let mut client: RECT = std::mem::zeroed();
                GetClientRect(window, &mut client);
                // Black without alpha is fully transparent: the glass shows through.
                FillRect(dc, &client, GetStockObject(BLACK_BRUSH));
                draw_number(window, dc, &client, GetWindowLongPtrW(window, GWLP_USERDATA));
                EndPaint(window, &paint);
                0
            }
            _ => DefWindowProcW(window, msg, wparam, lparam),
        }
    }
}

/// GDI leaves alpha at zero, which the compositor treats as invisible; so the number is drawn white
/// on black into a small bitmap and the brightness is then used as its alpha.
fn draw_number(window: HWND, target: HDC, client: &RECT, number: isize) {
    // SAFETY: every GDI object created here is selected out and deleted before returning.
    unsafe {
        let dpi = GetDpiForWindow(window).max(96) as i32;
        let side = 80 * dpi / 96;
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = side;
        info.bmiHeader.biHeight = -side;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits: *mut c_void = null_mut();
        let dc = CreateCompatibleDC(target);
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            DeleteDC(dc);
            return;
        }
        let old_bitmap = SelectObject(dc, bitmap);
        let font = CreateFontW(
            -(40 * dpi / 96),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            wide("Segoe UI").as_ptr(),
        );
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00FF_FFFF);
        let text: Vec<u16> = number.to_string().encode_utf16().collect();
        let mut area = RECT { left: 0, top: 0, right: side, bottom: side };
        DrawTextW(dc, text.as_ptr(), text.len() as i32, &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        GdiFlush();

        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (side * side) as usize);
        for pixel in pixels {
            let brightness = *pixel & 0xFF;
            *pixel = brightness * 0x0101_0101; // premultiplied white
        }
        BitBlt(target, (client.right - side) / 2, (client.bottom - side) / 2, side, side, dc, 0, 0, SRCCOPY);

        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        DeleteObject(font);
        DeleteObject(bitmap);
        DeleteDC(dc);
    }
}
