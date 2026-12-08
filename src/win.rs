//! Small helpers shared by the modules.

/// A NUL-terminated UTF-16 copy for Win32 "W" functions.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Puts `text` on the clipboard. False when another program holds it.
pub fn set_clipboard(text: &str) -> bool {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let units = wide(text);
    // SAFETY: the block holds exactly `units`; once SetClipboardData succeeds the clipboard owns it.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let block = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
        let mut done = false;
        if !block.is_null() {
            let data = GlobalLock(block) as *mut u16;
            if !data.is_null() {
                std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
                GlobalUnlock(block);
                done = !SetClipboardData(CF_UNICODETEXT, block).is_null();
            }
            if !done {
                GlobalFree(block);
            }
        }
        CloseClipboard();
        done
    }
}

/// Copies `text` into a fixed UTF-16 buffer, truncated and NUL-terminated.
pub fn copy_wide(text: &str, buffer: &mut [u16]) {
    let len = buffer.len().saturating_sub(1);
    let mut written = 0;
    for (slot, unit) in buffer[..len].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
        written += 1;
    }
    if let Some(end) = buffer.get_mut(written) {
        *end = 0;
    }
}
