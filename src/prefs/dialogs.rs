//! The system's "choose a file / folder" dialogs. Each runs on its own thread, so our windows keep
//! working meanwhile; the answer comes back over a channel followed by a message.

use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, channel};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::win::wide;

/// Shows the dialog; `message` is posted to `window` once `Receiver` holds the answer (None: cancelled).
pub fn choose(window: HWND, message: u32, folder: bool) -> Receiver<Option<String>> {
    let (send, receive) = channel();
    let window = window as usize;
    let _ = std::thread::Builder::new().name("dialog".into()).spawn(move || {
        // SAFETY: balanced; both dialogs need an apartment.
        let chosen = unsafe {
            let com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
            let chosen = if folder { choose_folder() } else { choose_file() };
            if com >= 0 {
                CoUninitialize();
            }
            chosen
        };
        let _ = send.send(chosen);
        // SAFETY: posting; fails harmlessly if the window is gone.
        unsafe { PostMessageW(window as HWND, message, 0, 0) };
    });
    receive
}

fn from_buffer(buffer: &[u16]) -> String {
    String::from_utf16_lossy(&buffer[..buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len())])
}

unsafe fn choose_file() -> Option<String> {
    let mut file = [0u16; 1024];
    let filter: Vec<u16> = "Программы и ярлыки\0*.exe;*.lnk;*.bat;*.cmd\0Все файлы\0*.*\0\0".encode_utf16().collect();
    let title = wide("Что запускать");
    // SAFETY: the structure and its buffers outlive the call.
    unsafe {
        let mut dialog: OPENFILENAMEW = std::mem::zeroed();
        dialog.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        dialog.lpstrFilter = filter.as_ptr();
        dialog.lpstrFile = file.as_mut_ptr();
        dialog.nMaxFile = file.len() as u32;
        dialog.lpstrTitle = title.as_ptr();
        // Shortcuts stay shortcuts, with their arguments.
        dialog.Flags = OFN_FILEMUSTEXIST | OFN_NODEREFERENCELINKS | OFN_NOCHANGEDIR | OFN_EXPLORER;
        (GetOpenFileNameW(&mut dialog) != 0).then(|| from_buffer(&file))
    }
}

unsafe fn choose_folder() -> Option<String> {
    let title = wide("Какую папку открывать");
    let mut name = [0u16; 260];
    // SAFETY: the structure and its buffers outlive the calls; the list is freed.
    unsafe {
        let mut dialog: BROWSEINFOW = std::mem::zeroed();
        dialog.hwndOwner = null_mut();
        dialog.pszDisplayName = name.as_mut_ptr();
        dialog.lpszTitle = title.as_ptr();
        dialog.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let list = SHBrowseForFolderW(&dialog);
        if list.is_null() {
            return None;
        }
        let mut path = [0u16; 1024];
        let ok = SHGetPathFromIDListEx(list, path.as_mut_ptr(), path.len() as u32, 0) != 0;
        CoTaskMemFree(list.cast());
        ok.then(|| from_buffer(&path))
    }
}
