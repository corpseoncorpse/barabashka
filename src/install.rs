//! Autostart and the entry in Explorer's classic context menu, both for the current user only. They
//! point at a copy of the program in %LocalAppData%\Programs\Barabashka, which survives rebuilds.

use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Registry::*;

use crate::tray;
use crate::win::wide;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "Barabashka";
const MENU_KEYS: [&str; 2] =
    [r"Software\Classes\*\shell\Barabashka.Locksmith", r"Software\Classes\Directory\shell\Barabashka.Locksmith"];
const MENU_TEXT: &str = "Кто занимает файл? (Барабашка)";

pub fn installed_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Programs\Barabashka\barabashka.exe"))
}

/// Puts a copy of this exe in its place and returns that path.
pub fn copy_into_place() -> Result<PathBuf, String> {
    let target = installed_path().ok_or("нет папки LocalAppData")?;
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    if current.to_string_lossy().eq_ignore_ascii_case(&target.to_string_lossy()) {
        return Ok(target);
    }
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::copy(current, &target).map_err(|e| format!("не копируется в {}: {e}", target.display()))?;
    Ok(target)
}

fn check(code: u32) -> Result<(), String> {
    match code {
        0 => Ok(()),
        code => Err(std::io::Error::from_raw_os_error(code as i32).to_string()),
    }
}

/// Writes a string value; `name` None is the key's default value.
fn write(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    let data = wide(value);
    let name = name.map(wide);
    // SAFETY: NUL-terminated strings; the size includes the terminator.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            name.as_ref().map_or(null(), |n| n.as_ptr()),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    })
}

fn exists(key: &str, name: Option<&str>) -> bool {
    let name = name.map(wide);
    // SAFETY: only asking whether the value is there.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            name.as_ref().map_or(null(), |n| n.as_ptr()),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            null_mut(),
        ) == 0
    }
}

fn ignore_missing(code: u32) -> Result<(), String> {
    if code == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(code) }
}

pub fn autostart_enabled() -> bool {
    exists(RUN_KEY, Some(VALUE))
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    if on {
        let exe = copy_into_place()?;
        write(RUN_KEY, Some(VALUE), &format!("\"{}\"", exe.display()))
    } else {
        // SAFETY: deleting our own value.
        ignore_missing(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide(VALUE).as_ptr()) })
    }
}

pub fn menu_enabled() -> bool {
    exists(MENU_KEYS[0], None)
}

pub fn set_menu(on: bool) -> Result<(), String> {
    if on {
        let exe = copy_into_place()?;
        for key in MENU_KEYS {
            write(key, None, MENU_TEXT)?;
            // Down among the tools (where PowerToys' File Locksmith was), with our ghost.
            write(key, Some("Position"), "Bottom")?;
            write(key, Some("Icon"), &format!("\"{}\",0", exe.display()))?;
            write(&format!(r"{key}\command"), None, &format!("\"{}\" --locksmith \"%1\"", exe.display()))?;
        }
    } else {
        for key in MENU_KEYS {
            // SAFETY: deleting the keys we created.
            ignore_missing(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(key).as_ptr()) })?;
        }
    }
    Ok(())
}

pub fn report(result: Result<(), String>) {
    if let Err(error) = result {
        tray::notify("Barabashka", &error);
    }
}
