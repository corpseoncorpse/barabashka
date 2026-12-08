//! Which processes use a file or something inside a folder: their open handles and loaded modules.
//! The same idea as PowerToys File Locksmith. Processes of administrators can't be looked into
//! without being one.

use std::collections::HashMap;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::*;

use crate::launch::process_path;
use crate::win::wide;

pub struct Holder {
    pub id: u32,
    /// When it was started: Windows reuses ids, so both must match before it is ended. 0: unknown.
    pub started: u64,
    pub name: String,
    /// Up to a few of the files it holds.
    pub files: Vec<String>,
    pub count: usize,
}

const KEPT_FILES: usize = 4;

/// Lower case, without the "\\?\" prefix.
fn normalize(path: &str) -> String {
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    };
    path.to_lowercase()
}

/// Whether `path` is the target or lies inside it. Both normalized.
fn inside(path: &str, target: &str) -> bool {
    path.strip_prefix(target.trim_end_matches('\\'))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

fn path_of(handle: HANDLE) -> Option<String> {
    let mut buffer = vec![0u16; 1024];
    loop {
        // SAFETY: the buffer length is passed along.
        let len = unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), buffer.len() as u32, 0) } as usize;
        if len == 0 {
            return None;
        }
        if len < buffer.len() {
            return Some(String::from_utf16_lossy(&buffer[..len]));
        }
        buffer.resize(len + 1, 0);
    }
}

fn open_for_name(path: &str) -> HANDLE {
    // SAFETY: opening with no access rights, only to ask about the file.
    unsafe {
        CreateFileW(
            wide(path).as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    }
}

/// The target as the system spells it (long names, no links), so that it compares with handle paths.
fn canonical(path: &str) -> String {
    let handle = open_for_name(path);
    if handle == INVALID_HANDLE_VALUE {
        return normalize(path);
    }
    let full = path_of(handle);
    // SAFETY: our own handle.
    unsafe { CloseHandle(handle) };
    normalize(full.as_deref().unwrap_or(path))
}

#[repr(C)]
#[derive(Clone, Copy)]
struct HandleEntry {
    object: usize,
    process: usize,
    handle: usize,
    access: u32,
    trace: u16,
    kind: u16,
    attributes: u32,
    reserved: u32,
}

/// Every open handle in the system.
fn all_handles() -> Vec<HandleEntry> {
    const EXTENDED_HANDLES: u32 = 64;
    const LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
    type Query = unsafe extern "system" fn(u32, *mut usize, u32, *mut u32) -> i32;
    // SAFETY: ntdll is always loaded and the export has this signature.
    let query: Query = unsafe {
        let ntdll = GetModuleHandleW(wide("ntdll.dll").as_ptr());
        match GetProcAddress(ntdll, c"NtQuerySystemInformation".as_ptr().cast()) {
            Some(f) => std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(f),
            None => return Vec::new(),
        }
    };
    let mut size = 1 << 22; // bytes
    while size <= 1 << 28 {
        let mut buffer = vec![0usize; size / size_of::<usize>()];
        let mut needed = 0;
        // SAFETY: the buffer is `size` bytes, aligned for the structures.
        let status = unsafe { query(EXTENDED_HANDLES, buffer.as_mut_ptr(), size as u32, &mut needed) };
        if status == LENGTH_MISMATCH {
            size = (needed as usize + (1 << 20)).max(size * 2);
            continue;
        }
        if status < 0 {
            break;
        }
        // The header is the number of entries and a reserved word.
        let count = buffer[0].min((size - 2 * size_of::<usize>()) / size_of::<HandleEntry>());
        // SAFETY: `count` entries lie after the header, inside the buffer.
        return unsafe { std::slice::from_raw_parts(buffer[2..].as_ptr().cast::<HandleEntry>(), count) }.to_vec();
    }
    Vec::new()
}

/// Looks at handles from `next` on, sending the paths of files on disk. Runs on its own thread,
/// because asking about some handles never returns.
fn name_handles(entries: Arc<Vec<HandleEntry>>, next: Arc<AtomicUsize>, send: mpsc::Sender<(u32, String)>) {
    let mut processes: HashMap<usize, HANDLE> = HashMap::new();
    loop {
        let index = next.fetch_add(1, Ordering::SeqCst);
        let Some(entry) = entries.get(index) else { break };
        // SAFETY: handles opened and duplicated here are closed here.
        unsafe {
            let process = *processes
                .entry(entry.process)
                .or_insert_with(|| OpenProcess(PROCESS_DUP_HANDLE, 0, entry.process as u32));
            if process.is_null() {
                continue;
            }
            let mut copy: HANDLE = null_mut();
            if DuplicateHandle(process, entry.handle as HANDLE, GetCurrentProcess(), &mut copy, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
                continue;
            }
            if GetFileType(copy) == FILE_TYPE_DISK
                && let Some(path) = path_of(copy)
            {
                let _ = send.send((entry.process as u32, path));
            }
            CloseHandle(copy);
        }
    }
    for process in processes.into_values().filter(|p| !p.is_null()) {
        // SAFETY: opened above.
        unsafe { CloseHandle(process) };
    }
}

/// The (process, path) pairs of all open files.
fn open_files() -> Option<Vec<(u32, String)>> {
    // Our own handle on a file tells which type number files have in this Windows.
    let probe = open_for_name(&std::env::current_exe().ok()?.to_string_lossy());
    let entries = all_handles();
    // SAFETY: no preconditions.
    let me = unsafe { GetCurrentProcessId() } as usize;
    let file_kind = entries.iter().find(|e| e.process == me && e.handle == probe as usize).map(|e| e.kind);
    // SAFETY: our own handle.
    unsafe { CloseHandle(probe) };
    let file_kind = file_kind?;
    let entries: Arc<Vec<_>> =
        Arc::new(entries.into_iter().filter(|e| e.kind == file_kind && e.process != me).collect());

    let next = Arc::new(AtomicUsize::new(0));
    let (send, receive) = mpsc::channel();
    let spawn = |send: mpsc::Sender<(u32, String)>| {
        let (entries, next) = (entries.clone(), next.clone());
        let _ = std::thread::Builder::new().name("handles".into()).spawn(move || name_handles(entries, next, send));
    };
    spawn(send.clone());
    let mut found = Vec::new();
    let mut seen = 0;
    let mut stuck = 0;
    loop {
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(file) => found.push(file),
            Err(_) => {
                let now = next.load(Ordering::SeqCst);
                if now >= entries.len() && now == seen {
                    break;
                }
                // No progress for a while: leave that thread to its fate and go on without it.
                stuck = if now == seen { stuck + 1 } else { 0 };
                seen = now;
                if stuck >= 5 {
                    stuck = 0;
                    spawn(send.clone());
                }
            }
        }
    }
    Some(found)
}

/// (process id, exe name) of everything running.
fn processes() -> Vec<(u32, String)> {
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
            found.push((entry.th32ProcessID, String::from_utf16_lossy(&entry.szExeFile[..len])));
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

/// The exe and libraries a process has loaded.
fn modules(process: u32) -> Vec<String> {
    let mut found = Vec::new();
    // SAFETY: the snapshot is closed; the entry carries its size.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, process);
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: MODULEENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
        let mut more = Module32FirstW(snapshot, &mut entry);
        while more != 0 {
            let len = entry.szExePath.iter().position(|&c| c == 0).unwrap_or(entry.szExePath.len());
            found.push(String::from_utf16_lossy(&entry.szExePath[..len]));
            more = Module32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

/// Processes using any of the targets, the busiest first. Takes a second or two.
/// None when the system would not tell: that is not the same as "nobody".
pub fn holders(targets: &[String]) -> Option<Vec<Holder>> {
    let targets: Vec<String> = targets.iter().map(|t| canonical(t)).collect();
    let matches = |path: &str| {
        let path = normalize(path);
        targets.iter().any(|t| inside(&path, t))
    };
    let names: HashMap<u32, String> = processes().into_iter().collect();
    // SAFETY: no preconditions.
    let me = unsafe { GetCurrentProcessId() };

    let mut held: HashMap<u32, Vec<String>> = HashMap::new();
    let mut add = |id: u32, path: String| {
        if matches(&path) {
            let path = path.strip_prefix(r"\\?\").map_or_else(|| path.clone(), str::to_owned);
            let files = held.entry(id).or_default();
            if !files.iter().any(|f| f.eq_ignore_ascii_case(&path)) {
                files.push(path);
            }
        }
    };
    for (id, path) in open_files()? {
        add(id, path);
    }
    for &id in names.keys().filter(|&&id| id != me && id > 4) {
        for path in modules(id) {
            add(id, path);
        }
    }

    let mut result: Vec<Holder> = held
        .into_iter()
        .map(|(id, mut files)| {
            files.sort();
            let name = names
                .get(&id)
                .cloned()
                .or_else(|| process_path(id))
                .unwrap_or_else(|| format!("процесс {id}"));
            let count = files.len();
            files.truncate(KEPT_FILES);
            Holder { id, started: process_started(id), name, files, count }
        })
        .collect();
    result.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    Some(result)
}

/// The creation time of an open process; 0 when it can't be read.
unsafe fn started(process: HANDLE) -> u64 {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: four valid out pointers.
    if unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return 0;
    }
    (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
}

fn process_started(id: u32) -> u64 {
    // SAFETY: the handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return 0;
        }
        let time = started(process);
        CloseHandle(process);
        time
    }
}

/// A process that has been told to end.
pub struct Ending(usize);

impl Ending {
    /// Waits (a short while) until it is gone. Not for the main thread.
    pub fn wait(self) {
        // SAFETY: our own handle, open until drop.
        unsafe { WaitForSingleObject(self.0 as HANDLE, 2000) };
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        // SAFETY: opened in `terminate`, closed once.
        unsafe { CloseHandle(self.0 as HANDLE) };
    }
}

/// Ends the process that was seen: same id and same start time. None when Windows refuses (rights,
/// or it is gone, or the id now belongs to someone else).
pub fn terminate(id: u32, seen_started: u64) -> Option<Ending> {
    // SAFETY: the handle is closed, here or by `Ending`.
    unsafe {
        let access = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = OpenProcess(access, 0, id);
        if process.is_null() {
            return None;
        }
        let ending = Ending(process as usize);
        (seen_started != 0 && started(process) == seen_started && TerminateProcess(process, 1) != 0).then_some(ending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;

    #[test]
    fn knows_what_is_inside_what() {
        assert!(inside(r"c:\a\b.txt", r"c:\a"));
        assert!(inside(r"c:\a", r"c:\a"));
        assert!(inside(r"c:\a\b.txt", r"c:\"));
        assert!(!inside(r"c:\ab\b.txt", r"c:\a"));
        assert_eq!(normalize(r"\\?\C:\Dir"), r"c:\dir");
        assert_eq!(normalize(r"\\?\UNC\server\share"), r"\\server\share");
    }

    /// A child process holds a file open; we must find it by the file and by its folder.
    #[test]
    fn finds_who_holds_a_file() {
        let dir = std::env::temp_dir().join(format!("barabashka-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("held.txt");
        // The command line keeps held.txt open for writing while ping runs.
        let mut child = std::process::Command::new("cmd")
            .raw_arg(r#"/c "ping -n 30 127.0.0.1 >nul 3>>held.txt""#)
            .current_dir(&dir)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(700));
        let by_file = holders(&[file.to_string_lossy().into_owned()]).unwrap();
        let by_folder = holders(&[dir.to_string_lossy().into_owned()]).unwrap();
        let ids: Vec<u32> = by_folder.iter().map(|h| h.id).collect();
        // Only the ping the command line started: never whatever else happens to look into the folder.
        for holder in by_folder.iter().filter(|h| h.name.eq_ignore_ascii_case("ping.exe")) {
            assert!(terminate(holder.id, holder.started + 1).is_none(), "ended despite another start time");
            if let Some(ending) = terminate(holder.id, holder.started) {
                ending.wait();
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        std::thread::sleep(Duration::from_millis(200));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!by_file.is_empty(), "nobody found holding the file");
        assert!(ids.contains(&child.id()), "the command line (current folder) is missing: {ids:?}");
    }
}
