//! The settings window: general switches and hotkeys, profiles, zones. Every change is saved and put
//! into effect at once.

mod dialogs;
mod games;
mod general;
mod profiles_tab;

use std::cell::Cell;
use std::sync::mpsc::Receiver;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::hotkey::Hotkey;
use crate::palette::shell;
use crate::profiles::{self, IfRunning, LaunchMode, Profile};
use crate::settings::{self, Glass, Settings};
use crate::ui::input::TextInput;
use crate::ui::panel::{self, Area, Confirm, DIM, FAINT, Panel, Style, Ui, WHITE};
use crate::ui::canvas::{Align, Weight};
use crate::ui::view;
use crate::{app, install, zones};

const WM_DIALOG_DONE: u32 = WM_APP + 1;
const WM_APPS_LOADED: u32 = WM_APP + 2;
const WM_SHOW_PROFILE: u32 = WM_APP + 3;
pub const WIDTH: i32 = 1000;
pub const HEIGHT: i32 = 700;
const SIDEBAR: i32 = 236;
/// Left edge and width of the page beside the sidebar.
const PAGE: i32 = SIDEBAR + 20;
const PAGE_WIDTH: i32 = WIDTH - PAGE - 36;
/// The page's big title, and where its content begins.
const PAGE_TITLE: i32 = 40;
const CONTENT_TOP: i32 = 100;

thread_local! {
    static OPEN: Cell<usize> = const { Cell::new(0) };
    /// The profile `open_profile` asked for, until the window takes it.
    static SHOW_PROFILE: Cell<Option<String>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    General,
    Profiles,
    Zones,
    Games,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Switch {
    AltDrag,
    Zones,
    FindMouse,
    Autostart,
    Menu,
}

/// What a hotkey being recorded is for.
#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Palette,
    Top,
    Profile,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Field {
    Name,
    Url,
    Search,
}

/// The drop-down lists of an item of a profile.
#[derive(Clone, Copy, PartialEq)]
pub enum Menu {
    /// What happens when the program is already open.
    IfRunning,
    /// The Zen container of a link.
    Container,
}

/// Zen's containers, and whether the add-on that opens links in them is there.
pub struct ZenInfo {
    pub containers: Vec<crate::zen::Container>,
    pub addon: bool,
}

fn zen_info() -> Option<ZenInfo> {
    let zen = crate::zen::find()?;
    Some(ZenInfo { containers: zen.containers(), addon: zen.has_addon() })
}

#[derive(Clone, PartialEq)]
pub enum Action {
    Tab(Tab),
    Switch(Switch),
    Glass(Glass),
    Record(Target),
    Focus(Field),
    /// Opens a profile.
    Select(usize),
    /// From a profile back to the list.
    Back,
    NewProfile,
    /// Starts the profile at this place of the list.
    Run(usize),
    DeleteProfile,
    RunProfile,
    Mode(LaunchMode),
    /// Change of the pause in milliseconds; for one item when given.
    Delay(Option<usize>, i32),
    ItemSwitch(usize),
    ItemMove(usize, bool),
    ItemRemove(usize),
    ItemAdmin(usize),
    /// Opens or closes a drop-down list of an item.
    Popup(usize, Menu),
    ClosePopup,
    SetRunning(usize, IfRunning),
    SetContainer(usize, Option<String>),
    /// The page of the Zen add-on that opens links in containers.
    OpenAddon,
    AddFile,
    AddFolder,
    AddUrl,
    AddApp,
    PickApp(usize),
    CancelAdd,
    EditZones(usize),
    /// Shows or hides the programs open now, to add a game from.
    ChooseGame,
    AddGame(String),
    RemoveGame(usize),
}

#[derive(Default)]
pub struct Picker {
    pub apps: Vec<shell::App>,
    pub scroll: usize,
}

pub struct Prefs {
    tab: Tab,
    settings: Settings,
    /// None when the file could not be read: then nothing may be saved over it.
    profiles: Option<Vec<Profile>>,
    selected: usize,
    /// A profile is open (else the list of them shows).
    editing: bool,
    list_scroll: usize,
    item_scroll: usize,
    focus: Option<Field>,
    input: TextInput,
    recording: Option<Target>,
    confirm_delete: Confirm<usize>,
    /// The list of applications to add from.
    picker: Option<Picker>,
    loading: Option<Receiver<Vec<shell::App>>>,
    /// An open file or folder dialog and the profile (its id) it was opened for.
    dialog: Option<(String, Receiver<Option<String>>)>,
    autostart: bool,
    menu: bool,
    monitors: Vec<zones::MonitorInfo>,
    /// An open drop-down list: the item and which list.
    popup: Option<(usize, Menu)>,
    /// Where the button of the open list was drawn, to put the list under it.
    popup_anchor: std::cell::Cell<Option<Area>>,
    zen: Option<ZenInfo>,
    /// Icons of programs, files and folders by key, as they were found (or not).
    icons: std::cell::RefCell<std::collections::HashMap<String, Option<Vec<u32>>>>,
    /// Programs with a window open (file name, path), for the games page.
    running: Vec<(String, String)>,
    choosing_game: bool,
    /// Pages visited (tab, profile, whether it is open) and where we are in them: Mouse4 / Mouse5.
    history: Vec<(Tab, usize, bool)>,
    at: usize,
}

pub fn open() {
    let old = OPEN.get() as HWND;
    // SAFETY: our own window.
    unsafe {
        if !old.is_null() && IsWindow(old) != 0 {
            panel::show(old);
            return;
        }
    }
    let window = panel::open(Prefs::load(), WIDTH, HEIGHT);
    OPEN.set(window as usize);
}

/// Opens the settings on this profile (by id), ready to edit.
pub fn open_profile(id: &str) {
    open();
    SHOW_PROFILE.set(Some(id.to_owned()));
    // SAFETY: posting to our own window; dropped harmlessly if it failed to open.
    unsafe { PostMessageW(OPEN.get() as HWND, WM_SHOW_PROFILE, 0, 0) };
}

impl Prefs {
    fn load() -> Prefs {
        Prefs {
            tab: Tab::General,
            settings: settings::load(),
            profiles: profiles::load().ok(),
            selected: 0,
            editing: false,
            list_scroll: 0,
            item_scroll: 0,
            focus: None,
            input: TextInput::default(),
            recording: None,
            confirm_delete: Confirm::default(),
            picker: None,
            loading: None,
            dialog: None,
            autostart: install::autostart_enabled(),
            menu: install::menu_enabled(),
            monitors: zones::monitor_list(),
            popup: None,
            popup_anchor: Default::default(),
            zen: zen_info(),
            icons: Default::default(),
            running: Vec::new(),
            choosing_game: false,
            history: vec![(Tab::General, 0, false)],
            at: 0,
        }
    }

    fn page(&self) -> (Tab, usize, bool) {
        let open = self.tab == Tab::Profiles && self.editing;
        (self.tab, if open { self.selected } else { 0 }, open)
    }

    /// Remembers the page we are on, dropping what lay "forward" of it, as a browser does.
    fn track(&mut self) {
        let page = self.page();
        if self.history.get(self.at) != Some(&page) {
            self.history.truncate(self.at + 1);
            self.history.push(page);
            self.at = self.history.len() - 1;
        }
    }

    /// Back (Mouse4) or forward (Mouse5) through the pages visited.
    fn go(&mut self, back: bool) {
        let Some(to) = (if back { self.at.checked_sub(1) } else { Some(self.at + 1) }) else { return };
        let Some(&(tab, selected, editing)) = self.history.get(to) else { return };
        if editing && self.profiles.as_ref().is_none_or(|list| selected >= list.len()) {
            return; // the profile is gone
        }
        self.commit();
        self.stop_recording();
        self.at = to;
        self.tab = tab;
        self.selected = selected;
        self.editing = editing;
        self.focus = None;
        self.popup = None;
        self.picker = None;
        self.choosing_game = false;
        self.item_scroll = 0;
        self.confirm_delete.reset();
        self.monitors = zones::monitor_list();
        if tab == Tab::Games {
            self.running = crate::stretch::running_programs();
        }
    }

    /// An icon from the cache, found with `find` the first time.
    fn cached_icon(&self, key: &str, find: impl FnOnce() -> Option<Vec<u32>>) -> Option<Vec<u32>> {
        self.icons.borrow_mut().entry(key.to_owned()).or_insert_with(find).clone()
    }

    /// The icon of what an item starts, `size` pixels square; None for links and commands.
    fn item_icon(&self, item: &profiles::Item, size: i32) -> Option<Vec<u32>> {
        use profiles::Kind;
        let target = crate::launch::expand(&item.target);
        let key = format!("{size}:{:?}:{target}", item.kind);
        match item.kind {
            Kind::StoreApp => self.cached_icon(&key, || shell::icon(&target, size)),
            Kind::Executable | Kind::Shortcut | Kind::File | Kind::Folder => {
                self.cached_icon(&key, || shell::file_icon(&target, size))
            }
            Kind::Url | Kind::Command => None,
        }
    }

    fn container_color(&self, name: &str) -> Option<u32> {
        self.zen.as_ref()?.containers.iter().find(|c| c.name == name).map(|c| c.color)
    }

    fn profile(&self) -> Option<&Profile> {
        self.profiles.as_ref()?.get(self.selected)
    }

    /// Changes the selected profile, saves and applies.
    fn edit(&mut self, change: impl FnOnce(&mut Profile)) {
        if let Some(profile) = self.profiles.as_mut().and_then(|p| p.get_mut(self.selected)) {
            change(profile);
            self.save_profiles();
        }
    }

    fn save_profiles(&mut self) {
        if let Some(list) = &self.profiles {
            match profiles::save(list) {
                Ok(()) => app::apply(),
                Err(error) => crate::tray::notify("Профили не сохранились", &error.to_string()),
            }
        }
    }

    /// Changes one setting. Read anew first: the tray menu may have changed others meanwhile.
    fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        self.settings = settings::load();
        change(&mut self.settings);
        settings::save(&self.settings);
        app::apply();
    }

    fn choose(&mut self, window: HWND, folder: bool) {
        // One at a time: a second one would take the first one's answer.
        if self.dialog.is_none()
            && let Some(id) = self.profile().map(|p| p.id.clone())
        {
            self.dialog = Some((id, dialogs::choose(window, WM_DIALOG_DONE, folder)));
        }
    }

    /// Takes what was typed into the focused field.
    fn commit(&mut self) {
        match self.focus.take() {
            Some(Field::Name) => {
                let name = self.input.text().trim().to_owned();
                if !name.is_empty() && self.profile().is_some_and(|p| p.name != name) {
                    self.edit(|p| p.name = name);
                }
            }
            Some(Field::Url) => profiles_tab::add_url(self),
            // The search stays while the list is open.
            Some(Field::Search) => self.focus = Some(Field::Search),
            None => {}
        }
    }

    fn stop_recording(&mut self) {
        if self.recording.take().is_some() {
            app::apply(); // takes the hotkeys again
        }
    }

    fn record(&mut self, key: u16) {
        let Some(target) = self.recording else { return };
        if matches!(key, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN | VK_LSHIFT..=VK_RMENU) {
            return;
        }
        // SAFETY: no preconditions.
        let down = |k: u16| (unsafe { GetKeyState(i32::from(k)) }) < 0;
        let mut modifiers = 0;
        for (pressed, flag) in [
            (down(VK_CONTROL), MOD_CONTROL),
            (down(VK_MENU), MOD_ALT),
            (down(VK_SHIFT), MOD_SHIFT),
            (down(VK_LWIN) || down(VK_RWIN), MOD_WIN),
        ] {
            if pressed {
                modifiers |= flag;
            }
        }
        let hotkey = Hotkey { modifiers, key };
        let text = if modifiers == 0 && key == VK_ESCAPE {
            self.stop_recording();
            return;
        } else if modifiers == 0 && (key == VK_BACK || key == VK_DELETE) {
            String::new() // no hotkey
        } else if hotkey.is_valid() {
            hotkey.text()
        } else {
            return; // keep waiting for a usable combination
        };
        self.recording = None;
        match target {
            Target::Palette => self.change_settings(|s| s.palette_hotkey = text),
            Target::Top => self.change_settings(|s| s.top_hotkey = text),
            Target::Profile => {
                self.edit(|p| p.hotkey = (!text.is_empty()).then_some(text));
                app::apply();
            }
        }
    }

    /// The description under a hotkey's title: what it does, or what to press while recording.
    pub fn hotkey_hint(&self, target: Target, current: &str, hint: &str) -> (String, u32) {
        if self.recording == Some(target) {
            return ("Нажмите сочетание. Esc — отмена, Backspace — убрать".to_owned(), WHITE);
        }
        if app::taken_over_hotkeys().iter().any(|r| Hotkey::parse(current).is_some_and(|c| &c.text() == r)) {
            return (format!("{hint}. Перехвачено у другой программы"), FAINT);
        }
        (hint.to_owned(), FAINT)
    }

    /// The combination as key caps in a button whose right edge is `right`; a click records anew.
    pub fn hotkey_button(&self, ui: &mut Ui<Action>, right: i32, middle: i32, target: Target, current: &str) {
        let recording = self.recording == Some(target);
        // As wide as what it shows: the caps and a pencil, so it reads as "click to change".
        let width = if recording {
            170
        } else if current.is_empty() {
            120
        } else {
            ui.keycaps_width(current) + 46
        };
        let area = Area(right - width, middle - 18, width, 36);
        let style = if recording { Style::Selected } else { Style::Quiet };
        ui.button(area, "", style, Action::Record(target));
        let Area(x, y, w, h) = area;
        if recording {
            ui.styled(Area(x, y, w, h), "Ждёт сочетание…", 13, Weight::Normal, 0xFF1C_1C1F, Align::Center);
        } else if current.is_empty() {
            ui.glyph(Area(x + 8, y, 18, h), '\u{E710}', 12, FAINT);
            ui.styled(Area(x + 32, y, w - 40, h), "Задать", 13, Weight::Normal, FAINT, Align::Left);
        } else {
            ui.glyph(Area(x + 8, y, 18, h), '\u{E70F}', 12, DIM);
            ui.keycaps(right - 8, middle, current, false);
        }
    }

    /// A text field: a light box with a bright line under it while typing.
    pub fn field(&self, ui: &mut Ui<Action>, area: Area, field: Field, value: &str, hint: &str) {
        let focused = self.focus == Some(field);
        let hovered = ui.hotspot(area, Action::Focus(field));
        let rect = ui.rect(area);
        let radius = ui.canvas.px(6);
        ui.canvas.fill(rect, radius, if focused { 0x26FF_FFFF } else if hovered { 0x1AFF_FFFF } else { 0x12FF_FFFF });
        ui.canvas.stroke(rect, radius, 1, 0x14FF_FFFF);
        let Area(x, y, w, h) = area;
        if focused {
            let line = ui.rect(Area(x + 1, y + h - 2, w - 2, 2));
            ui.canvas.fill(line, 0, WHITE);
        }
        let inside = Area(x + 12, y, w - 24, h);
        let text = if focused { self.input.text() } else { value.to_owned() };
        if focused && let Some((start, end)) = self.input.selection_bounds() {
            let inner = ui.rect(inside);
            let from = (inner.left + ui.canvas.text_width(&start, 14, false)).min(inner.right);
            let to = (inner.left + ui.canvas.text_width(&end, 14, false)).min(inner.right);
            let band = ui.rect(Area(x + 12, y + 6, 1, h - 12));
            let radius = ui.canvas.px(3);
            ui.canvas.fill(crate::geometry::Rect { left: from, right: to, ..band }, radius, crate::palette::SELECTION);
        }
        if text.is_empty() {
            ui.text(inside, hint, 14, DIM);
        } else {
            ui.text(inside, &text, 14, WHITE);
        }
        if focused {
            let caret = ui.canvas.text_width(&self.input.before_caret(), 14, false);
            let rect = ui.rect(Area(x + 12, y + 8, 1, h - 16));
            let left = (rect.left + caret).min(ui.rect(inside).right);
            ui.canvas.fill(crate::geometry::Rect { left, right: left + 1, ..rect }, 0, WHITE);
        }
    }

    fn draw_zones(&self, ui: &mut Ui<Action>) {
        ui.text(
            Area(PAGE + 2, CONTENT_TOP - 8, PAGE_WIDTH, 24),
            "Держите Shift, когда тянете окно, — появятся зоны. С Ctrl окно растягивается на несколько.",
            13,
            FAINT,
        );
        const CARD: i32 = 128;
        for (i, monitor) in self.monitors.iter().enumerate().take(4) {
            let y = CONTENT_TOP + 28 + i as i32 * (CARD + 12);
            ui.card(Area(PAGE, y, PAGE_WIDTH, CARD));
            // The layout in miniature, in the monitor's proportions.
            let (box_w, box_h) = (176, CARD - 32);
            let ratio = monitor.width as f32 / monitor.height.max(1) as f32;
            let (w, h) = if ratio > box_w as f32 / box_h as f32 {
                (box_w, (box_w as f32 / ratio) as i32)
            } else {
                ((box_h as f32 * ratio) as i32, box_h)
            };
            let (left, top) = (PAGE + 16 + (box_w - w) / 2, y + 16 + (box_h - h) / 2);
            let screen = ui.rect(Area(left, top, w, h));
            let radius = ui.canvas.px(4);
            ui.canvas.fill(screen, radius, 0x14FF_FFFF);
            for zone in &monitor.rects {
                let scale = |v: i32, length: i32, size: i32| v * size / length.max(1);
                let r = crate::geometry::Rect {
                    left: screen.left + scale(zone.left, monitor.width, screen.width()) + 2,
                    top: screen.top + scale(zone.top, monitor.height, screen.height()) + 2,
                    right: screen.left + scale(zone.right, monitor.width, screen.width()) - 2,
                    bottom: screen.top + scale(zone.bottom, monitor.height, screen.height()) - 2,
                };
                ui.canvas.fill(r, ui.canvas.px(2), 0x33FF_FFFF);
            }
            let text_left = PAGE + 16 + box_w + 24;
            let text_width = PAGE_WIDTH - (text_left - PAGE) - 180;
            ui.styled(Area(text_left, y + 30, text_width, 24), &monitor.name, 16, Weight::Semibold, WHITE, Align::Left);
            ui.text(Area(text_left, y + 56, text_width, 20), &format!("{} × {}", monitor.width, monitor.height), 13, FAINT);
            let zones = match monitor.zones {
                1 => "1 зона".to_owned(),
                n @ 2..=4 => format!("{n} зоны"),
                n => format!("{n} зон"),
            };
            ui.text(Area(text_left, y + 78, text_width, 20), &format!("Раскладка «{}» · {zones}", monitor.layout), 13, FAINT);
            ui.icon_button(Area(PAGE + PAGE_WIDTH - 164, y + CARD / 2 - 18, 148, 36), '\u{E70F}', "Изменить", Style::Normal, Action::EditZones(i));
        }
    }
}

impl Panel for Prefs {
    type Action = Action;

    fn title(&self) -> String {
        "Настройки Barabashka".to_owned()
    }

    fn caption(&self) -> bool {
        false // the side bar shows the name
    }

    fn draw(&mut self, ui: &mut Ui<Action>, _width: i32, _height: i32) {
        // Who we are, then the pages.
        let mark = ui.rect(Area(20, 44, 28, 28));
        ui.canvas.image(mark.left, mark.top, mark.width(), &crate::ui::ghost::pixels(mark.width(), true));
        ui.styled(Area(58, 44, SIDEBAR - 62, 28), "Barabashka", 20, Weight::Semibold, WHITE, Align::Left);
        let tabs = [
            (Tab::General, '\u{E713}', "Общие"),
            (Tab::Profiles, '\u{E945}', "Профили"),
            (Tab::Zones, '\u{F0E2}', "Зоны"),
            (Tab::Games, '\u{E7FC}', "Игры"),
        ];
        for (i, (tab, glyph, label)) in tabs.into_iter().enumerate() {
            ui.nav(Area(8, 92 + i as i32 * 44, SIDEBAR - 16, 40), glyph, label, self.tab == tab, Action::Tab(tab));
        }
        let title = match self.tab {
            Tab::General => "Общие",
            Tab::Profiles => "Профили",
            Tab::Zones => "Зоны",
            Tab::Games => "Игры",
        };
        if !(self.tab == Tab::Profiles && self.editing) {
            ui.title(Area(PAGE, PAGE_TITLE, PAGE_WIDTH - 200, 44), title);
        }
        match self.tab {
            Tab::General => general::draw(self, ui),
            Tab::Profiles => profiles_tab::draw(self, ui),
            Tab::Zones => self.draw_zones(ui),
            Tab::Games => games::draw(self, ui),
        }
        // Over everything else.
        if self.tab == Tab::Profiles && self.editing {
            profiles_tab::draw_popup(self, ui);
        }
    }

    fn act(&mut self, window: HWND, action: Action) {
        // Anything but opening one closes a drop-down list.
        if !matches!(action, Action::Popup(..)) {
            self.popup = None;
        }
        if !matches!(action, Action::Record(_)) {
            self.stop_recording();
        }
        if action != Action::DeleteProfile {
            self.confirm_delete.reset();
        }
        if action == Action::CancelAdd {
            self.focus = None; // what was typed is thrown away, not taken
        }
        if !matches!(action, Action::Focus(field) if self.focus == Some(field)) {
            self.commit();
            if !matches!(action, Action::PickApp(_)) {
                self.focus = None;
            }
        }
        match action {
            Action::Tab(tab) => {
                self.tab = tab;
                self.editing = false;
                self.picker = None;
                self.monitors = zones::monitor_list();
                self.choosing_game = false;
                if tab == Tab::Games {
                    self.running = crate::stretch::running_programs(); // for the games' icons
                }
            }
            Action::Switch(switch) => match switch {
                // To the opposite of what the switch showed.
                Switch::AltDrag => {
                    let on = !self.settings.alt_drag;
                    self.change_settings(|s| s.alt_drag = on);
                }
                Switch::Zones => {
                    let on = !self.settings.zones;
                    self.change_settings(|s| s.zones = on);
                }
                Switch::FindMouse => {
                    let on = !self.settings.find_mouse;
                    self.change_settings(|s| s.find_mouse = on);
                }
                Switch::Autostart => {
                    install::report(install::set_autostart(!self.autostart));
                    self.autostart = install::autostart_enabled();
                }
                Switch::Menu => {
                    install::report(install::set_menu(!self.menu));
                    self.menu = install::menu_enabled();
                }
            },
            Action::Glass(glass) => {
                self.change_settings(|s| s.glass = glass);
                // At once, on this window too: the others take it when they open.
                crate::ui::glass::apply(window, crate::ui::glass::tint(glass), crate::ui::glass::BORDER_NONE);
            }
            Action::Record(target) => {
                if self.recording == Some(target) {
                    self.stop_recording();
                } else {
                    self.recording = Some(target);
                    app::release_hotkeys(); // so that taken combinations reach this window
                }
            }
            Action::Focus(field) => {
                if self.focus != Some(field) {
                    let current = match field {
                        Field::Name => self.profile().map_or(String::new(), |p| p.name.clone()),
                        Field::Url => "https://".to_owned(),
                        Field::Search => String::new(),
                    };
                    self.input = TextInput::new(&current);
                    self.focus = Some(field);
                }
            }
            Action::Select(index) => {
                self.selected = index;
                self.editing = true;
                self.item_scroll = 0;
                self.picker = None;
            }
            Action::AddFile => self.choose(window, false),
            Action::AddFolder => self.choose(window, true),
            Action::AddApp => profiles_tab::open_picker(self, window),
            Action::Popup(item, menu) => {
                self.popup = if self.popup == Some((item, menu)) { None } else { Some((item, menu)) };
            }
            Action::ClosePopup => {}
            Action::OpenAddon => {
                crate::launch::single(crate::profiles::Item {
                    kind: crate::profiles::Kind::Url,
                    target: crate::zen::ADDON_PAGE.to_owned(),
                    if_running: IfRunning::StartNew,
                    ..Default::default()
                });
            }
            Action::EditZones(index) => {
                if let Some(monitor) = self.monitors.get(index) {
                    zones::open_editor(&monitor.name, &monitor.instance);
                }
            }
            Action::ChooseGame | Action::AddGame(_) | Action::RemoveGame(_) => games::act(self, action),
            other => profiles_tab::act(self, other),
        }
        self.track();
    }

    fn message(&mut self, window: HWND, msg: u32, wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_KEYDOWN | WM_SYSKEYDOWN if self.recording.is_some() => self.record(wparam as u16),
            // Mouse4 goes back, Mouse5 forward, as in a browser.
            WM_XBUTTONDOWN => self.go((wparam >> 16) as u16 == XBUTTON1 as u16),
            WM_XBUTTONUP => return Some(1),
            WM_KEYDOWN if self.popup.is_some() && wparam as u16 == VK_ESCAPE => self.popup = None,
            // Releasing Alt must not put the window into menu mode.
            WM_SYSCOMMAND if wparam & 0xFFF0 == SC_KEYMENU as usize => return Some(0),
            WM_SYSCHAR if self.recording.is_some() => {}
            WM_CHAR if self.focus.is_some() => {
                let code = wparam as u32;
                if !matches!(code, 0x0D | 0x0A | 0x1B | 0x09) && self.input.character(code)
                    && let Some(picker) = &mut self.picker {
                        picker.scroll = 0;
                    }
            }
            WM_KEYDOWN if self.focus.is_some() => match wparam as u16 {
                VK_RETURN => {
                    if self.focus == Some(Field::Search) {
                        profiles_tab::pick_first(self);
                    } else {
                        self.commit();
                    }
                }
                VK_ESCAPE => {
                    self.focus = None;
                    self.picker = None;
                }
                key => {
                    self.input.key(key);
                }
            },
            WM_MOUSEWHEEL => {
                let step = if (wparam >> 16) as u16 as i16 > 0 { -1 } else { 1 };
                profiles_tab::wheel(self, window, step);
            }
            WM_DIALOG_DONE => {
                if let Some((id, answer)) = self.dialog.take()
                    && let Ok(Some(path)) = answer.try_recv()
                    && let Some(index) = self.profiles.iter().flatten().position(|p| p.id == id)
                {
                    self.selected = index;
                    profiles_tab::add_path(self, &path);
                }
            }
            WM_SHOW_PROFILE => {
                if let Some(id) = SHOW_PROFILE.take()
                    && let Some(index) = self.profiles.iter().flatten().position(|p| p.id == id)
                {
                    self.commit();
                    self.stop_recording();
                    self.tab = Tab::Profiles;
                    self.selected = index;
                    self.editing = true;
                    self.item_scroll = 0;
                    self.picker = None;
                    self.popup = None;
                    self.track();
                }
            }
            WM_APPS_LOADED => {
                if let Some(apps) = self.loading.as_ref().and_then(|l| l.try_recv().ok())
                    && let Some(picker) = &mut self.picker
                {
                    picker.apps = apps;
                }
                self.loading = None;
            }
            WM_ACTIVATE => {
                if (wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.stop_recording();
                } else {
                    // The tray menu, the zone editor or Explorer may have changed things meanwhile.
                    self.settings = settings::load();
                    self.monitors = zones::monitor_list();
                    // The Zen add-on may just have been installed.
                    self.zen = zen_info();
                }
            }
            WM_DESTROY => {
                self.commit();
                self.stop_recording();
                OPEN.set(0);
            }
            _ => return None,
        }
        view::repaint(window);
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::{Item, Kind};

    fn sample() -> Prefs {
        let item = |name: &str, target: &str, kind| Item {
            name: name.into(),
            target: target.into(),
            kind,
            ..Item::default()
        };
        Prefs {
            tab: Tab::General,
            settings: Settings::default(),
            profiles: Some(vec![
                Profile {
                    name: "work Работа".into(),
                    hotkey: Some("Ctrl+Alt+1".into()),
                    launch_mode: LaunchMode::Custom,
                    items: vec![
                        item("Octo Browser", r"E:\Programs\Octo Browser\Octo Browser.exe", Kind::Executable),
                        item("YouTube", "https://www.youtube.com/", Kind::Url),
                        item("Claude", "Claude_pzs8sxrjxfjjc!Claude", Kind::StoreApp),
                    ],
                    ..Profile::default()
                },
                Profile { name: "gaming Играть".into(), ..Profile::default() },
            ]),
            selected: 0,
            editing: false,
            list_scroll: 0,
            item_scroll: 0,
            focus: None,
            input: TextInput::default(),
            recording: None,
            confirm_delete: Confirm::default(),
            picker: None,
            loading: None,
            dialog: None,
            autostart: true,
            menu: false,
            monitors: vec![zones::MonitorInfo {
                name: "IPS0001".into(),
                instance: String::new(),
                width: 2560,
                height: 1440,
                layout: "Google".into(),
                zones: 6,
                rects: crate::zones::preview_rects(),
            }],
            popup: None,
            popup_anchor: Default::default(),
            zen: Some(ZenInfo {
                containers: vec![
                    crate::zen::Container { name: "Work".into(), color: 0xFF9F00 },
                    crate::zen::Container { name: "steam1".into(), color: 0x37ADFF },
                ],
                addon: false,
            }),
            icons: Default::default(),
            running: Vec::new(),
            choosing_game: false,
            history: vec![(Tab::General, 0, false)],
            at: 0,
        }
    }

    #[test]
    #[ignore = "writes pictures"]
    fn preview_prefs() {
        let mut prefs = sample();
        panel::preview(&mut prefs, WIDTH, HEIGHT, "target/preview-prefs-general.raw");
        prefs.tab = Tab::Profiles;
        panel::preview(&mut prefs, WIDTH, HEIGHT, "target/preview-prefs-profiles.raw");
        prefs.editing = true;
        prefs.profiles.as_mut().unwrap()[0].launch_mode = LaunchMode::Sequential;
        panel::preview(&mut prefs, WIDTH, HEIGHT, "target/preview-prefs-profile.raw");
        prefs.popup = Some((0, Menu::IfRunning));
        panel::preview(&mut prefs, WIDTH, HEIGHT, "target/preview-prefs-running.raw");
        prefs.popup = Some((1, Menu::Container));
        panel::preview(&mut prefs, WIDTH, HEIGHT, "target/preview-prefs-container.raw");
        prefs.popup = None;
        prefs.tab = Tab::Zones;
        panel::preview(&mut prefs, WIDTH, HEIGHT, "target/preview-prefs-zones.raw");
        prefs.tab = Tab::Games;
        // SAFETY: icons come from the shell, which needs COM on this thread, as on the main one.
        unsafe { windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 2) };
        prefs.choosing_game = true;
        prefs.running = crate::stretch::running_programs();
        panel::preview(&mut prefs, WIDTH, HEIGHT, "target/preview-prefs-games.raw");
    }
}
