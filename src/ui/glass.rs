//! Colourless glass: blur and tint are done by the desktop compositor.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

use crate::settings::Glass;
use crate::win::wide;

pub const BORDER_NONE: u32 = 0xFFFF_FFFE;

/// How a glass surface looks: its 0xAABBGGRR tint over the blur, and which blur.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tint {
    color: u32,
    /// The light blur of the old "blur behind" instead of acrylic's heavy one.
    light: bool,
}

/// Acrylic with this 0xAABBGGRR tint.
pub const fn acrylic(color: u32) -> Tint {
    Tint { color, light: false }
}

pub fn tint(glass: Glass) -> Tint {
    match glass {
        // As the taskbar is styled on this computer (Windhawk): a light blur, white at 7%.
        Glass::Taskbar => Tint { color: 0x12FF_FFFF, light: true },
        Glass::Clear => Tint { color: 0x571F_1C1C, light: false },
        Glass::Dense => Tint { color: 0xD81F_1C1C, light: false },
    }
}

pub fn set_attribute(window: HWND, attribute: i32, value: u32) {
    // SAFETY: a 4-byte attribute; unsupported ones are refused harmlessly.
    unsafe { DwmSetWindowAttribute(window, attribute as u32, (&raw const value).cast(), 4) };
}

/// Rounded, blurred and tinted. `border` is 0x00BBGGRR or BORDER_NONE.
pub fn apply(window: HWND, tint: Tint, border: u32) {
    set_attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32);
    set_attribute(window, DWMWA_BORDER_COLOR, border);
    blur(window, tint);
}

/// Acrylic blur behind the window with our own tint. `SetWindowCompositionAttribute` is undocumented
/// (used by taskbar styling tools); the documented backdrops turn solid on windows without focus.
/// Where it is missing the surface is simply not blurred.
fn blur(window: HWND, tint: Tint) {
    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        tint: u32,
        animation: u32,
    }
    #[repr(C)]
    struct AttributeData {
        attribute: u32,
        data: *const c_void,
        size: usize,
    }
    type SetAttribute = unsafe extern "system" fn(HWND, *const AttributeData) -> i32;
    const BLUR_BEHIND: u32 = 3;
    const ACRYLIC_BLUR_BEHIND: u32 = 4;
    /// The tint applies to the plain blur too.
    const GRADIENT_COLOR: u32 = 2;
    const ACCENT_POLICY_ATTRIBUTE: u32 = 19;

    static FUNCTION: OnceLock<Option<SetAttribute>> = OnceLock::new();
    let function = FUNCTION.get_or_init(|| {
        // SAFETY: user32 is always loaded; the export has this signature on Windows 10 and 11.
        unsafe {
            let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
            GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr().cast())
                .map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, SetAttribute>(f))
        }
    });
    if let Some(set) = function {
        let policy = if tint.light {
            AccentPolicy { state: BLUR_BEHIND, flags: GRADIENT_COLOR, tint: tint.color, animation: 0 }
        } else {
            AccentPolicy { state: ACRYLIC_BLUR_BEHIND, flags: 0, tint: tint.color, animation: 0 }
        };
        let data = AttributeData {
            attribute: ACCENT_POLICY_ATTRIBUTE,
            data: (&raw const policy).cast(),
            size: size_of::<AccentPolicy>(),
        };
        // SAFETY: both structures outlive the call.
        unsafe { set(window, &data) };
    }
}
