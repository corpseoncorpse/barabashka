//! Barabashka: a small resident utility. One hidden window and its message loop on the main thread;
//! input hooks live on their own thread (see `drag::hooks`). Nothing polls while idle.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod command;
mod drag;
mod findmouse;
mod geometry;
mod hotkey;
mod install;
mod launch;
mod locksmith;
mod palette;
mod paths;
mod prefs;
mod profiles;
mod settings;
mod stretch;
mod topmost;
mod tray;
mod ui;
mod win;
mod zen;
mod zones;

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::win::wide;

const CLASS_NAME: &str = "Barabashka.Main";

use crate::command::Command;

/// One instance per user session: the returned handle is held until the process ends.
fn claim_instance() -> Option<HANDLE> {
    // SAFETY: a named mutex; on failure the handle is closed again.
    unsafe {
        let mutex = CreateMutexW(null_mut(), 1, wide(r"Local\Barabashka.Instance").as_ptr());
        if mutex.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            return None;
        }
        Some(mutex)
    }
}

/// `--install`: replaces the installed copy (closing a running Barabashka first) and starts it with
/// the rest of the command line.
fn install_and_restart() {
    command::send(&[Command::Quit]);
    let mut instance = None;
    for _ in 0..50 {
        instance = claim_instance();
        if instance.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let Some(mutex) = instance else {
        complain("Запущенная Barabashka не закрылась, установка отменена.");
        return;
    };
    // The old exe can stay locked for a moment after its process has let go of the name.
    let mut installed = install::copy_into_place();
    for _ in 0..20 {
        if installed.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        installed = install::copy_into_place();
    }
    // SAFETY: our own handle; the started copy claims the name again.
    unsafe { CloseHandle(mutex) };
    let exe = match installed {
        Ok(exe) => Some(exe),
        // Something must keep running: the old copy if there is one, else this one.
        Err(error) => {
            complain(&error);
            install::installed_path().filter(|p| p.exists()).or_else(|| std::env::current_exe().ok())
        }
    };
    if let Some(exe) = exe {
        let _ = std::process::Command::new(exe).args(arguments().filter(|a| a != "--install")).spawn();
    }
}

/// For errors of `--install`, when there is no tray icon to speak from.
fn complain(text: &str) {
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("Barabashka").as_ptr(), MB_ICONWARNING) };
}

/// The command line without the program. A file name may not be valid Unicode: that mustn't crash.
fn arguments() -> impl Iterator<Item = String> {
    std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned())
}

/// A panic ends the program (there is no console to see it), so it is written down first.
fn log_panics() {
    std::panic::set_hook(Box::new(|info| {
        if let Some(path) = paths::data("crash.log") {
            let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
            if text.len() > 64 * 1024 {
                text.clear();
            }
            text.push_str(&format!("{seconds} {info}
"));
            let _ = paths::write_atomic(&path, text.as_bytes());
        }
    }));
}

fn main() {
    log_panics();
    if arguments().any(|a| a == "--install") {
        install_and_restart();
        return;
    }
    let commands = command::parse(arguments());
    // `--restart`: started by the old copy on its way out, so wait for it to let go of the name.
    let restarting = arguments().any(|a| a == "--restart");
    let mut claimed = claim_instance();
    if restarting {
        for _ in 0..50 {
            if claimed.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            claimed = claim_instance();
        }
    }
    // SAFETY: plain Win32 calls with arguments that live for the duration of each call.
    unsafe {
        if claimed.is_none() {
            if !restarting {
                command::send(&commands);
            }
            return;
        }
        if commands.contains(&Command::Quit) {
            return;
        }

        let instance = GetModuleHandleW(null_mut());
        let class = wide(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassExW(&wc) == 0 {
            return;
        }

        // Never shown. A top-level (not message-only) window also hears "TaskbarCreated".
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            wide("Barabashka").as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null_mut(),
        );
        if hwnd.is_null() {
            return;
        }

        // Icons of the palette and starting programs go through COM.
        CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32);

        tray::add(hwnd);
        app::start(hwnd);
        for command in commands {
            command::post(hwnd, command);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if drag::handle_message(msg, wparam, lparam)
        || zones::handle_message(msg, wparam, lparam)
        || app::handle_message(msg, wparam, lparam)
        || locksmith::handle_message(hwnd, msg, wparam)
        || command::handle_message(hwnd, msg)
        || tray::handle_message(hwnd, msg, lparam)
    {
        return 0;
    }

    // SAFETY: forwarding the message we were given.
    unsafe {
        match msg {
            WM_COPYDATA => command::received(hwnd, lparam) as LRESULT,
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                topmost::unpin_all();
                tray::remove(hwnd);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
