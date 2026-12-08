//! Low-level input hooks on a dedicated thread, for Alt-dragging and for Find My Mouse.
//!
//! Only the keyboard hook is always installed. The mouse hook exists only while Alt is held, a drag is
//! running or a double press of Ctrl is under way, so ordinary mouse movement never wakes the process.
//! The callbacks do as little as possible: Windows silently removes a hook that answers too slowly.

use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::window::target_at;
use super::{WM_DRAG_END, WM_DRAG_MOVE_START, WM_DRAG_RESIZE_START, WM_DRAG_UPDATE, WM_MOUSE_FIND, WM_MOUSE_FOUND};
use crate::findmouse::{self, gesture::Tap};
use crate::geometry::Point;

/// Marks the key strokes we inject ourselves.
const OWN_INPUT: usize = 0x4241_5241;
/// A virtual key nothing is bound to.
const UNUSED_KEY: u16 = 0xE8;
const WM_CONFIGURE: u32 = WM_APP + 1;
const FEATURE_ALT_DRAG: u32 = 1;
const FEATURE_FIND_MOUSE: u32 = 2;
/// Combinations another program holds, caught here before it sees them.
const FEATURE_TAKE_OVER: u32 = 4;
/// lparam of the WM_HOTKEY we post for a combination caught by the hook.
pub const TAKEN_OVER: LPARAM = 0x4242;
static MAIN_WINDOW: AtomicUsize = AtomicUsize::new(0);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static LATEST_POINT: AtomicIsize = AtomicIsize::new(0);
static UPDATE_PENDING: AtomicBool = AtomicBool::new(false);
static FEATURES: AtomicU32 = AtomicU32::new(0);
/// What the settings ask for; the hook thread is told the sum of this and the taken combinations.
static REQUESTED: AtomicU32 = AtomicU32::new(0);
/// (MOD_* modifiers, virtual key, hotkey id).
static TAKEN: Mutex<Vec<(u32, u16, i32)>> = Mutex::new(Vec::new());

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Left = 1,
    Right = 2,
}

thread_local! {
    static KEYBOARD_HOOK: Cell<usize> = const { Cell::new(0) };
    static MOUSE_HOOK: Cell<usize> = const { Cell::new(0) };
    static DRAGGING: Cell<Option<Button>> = const { Cell::new(None) };
    /// Buttons whose press the applications never saw, so they mustn't see the release either.
    static SWALLOWED: Cell<u8> = const { Cell::new(0) };
    static ALT_HELD: Cell<bool> = const { Cell::new(false) };
    static TAP: Cell<Tap> = const { Cell::new(Tap::Idle) };
    /// The key of a caught combination while it is held: its repeats and release are swallowed too.
    static CAUGHT: Cell<u16> = const { Cell::new(0) };
}

fn pack(p: Point) -> isize {
    (u64::from(p.x as u32) | (u64::from(p.y as u32) << 32)) as isize
}

pub fn unpack(value: LPARAM) -> Point {
    let v = value as u64;
    Point { x: v as u32 as i32, y: (v >> 32) as u32 as i32 }
}

/// The newest cursor position; moves that arrived meanwhile are folded into one.
pub fn take_latest_point() -> Point {
    UPDATE_PENDING.store(false, Ordering::SeqCst);
    unpack(LATEST_POINT.load(Ordering::SeqCst))
}

fn post(msg: u32, wparam: WPARAM, lparam: LPARAM) {
    // SAFETY: posting never blocks; a destroyed window just makes it fail.
    unsafe { PostMessageW(MAIN_WINDOW.load(Ordering::SeqCst) as HWND, msg, wparam, lparam) };
}

/// Starts the hook thread, with no hooks yet. Messages go to `main_window`.
pub fn start(main_window: HWND) {
    MAIN_WINDOW.store(main_window as usize, Ordering::SeqCst);
    let (ready, wait) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("input-hooks".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            // SAFETY: a plain message loop; hooks are installed and removed on this thread only.
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                let mut msg: MSG = std::mem::zeroed();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE); // creates the thread's queue
                HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
                let _ = ready.send(());
                // Lock screen, Ctrl+Alt+Del, an administrator prompt.
                SetWinEventHook(
                    EVENT_SYSTEM_DESKTOPSWITCH,
                    EVENT_SYSTEM_DESKTOPSWITCH,
                    null_mut(),
                    Some(on_desktop_switch),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    if msg.message == WM_CONFIGURE {
                        apply_features(msg.wParam as u32);
                    }
                }
            }
        })
        .expect("cannot start the input thread");
    let _ = wait.recv();
}

pub fn configure(alt_drag: bool, find_mouse: bool) {
    let features = if alt_drag { FEATURE_ALT_DRAG } else { 0 } | if find_mouse { FEATURE_FIND_MOUSE } else { 0 };
    REQUESTED.store(features, Ordering::SeqCst);
    send_features();
}

/// Combinations (MOD_* modifiers, key, hotkey id) that RegisterHotKey refused because another program
/// holds them. The keyboard hook sees keys before that program does: it swallows them and posts
/// WM_HOTKEY(id, TAKEN_OVER) to the main window instead.
pub fn take_over(combinations: Vec<(u32, u16, i32)>) {
    *taken() = combinations;
    send_features();
}

fn taken() -> std::sync::MutexGuard<'static, Vec<(u32, u16, i32)>> {
    TAKEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn send_features() {
    let take_over = if taken().is_empty() { 0 } else { FEATURE_TAKE_OVER };
    let features = REQUESTED.load(Ordering::SeqCst) | take_over;
    // SAFETY: posting to our own thread.
    unsafe { PostThreadMessageW(HOOK_THREAD.load(Ordering::SeqCst), WM_CONFIGURE, features as usize, 0) };
}

fn has(feature: u32) -> bool {
    FEATURES.load(Ordering::SeqCst) & feature != 0
}

/// The keyboard hook exists while any feature that needs it is on.
fn apply_features(features: u32) {
    FEATURES.store(features, Ordering::SeqCst);
    if !has(FEATURE_ALT_DRAG) {
        DRAGGING.set(None);
        ALT_HELD.set(false);
    }
    if !has(FEATURE_FIND_MOUSE) {
        TAP.set(Tap::Idle);
    }
    if !has(FEATURE_TAKE_OVER) {
        CAUGHT.set(0);
    }
    sync_mouse_hook();
    let installed = KEYBOARD_HOOK.get();
    if features != 0 && installed == 0 {
        // SAFETY: the callback has the required signature and lives as long as the program.
        let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), GetModuleHandleW(null_mut()), 0) };
        KEYBOARD_HOOK.set(hook as usize);
    } else if features == 0 && installed != 0 {
        // SAFETY: the handle came from SetWindowsHookExW on this thread.
        unsafe { UnhookWindowsHookEx(installed as HHOOK) };
        KEYBOARD_HOOK.set(0);
    }
}

/// Input went somewhere we can't see, so what we believe is held down may not be. Also takes fresh
/// hooks: Windows drops one that once answered too late, without saying so.
unsafe extern "system" fn on_desktop_switch(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if DRAGGING.replace(None).is_some() {
        post(WM_DRAG_END, 0, LATEST_POINT.load(Ordering::SeqCst));
    }
    SWALLOWED.set(0);
    ALT_HELD.set(false);
    TAP.set(Tap::Idle);
    for slot in [&KEYBOARD_HOOK, &MOUSE_HOOK] {
        let hook = slot.replace(0);
        if hook != 0 {
            // SAFETY: installed on this thread; fails harmlessly if Windows has dropped it already.
            unsafe { UnhookWindowsHookEx(hook as HHOOK) };
        }
    }
    apply_features(FEATURES.load(Ordering::SeqCst));
}

/// Installs or removes the mouse hook according to what is going on right now.
fn sync_mouse_hook() {
    let wanted = DRAGGING.get().is_some() || SWALLOWED.get() != 0 || ALT_HELD.get() || TAP.get().active();
    let installed = MOUSE_HOOK.get();
    if wanted && installed == 0 {
        // SAFETY: as for the keyboard hook.
        let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), GetModuleHandleW(null_mut()), 0) };
        MOUSE_HOOK.set(hook as usize);
    } else if !wanted && installed != 0 {
        MOUSE_HOOK.set(0);
        // SAFETY: the handle came from SetWindowsHookExW on this thread.
        unsafe { UnhookWindowsHookEx(installed as HHOOK) };
    }
}

fn double_click_time() -> u32 {
    // SAFETY: no preconditions.
    unsafe { GetDoubleClickTime() }
}

fn is_down(key: u16) -> bool {
    // SAFETY: no preconditions.
    (unsafe { GetAsyncKeyState(i32::from(key)) }) < 0
}

/// Alt released after a click that the application never saw would open its menu bar.
/// A harmless key in between tells Windows that Alt was used for something else.
pub fn suppress_menu() {
    let key = |flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: UNUSED_KEY, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: OWN_INPUT },
        },
    };
    let inputs = [key(0), key(KEYEVENTF_KEYUP)];
    // SAFETY: two fully initialised INPUT structures.
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: for WH_KEYBOARD_LL with code >= 0, lparam points to a KBDLLHOOKSTRUCT.
    unsafe {
        if code >= 0 {
            let event = &*(lparam as *const KBDLLHOOKSTRUCT);
            if event.dwExtraInfo != OWN_INPUT {
                let (key, down) = (event.vkCode as u16, matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN));
                handle_key(key, down, event.time);
                if has(FEATURE_TAKE_OVER) && catch(key, down) {
                    return 1; // the program that holds the combination never sees it
                }
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }
}

/// The modifiers held right now, as MOD_* flags.
fn modifiers_down() -> u32 {
    let mut modifiers = 0;
    for (keys, flag) in [
        (&[VK_CONTROL][..], MOD_CONTROL),
        (&[VK_MENU][..], MOD_ALT),
        (&[VK_SHIFT][..], MOD_SHIFT),
        (&[VK_LWIN, VK_RWIN][..], MOD_WIN),
    ] {
        if keys.iter().any(|&key| is_down(key)) {
            modifiers |= flag;
        }
    }
    modifiers
}

/// True to swallow the key: it belongs to a combination taken over from another program.
fn catch(key: u16, down: bool) -> bool {
    let caught = CAUGHT.get();
    if caught != 0 && key == caught {
        if !down {
            CAUGHT.set(0);
        }
        return true; // a repeat or the release of the caught key
    }
    if !down {
        return false;
    }
    let modifiers = modifiers_down();
    let Some(id) = taken().iter().find(|&&(m, k, _)| k == key && m == modifiers).map(|&(_, _, id)| id) else {
        return false;
    };
    CAUGHT.set(key);
    post(WM_HOTKEY, id as WPARAM, TAKEN_OVER);
    true
}

/// Keys are watched here; only taken-over combinations are swallowed (see `catch`).
fn handle_key(key: u16, down: bool, time: u32) {
    if has(FEATURE_ALT_DRAG) && matches!(key, VK_MENU | VK_LMENU | VK_RMENU) {
        // A running drag keeps the hook until its button is released.
        ALT_HELD.set(down);
    }
    if has(FEATURE_FIND_MOUSE) {
        let mut tap = TAP.get();
        if down && findmouse::SHOWN.load(Ordering::SeqCst) {
            post(WM_MOUSE_FOUND, 0, 0);
            tap.cancel();
        } else if key != VK_LCONTROL {
            if down {
                tap.cancel();
            }
        } else if down {
            let mut at = POINT { x: 0, y: 0 };
            // SAFETY: a valid out pointer.
            unsafe { GetCursorPos(&mut at) };
            if tap.down(time, Point { x: at.x, y: at.y }, double_click_time()) {
                post(WM_MOUSE_FIND, 0, 0);
            }
        } else {
            tap.up(time, double_click_time());
        }
        TAP.set(tap);
    }
    sync_mouse_hook();
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: for WH_MOUSE_LL with code >= 0, lparam points to a MSLLHOOKSTRUCT.
    unsafe {
        if code >= 0 {
            let event = &*(lparam as *const MSLLHOOKSTRUCT);
            let at = Point { x: event.pt.x, y: event.pt.y };
            let msg = wparam as u32;
            let mut tap = TAP.get();
            if msg == WM_MOUSEMOVE {
                tap.expire(event.time, double_click_time());
            } else {
                tap.cancel(); // a click or the wheel: that Ctrl was meant for something else
            }
            TAP.set(tap);
            let swallow = handle_mouse(msg, at);
            sync_mouse_hook();
            if swallow {
                return 1; // the application under the cursor never sees it
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }
}

/// True to swallow the event.
fn handle_mouse(msg: u32, at: Point) -> bool {
    match msg {
        WM_LBUTTONDOWN | WM_RBUTTONDOWN if has(FEATURE_ALT_DRAG) => {
            let button = if msg == WM_LBUTTONDOWN { Button::Left } else { Button::Right };
            SWALLOWED.set(SWALLOWED.get() & !(button as u8)); // a new press: any earlier one is over
            if DRAGGING.get().is_some_and(|active| active != button) {
                SWALLOWED.set(SWALLOWED.get() | button as u8);
                return true; // the other button during a drag
            }
            // A drag whose button release never arrived (UAC prompt, lock screen) ends here.
            if DRAGGING.replace(None).is_some() {
                post(WM_DRAG_END, 0, LATEST_POINT.load(Ordering::SeqCst));
            }
            // The key-up can be missed (e.g. an administrator window had focus): ask again.
            if !is_down(VK_MENU) {
                ALT_HELD.set(false);
                return false;
            }
            if is_down(VK_CONTROL) {
                return false;
            }
            let resizing = button == Button::Right;
            let Some(target) = target_at(at, resizing) else { return false };
            DRAGGING.set(Some(button));
            SWALLOWED.set(SWALLOWED.get() | button as u8);
            LATEST_POINT.store(pack(at), Ordering::SeqCst);
            let start = if resizing { WM_DRAG_RESIZE_START } else { WM_DRAG_MOVE_START };
            post(start, target as WPARAM, pack(at));
            true
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let button = if msg == WM_LBUTTONUP { Button::Left } else { Button::Right };
            if DRAGGING.get() == Some(button) {
                DRAGGING.set(None);
                post(WM_DRAG_END, 0, pack(at));
                if !is_down(VK_MENU) {
                    ALT_HELD.set(false);
                }
            }
            // A button whose press an application got (held before Alt) must reach it when released.
            let swallowed = SWALLOWED.get() & button as u8 != 0;
            SWALLOWED.set(SWALLOWED.get() & !(button as u8));
            swallowed
        }
        WM_MOUSEMOVE => {
            if DRAGGING.get().is_some() {
                LATEST_POINT.store(pack(at), Ordering::SeqCst);
                if !UPDATE_PENDING.swap(true, Ordering::SeqCst) {
                    post(WM_DRAG_UPDATE, 0, 0);
                }
            } else if ALT_HELD.get() && !is_down(VK_MENU) {
                ALT_HELD.set(false);
            }
            false // never swallow movement, or the cursor would freeze
        }
        _ => false,
    }
}
