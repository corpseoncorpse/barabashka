//! Starting profiles and single items. All of it happens on a short-lived thread: the shell can block,
//! and profiles may wait between items.

use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, HWND, INVALID_HANDLE_VALUE, LPARAM};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows_sys::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::profiles::{IfRunning, Item, Kind, Profile, WindowState};
use crate::tray;
use crate::win::wide;

/// Starts every enabled item of the profile; failures are reported in one notification.
pub fn profile(profile: Profile) {
    in_background(move || {
        let mut failed = Vec::new();
        for (wait, item) in profile.schedule() {
            std::thread::sleep(Duration::from_millis(u64::from(wait)));
            if let Err(error) = start(item) {
                failed.push(format!("{}: {error}", item.name));
            }
        }
        if !failed.is_empty() {
            tray::notify(&profile.name, &failed.join("\n"));
        }
    });
}

/// Starts one thing (an app from the palette).
pub fn single(item: Item) {
    in_background(move || {
        if let Err(error) = start(&item) {
            tray::notify(&item.name, &error);
        }
    });
}

fn in_background(work: impl FnOnce() + Send + 'static) {
    let spawned = std::thread::Builder::new().name("launch".into()).spawn(move || {
        // SAFETY: paired initialise / uninitialise on this thread; the shell needs COM.
        unsafe {
            let com = CoInitializeEx(null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
            work();
            if com >= 0 {
                CoUninitialize();
            }
        }
    });
    if let Err(error) = spawned {
        tray::notify("Barabashka", &error.to_string());
    }
}

pub fn expand(text: &str) -> String {
    let source = wide(text);
    // SAFETY: the first call returns the needed length, the second fills a buffer of that length.
    unsafe {
        let needed = ExpandEnvironmentStringsW(source.as_ptr(), null_mut(), 0);
        if needed == 0 {
            return text.to_owned();
        }
        let mut buffer = vec![0u16; needed as usize];
        let written = ExpandEnvironmentStringsW(source.as_ptr(), buffer.as_mut_ptr(), needed);
        String::from_utf16_lossy(&buffer[..(written.min(needed) as usize).saturating_sub(1)])
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// "Update.exe --processStart Discord.exe" names the real application in its arguments.
fn updater_target(item: &Item) -> Option<&str> {
    if !file_name(&item.target).eq_ignore_ascii_case("Update.exe") {
        return None;
    }
    let rest = item.arguments.as_deref()?.strip_prefix("--processStart ")?;
    Some(rest.trim().trim_matches('"'))
}

fn is_full_exe_path(path: &str) -> bool {
    std::path::Path::new(path).is_absolute() && path.to_ascii_lowercase().ends_with(".exe")
}

fn start(item: &Item) -> Result<(), String> {
    let target = expand(&item.target);
    if target.trim().is_empty() {
        return Err("не указано, что запускать".to_owned());
    }

    if item.if_running != IfRunning::StartNew {
        let by_name = item.process_name.as_deref().or_else(|| updater_target(item));
        let window = match by_name {
            Some(name) => running_window(name, None),
            None if matches!(item.kind, Kind::Executable | Kind::Command) && is_full_exe_path(&target) => {
                running_window(file_name(&target), Some(&target))
            }
            None => None,
        };
        if let Some(window) = window {
            if item.if_running == IfRunning::Activate {
                activate(window);
            }
            return Ok(());
        }
    }
    // A link meant for a Zen container goes to Zen as the add-on's link; without the add-on Zen
    // could not read it, so the link then opens as any other.
    if item.kind == Kind::Url
        && let Some(container) = &item.container
        && let Some(zen) = crate::zen::find().filter(crate::zen::Zen::has_addon)
    {
        let via = Item { kind: Kind::Executable, working_directory: None, ..item.clone() };
        return execute(&via, &zen.exe, Some(crate::zen::container_link(container, &target)));
    }
    let arguments = item.arguments.as_deref().filter(|a| !a.trim().is_empty()).map(expand);
    execute(item, &target, arguments)
}

pub fn activate(window: HWND) {
    // SAFETY: calls on a window that may be gone; they then fail harmlessly.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
}

/// `arguments` are passed as they are, already expanded.
fn execute(item: &Item, target: &str, arguments: Option<String>) -> Result<(), String> {
    // A Start menu application by its ID; a desktop shortcut from the same list is a path.
    let by_id = item.kind == Kind::StoreApp && !crate::palette::shell::is_shortcut_file(target);
    let file = if by_id { format!(r"shell:AppsFolder\{target}") } else { target.to_owned() };
    let directory = match item.working_directory.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(dir) => Some(expand(dir)),
        // Many applications expect to start in their own folder, as from a Start menu shortcut.
        None if matches!(item.kind, Kind::Executable | Kind::Command) => std::path::Path::new(&file)
            .parent()
            .filter(|p| p.is_absolute())
            .map(|p| p.to_string_lossy().into_owned()),
        None => None,
    }
    .filter(|d| std::path::Path::new(d).is_dir())
    .map(|d| wide(&d));
    let arguments = arguments.map(|a| wide(&a));
    let file = wide(&file);
    let verb = item.run_as_admin.then(|| wide("runas"));

    let pointer = |s: &Option<Vec<u16>>| s.as_ref().map_or(null(), |v| v.as_ptr());
    // SAFETY: all strings outlive the call; NOASYNC because this thread ends right after.
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        info.lpVerb = pointer(&verb);
        info.lpFile = file.as_ptr();
        info.lpParameters = pointer(&arguments);
        info.lpDirectory = pointer(&directory);
        info.nShow = match item.window_state {
            WindowState::Normal => SW_SHOWNORMAL,
            WindowState::Minimized => SW_SHOWMINNOACTIVE,
            WindowState::Maximized => SW_SHOWMAXIMIZED,
        };
        if ShellExecuteExW(&mut info) != 0 {
            return Ok(());
        }
        match GetLastError() {
            ERROR_CANCELLED => Err("запуск отменён".to_owned()),
            code => Err(std::io::Error::from_raw_os_error(code as i32).to_string()),
        }
    }
}

/// Process ids whose exe has this file name.
fn processes_named(name: &str) -> Vec<u32> {
    let mut found = Vec::new();
    // SAFETY: the snapshot is closed; the entry carries its size.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(name) {
                found.push(entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

/// The full path of a process; None when it can't be asked (elevated, or just gone).
pub fn process_path(id: u32) -> Option<String> {
    // SAFETY: the handle is closed; the buffer length is passed in and out.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(process);
        (ok != 0).then(|| String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

/// The main window of a running copy. A copy without one (hidden in the tray) doesn't count: starting
/// it again lets a single-instance application show itself the way it normally does.
fn running_window(name: &str, path: Option<&str>) -> Option<HWND> {
    let mut ids = processes_named(name);
    if let Some(path) = path {
        // A process that can't be asked for its path is trusted by its name.
        ids.retain(|&id| process_path(id).is_none_or(|p| p.eq_ignore_ascii_case(path)));
    }
    if ids.is_empty() {
        return None;
    }

    struct Search {
        ids: Vec<u32>,
        found: HWND,
    }
    unsafe extern "system" fn check(window: HWND, search: LPARAM) -> i32 {
        // SAFETY: `search` is the structure passed to EnumWindows below.
        unsafe {
            let search = &mut *(search as *mut Search);
            let mut id = 0;
            GetWindowThreadProcessId(window, &mut id);
            if search.ids.contains(&id)
                && IsWindowVisible(window) != 0
                && GetWindow(window, GW_OWNER).is_null()
                && GetWindowTextLengthW(window) > 0
            {
                search.found = window;
                return 0;
            }
            1
        }
    }
    let mut search = Search { ids, found: null_mut() };
    // SAFETY: the callback only runs during this call.
    unsafe { EnumWindows(Some(check), &raw mut search as LPARAM) };
    (!search.found.is_null()).then_some(search.found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_variables_and_knows_updaters() {
        assert!(!expand(r"%SystemRoot%\System32").contains('%'));
        assert_eq!(expand("plain"), "plain");
        let item = Item {
            target: r"C:\x\Update.exe".into(),
            arguments: Some("--processStart \"Discord.exe\"".into()),
            ..Item::default()
        };
        assert_eq!(updater_target(&item), Some("Discord.exe"));
    }

    #[test]
    fn finds_its_own_process() {
        let me = std::env::current_exe().unwrap();
        let ids = processes_named(file_name(me.to_str().unwrap()));
        assert!(ids.contains(&std::process::id()));
        assert!(process_path(std::process::id()).unwrap().eq_ignore_ascii_case(me.to_str().unwrap()));
    }
}

#[cfg(test)]
mod real {
    use super::*;

    /// Starts the Character Map, checks that a second start activates it instead, and closes it.
    #[test]
    #[ignore = "opens a program"]
    fn real_launch() {
        let item = Item { target: r"%SystemRoot%\System32\charmap.exe".into(), ..Item::default() };
        if !processes_named("charmap.exe").is_empty() {
            println!("SKIPPED: the Character Map is already open");
            return;
        }
        // SAFETY: initialised for the duration of the test thread.
        unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        start(&item).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let window = running_window("charmap.exe", Some(&expand(&item.target))).expect("no window");
        start(&item).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        let copies = processes_named("charmap.exe").len();
        // SAFETY: closing the program the test opened.
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        assert_eq!(copies, 1, "a second copy was started");
        assert!(start(&Item { target: r"C:\no\such.exe".into(), ..Item::default() }).is_err());
    }
}
