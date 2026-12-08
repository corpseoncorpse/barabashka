//! Command line: `barabashka.exe --locksmith <path>`, `--run <profile>`, `--settings`, `--quit`,
//! `--autostart on|off`, `--menu on|off`, `--install`. When Barabashka already runs, the command is
//! handed to it and the new process ends.

use std::cell::RefCell;
use std::collections::VecDeque;

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::win::wide;
use crate::{CLASS_NAME, app, install, locksmith};

const MAGIC: usize = 0x4241_5241;

#[derive(Debug, PartialEq, Clone)]
pub enum Command {
    Locksmith(String),
    Run(String),
    Settings,
    Quit,
    Autostart(bool),
    Menu(bool),
}

impl Command {
    fn encode(&self) -> String {
        match self {
            Command::Locksmith(path) => format!("locksmith\t{path}"),
            Command::Run(name) => format!("run\t{name}"),
            Command::Settings => "settings\t".to_owned(),
            Command::Quit => "quit\t".to_owned(),
            Command::Autostart(on) => format!("autostart\t{}", u8::from(*on)),
            Command::Menu(on) => format!("menu\t{}", u8::from(*on)),
        }
    }

    fn decode(text: &str) -> Option<Command> {
        let (verb, argument) = text.split_once('\t')?;
        Some(match verb {
            "locksmith" => Command::Locksmith(argument.to_owned()),
            "run" => Command::Run(argument.to_owned()),
            "settings" => Command::Settings,
            "quit" => Command::Quit,
            "autostart" => Command::Autostart(argument == "1"),
            "menu" => Command::Menu(argument == "1"),
            _ => return None,
        })
    }
}

/// The commands on the command line (without the program name); unknown words are skipped.
pub fn parse(arguments: impl IntoIterator<Item = String>) -> Vec<Command> {
    let mut arguments = arguments.into_iter();
    let mut commands = Vec::new();
    while let Some(word) = arguments.next() {
        let mut value = || arguments.next();
        let command = match word.as_str() {
            "--locksmith" => value().map(Command::Locksmith),
            "--run" => value().map(Command::Run),
            "--settings" => Some(Command::Settings),
            "--quit" => Some(Command::Quit),
            "--autostart" => value().map(|v| Command::Autostart(v == "on")),
            "--menu" => value().map(|v| Command::Menu(v == "on")),
            _ => None,
        };
        commands.extend(command);
    }
    commands
}

/// Hands the commands to the running instance. Waits a little if it is only just starting.
pub fn send(commands: &[Command]) {
    for attempt in 0..30 {
        // SAFETY: a search by our class and title.
        let window = unsafe { FindWindowW(wide(CLASS_NAME).as_ptr(), wide("Barabashka").as_ptr()) };
        if window.is_null() {
            if attempt == 29 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            continue;
        }
        let mut process = 0;
        // SAFETY: the copied block lives until SendMessageTimeoutW returns.
        unsafe {
            GetWindowThreadProcessId(window, &mut process);
            // We were started by the user, so we may let it come to the front.
            AllowSetForegroundWindow(process);
            for command in commands {
                let text: Vec<u16> = command.encode().encode_utf16().collect();
                let data = COPYDATASTRUCT {
                    dwData: MAGIC,
                    cbData: (text.len() * 2) as u32,
                    lpData: text.as_ptr() as *mut _,
                };
                let mut result = 0;
                SendMessageTimeoutW(window, WM_COPYDATA, 0, &raw const data as LPARAM, SMTO_ABORTIFHUNG, 3000, &mut result);
            }
        }
        return;
    }
}

/// WM_COPYDATA of the main window. Only queues the command: the sender is waiting.
pub fn received(main: HWND, lparam: LPARAM) -> bool {
    // SAFETY: lparam of WM_COPYDATA points to a COPYDATASTRUCT with `cbData` bytes.
    let command = unsafe {
        let data = &*(lparam as *const COPYDATASTRUCT);
        if data.dwData != MAGIC || data.lpData.is_null() || data.cbData > 64 * 1024 {
            return false;
        }
        let units = std::slice::from_raw_parts(data.lpData as *const u16, data.cbData as usize / 2);
        Command::decode(&String::from_utf16_lossy(units))
    };
    if let Some(command) = command {
        post(main, command);
    }
    true
}

const WM_COMMAND_QUEUED: u32 = WM_APP + 30;

thread_local! {
    /// Filled and emptied on the main thread only, so no message carries a pointer.
    static QUEUE: RefCell<VecDeque<Command>> = const { RefCell::new(VecDeque::new()) };
}

pub fn post(main: HWND, command: Command) {
    QUEUE.with_borrow_mut(|queue| queue.push_back(command));
    // SAFETY: posting to our own window.
    unsafe { PostMessageW(main, WM_COMMAND_QUEUED, 0, 0) };
}

pub fn handle_message(main: HWND, msg: u32) -> bool {
    if msg != WM_COMMAND_QUEUED {
        return false;
    }
    let Some(command) = QUEUE.with_borrow_mut(VecDeque::pop_front) else { return true };
    match command {
        Command::Locksmith(path) => locksmith::request(main, path),
        Command::Run(name) => app::run_profile(&name),
        Command::Settings => app::open_settings(),
        // SAFETY: our own window.
        Command::Quit => unsafe {
            DestroyWindow(main);
        },
        Command::Autostart(on) => install::report(install::set_autostart(on)),
        Command::Menu(on) => install::report(install::set_menu(on)),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_command_line_and_passes_it_on_unchanged() {
        let arguments = ["--locksmith", r"C:\a b\файл.txt", "--autostart", "on", "junk", "--menu", "off", "--run"];
        let commands = parse(arguments.map(String::from));
        assert_eq!(
            commands,
            [Command::Locksmith(r"C:\a b\файл.txt".into()), Command::Autostart(true), Command::Menu(false)]
        );
        for command in commands.iter().chain([&Command::Settings, &Command::Quit, &Command::Run("x".into())]) {
            assert_eq!(Command::decode(&command.encode()).as_ref(), Some(command));
        }
    }
}
