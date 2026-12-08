//! How far a dragged window trails the cursor. No input is injected: a feeder thread plays the mouse hook
//! (1000 positions a second, 1 px each) and a window on its own thread plays an application that needs
//! some milliseconds to redraw. Opens a real window, so it only runs on request:
//! `cargo test --release lag -- --ignored --nocapture --test-threads=1`

use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geometry::{Edges, Point};
use super::window::Drag;
use crate::win::wide;

const DURATION_MS: i32 = 800;

static WORK_MS: AtomicU64 = AtomicU64::new(0);
static LOG: Mutex<Vec<(Instant, i32, i32)>> = Mutex::new(Vec::new());
static LATEST: AtomicI32 = AtomicI32::new(0);
static PENDING: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn app_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: lparam of WM_WINDOWPOSCHANGED points to a WINDOWPOS.
    unsafe {
        if msg == WM_WINDOWPOSCHANGED {
            let pos = &*(lparam as *const WINDOWPOS);
            std::thread::sleep(Duration::from_millis(WORK_MS.load(Ordering::SeqCst)));
            LOG.lock().unwrap().push((Instant::now(), pos.x, pos.cx));
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

/// A window owned by another thread, like another application's.
fn open_app_window() -> usize {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: a window class, a window and its message loop, all on this thread.
        unsafe {
            let class = wide("Barabashka.Bench");
            let instance = GetModuleHandleW(null_mut());
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(app_proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                hbrBackground: 6 as _,
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                class.as_ptr(),
                wide("Barabashka: test").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                200,
                200,
                500,
                300,
                null_mut(),
                null_mut(),
                instance,
                null_mut(),
            );
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            send.send(hwnd as usize).unwrap();
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        }
    });
    receive.recv().unwrap()
}

fn run(hwnd: usize, work_ms: u64, resizing: bool) {
    // SAFETY: moving our own test window back to its start.
    unsafe { SetWindowPos(hwnd as HWND, null_mut(), 200, 200, 500, 300, SWP_NOZORDER | SWP_NOACTIVATE) };
    std::thread::sleep(Duration::from_millis(300));
    WORK_MS.store(work_ms, Ordering::SeqCst);
    LOG.lock().unwrap().clear();
    LATEST.store(0, Ordering::SeqCst);
    PENDING.store(false, Ordering::SeqCst);

    let edges = resizing.then_some(Edges { left: false, top: false, right: true, bottom: false });
    let drag = Drag::new(hwnd as HWND, Point { x: 0, y: 0 }, edges).unwrap();
    // SAFETY: a thread message queue for this thread.
    let consumer = unsafe {
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
        GetCurrentThreadId()
    };

    let started = Instant::now();
    let feeder = std::thread::spawn(move || {
        loop {
            let ms = (started.elapsed().as_millis() as i32).min(DURATION_MS);
            LATEST.store(ms, Ordering::SeqCst);
            if !PENDING.swap(true, Ordering::SeqCst) {
                // SAFETY: posting to the consumer thread.
                unsafe { PostThreadMessageW(consumer, WM_APP, 0, 0) };
            }
            if ms == DURATION_MS {
                break;
            }
            let next = Instant::now() + Duration::from_micros(1000);
            while Instant::now() < next {
                std::hint::spin_loop();
            }
        }
    });

    // The same steps the main window takes for an update.
    // SAFETY: a message loop on this thread.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        loop {
            GetMessageW(&mut msg, null_mut(), 0, 0);
            if msg.message == WM_APP {
                PENDING.store(false, Ordering::SeqCst);
                let x = LATEST.load(Ordering::SeqCst);
                drag.update(Point { x, y: 0 });
                if x == DURATION_MS {
                    break;
                }
            }
        }
    }
    feeder.join().unwrap();

    // Wait until the application has worked through everything it was sent.
    let mut seen = 0;
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let now = LOG.lock().unwrap().len();
        if now == seen {
            break;
        }
        seen = now;
    }

    let log = LOG.lock().unwrap();
    let travelled = |x: i32, width: i32| if resizing { width - 500 } else { x - 200 };
    let lags: Vec<f64> = log
        .iter()
        .map(|&(at, x, w)| at.duration_since(started).as_secs_f64() * 1000.0 - f64::from(travelled(x, w)))
        .collect();
    let settled = log.last().map_or(0.0, |l| l.0.duration_since(started).as_secs_f64() * 1000.0);
    println!(
        "{} app {work_ms:>2} ms: {:>4} updates, lag mean {:>6.1} ms, worst {:>6.1} ms, settles {:>6.1} ms after the mouse",
        if resizing { "resize" } else { "move  " },
        log.len(),
        lags.iter().sum::<f64>() / lags.len().max(1) as f64,
        lags.iter().copied().fold(0.0, f64::max),
        settled - f64::from(DURATION_MS),
    );
}

#[test]
#[ignore = "opens a window on the desktop"]
fn lag() {
    // SAFETY: matches the manifest of the real program.
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    let hwnd = open_app_window();
    for work_ms in [0, 4, 16] {
        run(hwnd, work_ms, false);
        run(hwnd, work_ms, true);
    }
    // SAFETY: closing our own window.
    unsafe { PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0) };
}

/// The whole chain with real (injected) input against a running barabashka.exe. Takes over the mouse for
/// a couple of seconds, so it first waits until nobody has touched the computer for a while:
/// `cargo test --release real_input -- --ignored --nocapture`
mod real {
    use super::*;
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

    fn idle_ms() -> u32 {
        let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        // SAFETY: info carries its size.
        unsafe {
            GetLastInputInfo(&mut info);
            GetTickCount().wrapping_sub(info.dwTime)
        }
    }

    fn send(input: INPUT) {
        // SAFETY: one initialised INPUT.
        unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
    }

    fn key(vk: u16, flags: u32) {
        let ki = KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 };
        send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
    }

    fn mouse(x: i32, y: i32, flags: u32) {
        // SAFETY: no preconditions.
        let (left, top, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        let mi = MOUSEINPUT {
            dx: ((x - left) * 65536 + 32768) / width,
            dy: ((y - top) * 65536 + 32768) / height,
            mouseData: 0,
            dwFlags: flags | MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            time: 0,
            dwExtraInfo: 0,
        };
        send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } });
    }

    fn rect(hwnd: usize) -> (i32, i32, i32, i32) {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: r is a valid out pointer.
        unsafe { GetWindowRect(hwnd as HWND, &mut r) };
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    /// Alt + button drag by `distance` px, 1 px a millisecond. Returns how long SendInput took at worst.
    fn drag(hwnd: usize, from: (i32, i32), distance: i32, down: u32, up: u32) -> f64 {
        // SAFETY: read-only queries.
        unsafe {
            let under = GetAncestor(WindowFromPoint(POINT { x: from.0, y: from.1 }), GA_ROOT);
            assert_eq!(under as usize, hwnd, "another window is in the way: nothing was clicked");
        }
        let mut slowest = 0.0_f64;
        mouse(from.0, from.1, 0);
        key(VK_LMENU, 0);
        std::thread::sleep(Duration::from_millis(60));
        mouse(from.0, from.1, down);
        std::thread::sleep(Duration::from_millis(30));
        for step in 1..=distance {
            let before = Instant::now();
            mouse(from.0 + step, from.1, 0);
            slowest = slowest.max(before.elapsed().as_secs_f64() * 1000.0);
            while before.elapsed() < Duration::from_micros(1000) {
                std::hint::spin_loop();
            }
        }
        mouse(from.0 + distance, from.1, up);
        key(VK_LMENU, KEYEVENTF_KEYUP);
        std::thread::sleep(Duration::from_millis(400));
        slowest
    }

    /// The visible frame, without the invisible resize borders.
    fn frame(hwnd: usize) -> crate::geometry::Rect {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: r is a valid out pointer of the stated size.
        unsafe { DwmGetWindowAttribute(hwnd as HWND, DWMWA_EXTENDED_FRAME_BOUNDS as u32, (&raw mut r).cast(), 16) };
        crate::geometry::Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }

    fn zone_windows_shown() -> bool {
        // SAFETY: a read-only search.
        unsafe { !FindWindowW(wide("Barabashka.Zone").as_ptr(), null_mut()).is_null() }
    }

    /// Drags to `to` holding Shift, either with Alt or by the title bar. Returns whether zones were shown.
    fn shift_drag(hwnd: usize, with_alt: bool, to: (i32, i32)) -> bool {
        let r = rect(hwnd);
        let from = if with_alt { (r.0 + 250, r.1 + 150) } else { (r.0 + 200, r.1 + 15) };
        // SAFETY: a read-only query.
        let under = unsafe { GetAncestor(WindowFromPoint(POINT { x: from.0, y: from.1 }), GA_ROOT) };
        assert_eq!(under as usize, hwnd, "another window is in the way: nothing was clicked");
        let pause = |ms| std::thread::sleep(Duration::from_millis(ms));
        mouse(from.0, from.1, 0);
        if with_alt {
            key(VK_LMENU, 0);
            pause(60);
        }
        mouse(from.0, from.1, MOUSEEVENTF_LEFTDOWN);
        pause(60);
        mouse(from.0 + 20, from.1 + 20, 0);
        pause(60);
        key(VK_LSHIFT, 0);
        for step in 1..=40 {
            mouse(from.0 + (to.0 - from.0) * step / 40, from.1 + (to.1 - from.1) * step / 40, 0);
            pause(8);
        }
        pause(250);
        let shown = zone_windows_shown();
        mouse(to.0, to.1, MOUSEEVENTF_LEFTUP);
        pause(150);
        key(VK_LSHIFT, KEYEVENTF_KEYUP);
        if with_alt {
            key(VK_LMENU, KEYEVENTF_KEYUP);
        }
        pause(600);
        shown
    }

    #[test]
    #[ignore = "moves the real mouse"]
    fn real_zones() {
        let Some(cursor) = prepare() else { return };
        let zones = crate::zones::zones_for_test(Point { x: 100, y: 100 });
        let hwnd = open_app_window();
        std::thread::sleep(Duration::from_millis(400));

        for (with_alt, index) in [(true, zones.len() - 1), (false, 1)] {
            // SAFETY: moving our own test window.
            unsafe { SetWindowPos(hwnd as HWND, null_mut(), 200, 200, 500, 300, SWP_NOZORDER | SWP_NOACTIVATE) };
            std::thread::sleep(Duration::from_millis(300));
            let zone = zones[index];
            let centre = ((zone.left + zone.right) / 2, (zone.top + zone.bottom) / 2);
            let shown = shift_drag(hwnd, with_alt, centre);
            let got = frame(hwnd);
            println!("alt {with_alt}: zones shown {shown}, wanted {zone:?}, got {got:?}");
            assert!(shown, "no zones appeared");
            assert_eq!(got, zone);
            assert!(!zone_windows_shown(), "the zones stayed on screen");
        }
        finish(hwnd, cursor);
    }

    fn press(vk: u16) {
        key(vk, 0);
        key(vk, KEYEVENTF_KEYUP);
        std::thread::sleep(Duration::from_millis(30));
    }

    fn palette() -> HWND {
        // SAFETY: a read-only search.
        unsafe { FindWindowW(wide("Barabashka.View").as_ptr(), wide("Barabashka: палитра").as_ptr()) }
    }

    /// Alt+Space opens the palette, typing narrows it, Esc closes it. Nothing is started.
    #[test]
    #[ignore = "types on the real keyboard"]
    fn real_palette() {
        let Some(cursor) = prepare() else { return };
        assert!(palette().is_null(), "the palette is already open");
        let started = Instant::now();
        key(VK_LMENU, 0);
        press(VK_SPACE);
        key(VK_LMENU, KEYEVENTF_KEYUP);
        while palette().is_null() && started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let window = palette();
        assert!(!window.is_null(), "Alt+Space did not open the palette");
        println!("opened in {:.0} ms", started.elapsed().as_secs_f64() * 1000.0 - 30.0);
        std::thread::sleep(Duration::from_millis(900));
        // SAFETY: a query.
        assert_eq!(unsafe { GetForegroundWindow() }, window, "the palette did not get the keyboard");
        let full = rect(window as usize);
        // Unicode input, so the keyboard layout does not matter.
        for unit in "qqqzzzxxx".encode_utf16() {
            for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
                let ki = KEYBDINPUT { wVk: 0, wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: 0 };
                send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        let narrowed = rect(window as usize);
        press(VK_ESCAPE);
        std::thread::sleep(Duration::from_millis(300));
        println!("full {full:?}, after typing nonsense {narrowed:?}");
        assert!(narrowed.3 < full.3, "typing did not narrow the list");
        assert!(palette().is_null(), "Esc did not close the palette");
        // SAFETY: the position came from GetCursorPos.
        unsafe { SetCursorPos(cursor.x, cursor.y) };
    }

    fn open_palette_and_type(text: &str) -> HWND {
        key(VK_LMENU, 0);
        press(VK_SPACE);
        key(VK_LMENU, KEYEVENTF_KEYUP);
        let started = Instant::now();
        while palette().is_null() && started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let window = palette();
        assert!(!window.is_null(), "Alt+Space did not open the palette");
        std::thread::sleep(Duration::from_millis(600));
        type_text(text);
        window
    }

    fn type_text(text: &str) {
        for unit in text.encode_utf16() {
            for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
                let ki = KEYBDINPUT { wVk: 0, wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: 0 };
                send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }

    fn chord(keys: &[u16]) {
        for &k in keys {
            key(k, 0);
        }
        for &k in keys.iter().rev() {
            key(k, KEYEVENTF_KEYUP);
        }
        std::thread::sleep(Duration::from_millis(300));
    }

    /// The calculator copies its answer on Enter; Ctrl+K opens the actions of an application, and
    /// Ctrl+Shift+C copies where its program is. Puts text on the clipboard; starts nothing.
    #[test]
    #[ignore = "types on the real keyboard"]
    fn real_palette_extras() {
        let Some(cursor) = prepare() else { return };
        assert!(palette().is_null(), "the palette is already open");
        let saved = crate::ui::input::clipboard_text();

        // Ctrl+A selects what was typed, and typing replaces it.
        open_palette_and_type("qqq zzz");
        chord(&[VK_CONTROL, 0x41]);
        type_text("15*340+10%");
        press(VK_RETURN);
        std::thread::sleep(Duration::from_millis(300));
        assert!(palette().is_null(), "Enter did not close the palette");
        assert_eq!(crate::ui::input::clipboard_text().as_deref(), Some("5610"));

        let window = open_palette_and_type("windhawk");
        let closed = rect(window as usize);
        chord(&[VK_CONTROL, 0x4B]);
        let open = rect(window as usize);
        println!("without actions {closed:?}, with them {open:?}");
        assert!(open.3 > closed.3, "Ctrl+K did not show the actions");
        chord(&[VK_CONTROL, 0x4B]);
        assert_eq!(rect(window as usize), closed, "Ctrl+K again did not hide them");
        chord(&[VK_CONTROL, VK_SHIFT, 0x43]);
        assert!(palette().is_null(), "Ctrl+Shift+C did not close the palette");
        let copied = crate::ui::input::clipboard_text().unwrap_or_default();
        println!("copied {copied}");
        if let Some(text) = saved {
            crate::win::set_clipboard(&text);
        }
        assert!(copied.to_lowercase().ends_with("windhawk.exe"), "copied {copied:?}");

        // Ctrl+E on a profile opens the settings on it.
        if crate::profiles::load().is_ok_and(|list| !list.is_empty()) {
            let name = crate::profiles::load().unwrap()[0].name.clone();
            open_palette_and_type(&name);
            chord(&[VK_CONTROL, 0x45]);
            std::thread::sleep(Duration::from_millis(500));
            let settings = view("Настройки Barabashka");
            assert!(!settings.is_null(), "Ctrl+E did not open the settings");
            // SAFETY: closing the window the test opened.
            unsafe { PostMessageW(settings, WM_CLOSE, 0, 0) };
        }
        // SAFETY: the position came from GetCursorPos.
        unsafe { SetCursorPos(cursor.x, cursor.y) };
    }

    fn spotlight() -> HWND {
        // SAFETY: a read-only search.
        unsafe { FindWindowW(wide("Barabashka.Spotlight").as_ptr(), null_mut()) }
    }

    fn tap_ctrl() {
        key(VK_LCONTROL, 0);
        std::thread::sleep(Duration::from_millis(60));
        key(VK_LCONTROL, KEYEVENTF_KEYUP);
        std::thread::sleep(Duration::from_millis(90));
    }

    /// Two presses of left Ctrl show the spotlight, any key hides it; Ctrl+C-like use does not show it.
    #[test]
    #[ignore = "types on the real keyboard"]
    fn real_find_mouse() {
        let Some(_) = prepare() else { return };
        assert!(spotlight().is_null());
        tap_ctrl();
        std::thread::sleep(Duration::from_millis(700));
        assert!(spotlight().is_null(), "one press was enough");
        // Ctrl with another key in between must not count.
        tap_ctrl();
        press(VK_F24);
        tap_ctrl();
        std::thread::sleep(Duration::from_millis(300));
        assert!(spotlight().is_null(), "shown despite another key in between");
        std::thread::sleep(Duration::from_millis(600));

        tap_ctrl();
        tap_ctrl();
        std::thread::sleep(Duration::from_millis(700));
        assert!(!spotlight().is_null(), "two presses did not show the spotlight");
        press(VK_F24);
        std::thread::sleep(Duration::from_millis(300));
        assert!(spotlight().is_null(), "a key did not hide it");
    }

    /// The "always on top" action on a window of ours, and the Explorer command handed to the
    /// running instance.
    #[test]
    #[ignore = "opens windows"]
    fn real_topmost_and_commands() {
        let Some(cursor) = prepare() else { return };
        let hwnd = open_app_window();
        // SAFETY: our own test window; the main window of the running program.
        unsafe {
            SetWindowPos(hwnd as HWND, HWND_NOTOPMOST, 200, 200, 500, 300, SWP_NOACTIVATE);
            std::thread::sleep(Duration::from_millis(300));
            // A click gives it the focus.
            SetWindowPos(hwnd as HWND, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            mouse(450, 350, 0);
            mouse(450, 350, MOUSEEVENTF_LEFTDOWN);
            mouse(450, 350, MOUSEEVENTF_LEFTUP);
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(GetForegroundWindow() as usize, hwnd, "the test window did not get the focus");
            let main = FindWindowW(wide("Barabashka.Main").as_ptr(), wide("Barabashka").as_ptr());
            let topmost = || GetWindowLongPtrW(hwnd as HWND, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            PostMessageW(main, WM_HOTKEY, crate::app::HOTKEY_TOP as usize, 0);
            std::thread::sleep(Duration::from_millis(300));
            assert!(topmost(), "not pinned");
            PostMessageW(main, WM_HOTKEY, crate::app::HOTKEY_TOP as usize, 0);
            std::thread::sleep(Duration::from_millis(300));
            assert!(!topmost(), "not unpinned");
        }
        finish(hwnd, cursor);

        // What the context menu entry does.
        let file = std::env::current_exe().unwrap();
        crate::command::send(&[crate::command::Command::Locksmith(file.to_string_lossy().into_owned())]);
        std::thread::sleep(Duration::from_millis(1500));
        // SAFETY: a search and closing the window we caused to open.
        unsafe {
            let window = FindWindowW(wide("Barabashka.View").as_ptr(), wide("Кто занимает файл?").as_ptr());
            assert!(!window.is_null(), "File Locksmith did not open");
            PostMessageW(window, WM_CLOSE, 0, 0);
        }
    }

    fn data(name: &str) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(crate::paths::data(name).unwrap()).unwrap()).unwrap()
    }

    fn view(title: &str) -> HWND {
        // SAFETY: a read-only search.
        unsafe { FindWindowW(wide("Barabashka.View").as_ptr(), wide(title).as_ptr()) }
    }

    /// A mouse message at client pixel (x, y) of one of our windows.
    fn post_mouse(window: HWND, msg: u32, x: i32, y: i32) {
        let at = ((x as u16 as u32) | ((y as u16 as u32) << 16)) as LPARAM;
        // SAFETY: posting to a window of the running program.
        unsafe {
            PostMessageW(window, WM_MOUSEMOVE, 0, at);
            PostMessageW(window, msg, 0, at);
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    /// Settings window and zone editor, driven by window messages. Everything changed is changed back.
    #[test]
    #[ignore = "opens windows and writes the real files"]
    fn real_windows() {
        let Some(_) = prepare() else { return };
        let before = (data("profiles.json"), data("zones.json"));
        let names = |v: &serde_json::Value| v["profiles"].as_array().unwrap().len();

        crate::command::send(&[crate::command::Command::Settings]);
        std::thread::sleep(Duration::from_millis(700));
        let window = view("Настройки Barabashka");
        assert!(!window.is_null(), "the settings did not open");
        // SAFETY: a query.
        let scale = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window) } as f32 / 96.0;
        let click = |x: i32, y: i32| post_mouse(window, WM_LBUTTONUP, (x as f32 * scale) as i32, (y as f32 * scale) as i32);
        click(100, 156); // the profiles page
        click(870, 62); // a new profile; its page opens
        assert_eq!(names(&data("profiles.json")), names(&before.0) + 1, "no profile was added");
        click(900, 62); // delete
        assert_eq!(names(&data("profiles.json")), names(&before.0) + 1, "deleted without confirmation");
        click(900, 62); // at once, like a double-click
        assert_eq!(names(&data("profiles.json")), names(&before.0) + 1, "a double-click deleted it");
        std::thread::sleep(Duration::from_millis(1200));
        click(900, 62);
        assert_eq!(data("profiles.json")["profiles"], before.0["profiles"], "the profiles differ afterwards");

        click(100, 200); // the zones page
        click(874, 192); // edit the first monitor
        std::thread::sleep(Duration::from_millis(600));
        let editor = view("Barabashka: редактор зон");
        assert!(!editor.is_null(), "the editor did not open");
        let r = rect(editor as usize);
        let (x, y) = (r.2 / 6, r.3 / 5);
        let save = || {
            // SAFETY: Enter saves and closes.
            unsafe { PostMessageW(editor, WM_KEYDOWN, VK_RETURN as usize, 0) };
            std::thread::sleep(Duration::from_millis(600));
        };
        let zones = |v: &serde_json::Value| {
            v["monitors"].as_array().unwrap().iter().map(|m| m["layout"]["cells"].to_string()).collect::<Vec<_>>()
        };
        post_mouse(editor, WM_LBUTTONDOWN, x, y); // split
        post_mouse(editor, WM_LBUTTONUP, x, y);
        save();
        assert!(view("Barabashka: редактор зон").is_null(), "the editor stayed open");
        assert_ne!(zones(&data("zones.json")), zones(&before.1), "the split was not saved");

        click(874, 192);
        std::thread::sleep(Duration::from_millis(600));
        let editor = view("Barabashka: редактор зон");
        post_mouse(editor, WM_RBUTTONUP, x, y); // merge across the new line
        // SAFETY: as above.
        unsafe { PostMessageW(editor, WM_KEYDOWN, VK_RETURN as usize, 0) };
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(data("zones.json"), before.1, "the zones differ afterwards");

        // SAFETY: closing the settings.
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        std::thread::sleep(Duration::from_millis(300));
        assert!(view("Настройки Barabashka").is_null());
    }

    /// Waits for a quiet computer. Returns where the cursor was.
    fn prepare() -> Option<POINT> {
        // SAFETY: matches the manifest of the real program; the window search reads only.
        unsafe {
            windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
            let main = FindWindowW(wide("Barabashka.Main").as_ptr(), wide("Barabashka").as_ptr());
            assert!(!main.is_null(), "barabashka.exe is not running");
        }
        let deadline = Instant::now() + Duration::from_secs(90);
        while idle_ms() < 5000 {
            if Instant::now() > deadline {
                println!("SKIPPED: the computer was in use the whole time");
                return None;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let mut cursor = POINT { x: 0, y: 0 };
        // SAFETY: a valid out pointer.
        unsafe { GetCursorPos(&mut cursor) };
        WORK_MS.store(4, Ordering::SeqCst);
        Some(cursor)
    }

    /// Puts the cursor back and closes the test window.
    fn finish(hwnd: usize, cursor: POINT) {
        // SAFETY: our own window; the cursor position came from GetCursorPos.
        unsafe {
            SetCursorPos(cursor.x, cursor.y);
            PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }

    #[test]
    #[ignore = "moves the real mouse"]
    fn real_input() {
        let Some(cursor) = prepare() else { return };
        let hwnd = open_app_window();
        std::thread::sleep(Duration::from_millis(400));

        let before = rect(hwnd);
        let slow_move = drag(hwnd, (before.0 + 250, before.1 + 150), 300, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP);
        let moved = rect(hwnd);
        let grab = (moved.0 + moved.2 - 30, moved.1 + moved.3 / 2);
        let slow_resize = drag(hwnd, grab, 200, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP);
        let resized = rect(hwnd);

        finish(hwnd, cursor);
        println!("start {before:?}, after move {moved:?}, after resize {resized:?}");
        println!("slowest mouse event: {slow_move:.1} ms while moving, {slow_resize:.1} ms while resizing");
        assert!((moved.0 - before.0 - 300).abs() <= 3, "the move did not follow the mouse");
        assert_eq!((moved.2, moved.3), (before.2, before.3), "moving changed the size");
        assert!((resized.2 - moved.2 - 200).abs() <= 3, "the resize did not follow the mouse");
        assert_eq!(resized.0, moved.0, "resizing the right side moved the window");
    }
}
