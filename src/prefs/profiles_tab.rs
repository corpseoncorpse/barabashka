//! The "Профили" page: the profiles as a list; one opens into its own page, as in Windows 11's
//! settings.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::{Action, CONTENT_TOP, Field, HEIGHT, Menu, PAGE, PAGE_TITLE, PAGE_WIDTH, Picker, Prefs, Target, WM_APPS_LOADED};
use crate::app;
use crate::palette::{color_of, search, shell};
use crate::profiles::{IfRunning, Item, Kind, LaunchMode, Profile};
use crate::ui::canvas::{Align, Weight};
use crate::ui::panel::{Area, DIM, FAINT, Style, Ui, WHITE};

const LIST_ROW: i32 = 64;
const LIST_ROWS: usize = ((HEIGHT - CONTENT_TOP - 24) / LIST_ROW) as usize;
const ROW: i32 = 56;
const ITEM_ROW: i32 = 56;
const PICK_ROW: i32 = 40;
const BOTTOM: i32 = HEIGHT - 24;

fn plural(n: usize, one: &str, few: &str, many: &str) -> String {
    let word = match (n % 10, n % 100) {
        (1, r) if r != 11 => one,
        (2..=4, r) if !(12..=14).contains(&r) => few,
        _ => many,
    };
    format!("{n} {word}")
}

/// A coloured tile with the first letter, as in the palette.
fn tile(ui: &mut Ui<Action>, x: i32, y: i32, size: i32, profile: &Profile) {
    let rect = ui.rect(Area(x, y, size, size));
    let radius = ui.canvas.px(7);
    ui.canvas.fill(rect, radius, 0xFF00_0000 | color_of(&profile.color));
    let letter: String = profile.name.chars().next().into_iter().flat_map(char::to_uppercase).collect();
    ui.canvas.styled(rect, &letter, crate::ui::canvas::Family::Ui, 15, Weight::Semibold, WHITE, Align::Center);
}

pub fn draw(prefs: &mut Prefs, ui: &mut Ui<Action>) {
    let Some(list) = &prefs.profiles else {
        ui.text(Area(PAGE, CONTENT_TOP, PAGE_WIDTH, 28), "Файл профилей не читается; он не будет изменён.", 14, WHITE);
        return;
    };
    if prefs.editing && prefs.selected < list.len() {
        draw_profile(prefs, ui);
    } else {
        draw_list(prefs, ui);
    }
}

fn draw_list(prefs: &Prefs, ui: &mut Ui<Action>) {
    let list = prefs.profiles.as_deref().unwrap_or_default();
    ui.icon_button(Area(PAGE + PAGE_WIDTH - 184, PAGE_TITLE + 4, 184, 36), '\u{E710}', "Новый профиль", Style::Selected, Action::NewProfile);
    if list.is_empty() {
        ui.text(Area(PAGE + 2, CONTENT_TOP, PAGE_WIDTH, 28), "Профилей пока нет. Профиль запускает сразу несколько программ.", 14, FAINT);
        return;
    }
    let shown = list.len().saturating_sub(prefs.list_scroll).min(LIST_ROWS) as i32;
    ui.card(Area(PAGE, CONTENT_TOP, PAGE_WIDTH, shown * LIST_ROW));
    for (row, (index, profile)) in list.iter().enumerate().skip(prefs.list_scroll).take(LIST_ROWS).enumerate() {
        let y = CONTENT_TOP + row as i32 * LIST_ROW;
        if row > 0 {
            ui.rule(PAGE + 1, y, PAGE_WIDTH - 2);
        }
        let area = Area(PAGE + 4, y + 4, PAGE_WIDTH - 8, LIST_ROW - 8);
        if ui.hotspot(area, Action::Select(index)) {
            ui.panel(area, 0x0DFF_FFFF);
        }
        tile(ui, PAGE + 16, y + 16, 32, profile);
        let text_width = PAGE_WIDTH - 64 - 120;
        ui.text(Area(PAGE + 64, y + 10, text_width, 22), &profile.name, 15, WHITE);
        let mode = match profile.launch_mode {
            LaunchMode::Parallel => "всё сразу",
            LaunchMode::Sequential => "по очереди",
            LaunchMode::Custom => "свои паузы",
        };
        let hotkey = profile.hotkey.as_deref().unwrap_or("без сочетания");
        let detail = format!("{} · {mode} · {hotkey}", plural(profile.items.len(), "программа", "программы", "программ"));
        ui.text(Area(PAGE + 64, y + 32, text_width, 20), &detail, 12, FAINT);
        ui.icon_button(Area(PAGE + PAGE_WIDTH - 96, y + 14, 36, 36), '\u{E768}', "", Style::Quiet, Action::Run(index));
        ui.glyph(Area(PAGE + PAGE_WIDTH - 52, y, 36, LIST_ROW), '\u{E76C}', 12, FAINT);
    }
}

/// How many items fit under the profile's settings.
fn item_rows(profile: &Profile) -> usize {
    ((BOTTOM - items_top(profile)) / ITEM_ROW).max(1) as usize
}

fn settings_rows(profile: &Profile) -> i32 {
    if profile.launch_mode == LaunchMode::Sequential { 4 } else { 3 }
}

/// Where the card of items begins.
fn items_top(profile: &Profile) -> i32 {
    CONTENT_TOP + settings_rows(profile) * ROW + 16 + 44
}

fn draw_profile(prefs: &Prefs, ui: &mut Ui<Action>) {
    let Some(profile) = prefs.profile() else { return };

    // "Профили › name", the way back being the first part.
    let back = (ui.canvas.styled_width("Профили", 28, Weight::Semibold) as f32 / ui.canvas.scale).ceil() as i32;
    let hovered = ui.hotspot(Area(PAGE, PAGE_TITLE, back, 44), Action::Back);
    ui.styled(Area(PAGE, PAGE_TITLE, back + 4, 44), "Профили", 28, Weight::Semibold, if hovered { WHITE } else { FAINT }, Align::Left);
    ui.glyph(Area(PAGE + back + 6, PAGE_TITLE + 2, 28, 44), '\u{E76C}', 14, FAINT);
    let buttons = 132 + 8 + 124;
    ui.styled(Area(PAGE + back + 40, PAGE_TITLE, PAGE_WIDTH - back - 40 - buttons - 16, 44), &profile.name, 28, Weight::Semibold, WHITE, Align::Left);
    ui.icon_button(Area(PAGE + PAGE_WIDTH - buttons, PAGE_TITLE + 4, 132, 36), '\u{E768}', "Запустить", Style::Selected, Action::RunProfile);
    let (label, style) =
        if prefs.confirm_delete.is_armed(&prefs.selected) { ("Точно?", Style::Danger) } else { ("Удалить", Style::Normal) };
    ui.icon_button(Area(PAGE + PAGE_WIDTH - 124, PAGE_TITLE + 4, 124, 36), '\u{E74D}', label, style, Action::DeleteProfile);

    // Its settings.
    let rows = settings_rows(profile);
    ui.card(Area(PAGE, CONTENT_TOP, PAGE_WIDTH, rows * ROW));
    for i in 1..rows {
        ui.rule(PAGE + 1, CONTENT_TOP + i * ROW, PAGE_WIDTH - 2);
    }
    let right = PAGE + PAGE_WIDTH - 16;
    let mut y = CONTENT_TOP;
    let middle = ui.row(Area(PAGE, y, PAGE_WIDTH, ROW), Some('\u{E8AC}'), "Название", "", FAINT);
    prefs.field(ui, Area(right - 320, middle - 18, 320, 36), Field::Name, &profile.name, "Название профиля");
    y += ROW;
    let current = profile.hotkey.clone().unwrap_or_default();
    let (hint, color) = prefs.hotkey_hint(Target::Profile, &current, "Запускает профиль откуда угодно");
    let middle = ui.row(Area(PAGE, y, PAGE_WIDTH, ROW), Some('\u{E765}'), "Сочетание клавиш", &hint, color);
    prefs.hotkey_button(ui, right, middle, Target::Profile, &current);
    y += ROW;
    let middle = ui.row(Area(PAGE, y, PAGE_WIDTH, ROW), Some('\u{E8CB}'), "Порядок запуска", "", FAINT);
    let mode = profile.launch_mode;
    ui.segmented(
        Area(right - 360, middle - 16, 360, 32),
        &[
            ("Всё сразу", mode == LaunchMode::Parallel, Action::Mode(LaunchMode::Parallel)),
            ("По очереди", mode == LaunchMode::Sequential, Action::Mode(LaunchMode::Sequential)),
            ("Свои паузы", mode == LaunchMode::Custom, Action::Mode(LaunchMode::Custom)),
        ],
    );
    if mode == LaunchMode::Sequential {
        y += ROW;
        let middle = ui.row(Area(PAGE, y, PAGE_WIDTH, ROW), Some('\u{E916}'), "Пауза между программами", "", FAINT);
        stepper(ui, right - 120, middle, profile.step_delay_ms, None);
    }

    // What it starts.
    let top = items_top(profile);
    if prefs.picker.is_some() {
        draw_picker(prefs, ui, top - 44);
        return;
    }
    let header = top - 44;
    if prefs.focus == Some(Field::Url) {
        prefs.field(ui, Area(PAGE, header, PAGE_WIDTH - 232, 36), Field::Url, "", "https://…");
        ui.button(Area(PAGE + PAGE_WIDTH - 224, header, 112, 36), "Добавить", Style::Selected, Action::AddUrl);
        ui.button(Area(PAGE + PAGE_WIDTH - 104, header, 104, 36), "Отмена", Style::Normal, Action::CancelAdd);
    } else {
        ui.heading(Area(PAGE + 2, header, 200, 36), "Что запускать");
        let adds = [
            ('\u{ECAA}', "Приложение", Action::AddApp, 140),
            ('\u{E8A5}', "Файл", Action::AddFile, 96),
            ('\u{E8B7}', "Папка", Action::AddFolder, 104),
            ('\u{E71B}', "Ссылка", Action::Focus(Field::Url), 108),
        ];
        let mut x = PAGE + PAGE_WIDTH;
        for (glyph, label, action, width) in adds.into_iter().rev() {
            x -= width;
            ui.icon_button(Area(x, header + 2, width, 32), glyph, label, Style::Normal, action);
            x -= 8;
        }
    }

    let rows = item_rows(profile);
    if profile.items.is_empty() {
        ui.card(Area(PAGE, top, PAGE_WIDTH, ITEM_ROW));
        ui.text(Area(PAGE + 20, top, PAGE_WIDTH - 40, ITEM_ROW), "Пока пусто: добавьте приложение, файл, папку или ссылку.", 13, FAINT);
        return;
    }
    let shown = profile.items.len().saturating_sub(prefs.item_scroll).min(rows) as i32;
    ui.card(Area(PAGE, top, PAGE_WIDTH, shown * ITEM_ROW));
    let custom = profile.launch_mode == LaunchMode::Custom;
    for (row, (i, item)) in profile.items.iter().enumerate().skip(prefs.item_scroll).take(rows).enumerate() {
        let y = top + row as i32 * ITEM_ROW;
        if row > 0 {
            ui.rule(PAGE + 1, y, PAGE_WIDTH - 2);
        }
        let middle = y + ITEM_ROW / 2;
        ui.switch(PAGE + 16, middle - 10, item.enabled, Action::ItemSwitch(i));
        let glyph = match item.kind {
            Kind::StoreApp => '\u{ECAA}',
            Kind::Executable | Kind::Shortcut => '\u{E8E5}',
            Kind::Url => '\u{E71B}',
            Kind::Folder => '\u{E8B7}',
            Kind::File => '\u{E8A5}',
            Kind::Command => '\u{E756}',
        };
        let color = if item.enabled { WHITE } else { DIM };
        // The program's own icon when there is one; a sign of the kind otherwise.
        if let Some(pixels) = prefs.item_icon(item, ui.canvas.px(24)) {
            let rect = ui.rect(Area(PAGE + 68, middle - 12, 24, 24));
            ui.canvas.image(rect.left, rect.top, rect.width(), &pixels);
        } else {
            ui.glyph(Area(PAGE + 70, y, 20, ITEM_ROW), glyph, 16, color);
        }

        // From the right: remove, down, up, then what happens when it is open (for a link: the
        // container), administrator, pause.
        let mut x = PAGE + PAGE_WIDTH - 12;
        for (glyph, action) in [('\u{E711}', Action::ItemRemove(i)), ('\u{E74B}', Action::ItemMove(i, false)), ('\u{E74A}', Action::ItemMove(i, true))] {
            x -= 32;
            ui.icon_button(Area(x, middle - 16, 32, 32), glyph, "", Style::Quiet, action);
        }
        x -= 172;
        let choice = Area(x, middle - 15, 166, 30);
        if item.kind == Kind::Url {
            if prefs.zen.is_some() {
                let container = item.container.as_deref();
                let color = container.and_then(|name| prefs.container_color(name));
                dropdown(ui, choice, color, container.unwrap_or("Без контейнера"), Action::Popup(i, Menu::Container));
                if prefs.popup == Some((i, Menu::Container)) {
                    prefs.popup_anchor.set(Some(choice));
                }
            }
        } else {
            dropdown(ui, choice, None, running_label(item.if_running).0, Action::Popup(i, Menu::IfRunning));
            if prefs.popup == Some((i, Menu::IfRunning)) {
                prefs.popup_anchor.set(Some(choice));
            }
            x -= 98;
            let admin = if item.run_as_admin { Style::Selected } else { Style::Normal };
            ui.icon_button(Area(x, middle - 15, 92, 30), '\u{EA18}', "Админ", admin, Action::ItemAdmin(i));
        }
        if custom {
            x -= 128;
            stepper(ui, x, middle, item.delay_ms, Some(i));
        }
        let text_width = x - (PAGE + 100) - 12;
        ui.text(Area(PAGE + 100, y + 8, text_width, 22), &item.name, 14, color);
        ui.text(Area(PAGE + 100, y + 29, text_width, 18), &item.target, 12, if item.enabled { FAINT } else { DIM });
    }
}

/// What "if it is already open" says: on the button, and as the choice's explanation.
fn running_label(choice: IfRunning) -> (&'static str, &'static str) {
    match choice {
        IfRunning::Activate => ("Показать окно", "Вывести её окно вперёд"),
        IfRunning::Skip => ("Не трогать", "Ничего не делать"),
        IfRunning::StartNew => ("Открыть ещё раз", "Запустить ещё одну копию"),
    }
}

/// A button that opens a list: an optional colour dot, the current choice and a chevron.
fn dropdown(ui: &mut Ui<Action>, area: Area, dot: Option<u32>, label: &str, action: Action) {
    ui.button(area, "", Style::Normal, action);
    let Area(x, y, w, h) = area;
    let mut left = x + 12;
    if let Some(color) = dot {
        let rect = ui.rect(Area(left, y + h / 2 - 5, 10, 10));
        let radius = ui.canvas.px(5);
        ui.canvas.fill(rect, radius, 0xFF00_0000 | color);
        left += 18;
    }
    ui.text(Area(left, y, x + w - 30 - left, h), label, 13, WHITE);
    ui.glyph(Area(x + w - 28, y, 20, h), '\u{E70D}', 10, FAINT);
}

/// The open drop-down list, over everything: what to do when the program is open, or the container.
pub fn draw_popup(prefs: &Prefs, ui: &mut Ui<Action>) {
    let (Some((index, menu)), Some(Area(x, y, w, h))) = (prefs.popup, prefs.popup_anchor.get()) else { return };
    let Some(item) = prefs.profile().and_then(|p| p.items.get(index)) else { return };
    // A click anywhere else closes it.
    ui.hotspot(Area(0, 0, super::WIDTH, HEIGHT), Action::ClosePopup);

    // (title, explanation, colour dot, chosen, action)
    type Choice = (String, Option<&'static str>, Option<u32>, bool, Action);
    let (heading, choices): (&str, Vec<Choice>) = match menu {
        Menu::IfRunning => (
            "Если программа уже открыта",
            [IfRunning::Activate, IfRunning::Skip, IfRunning::StartNew]
                .into_iter()
                .map(|c| {
                    let (title, hint) = running_label(c);
                    (title.to_owned(), Some(hint), None, item.if_running == c, Action::SetRunning(index, c))
                })
                .collect(),
        ),
        Menu::Container => {
            let mut list: Vec<Choice> =
                vec![("Без контейнера".to_owned(), None, None, item.container.is_none(), Action::SetContainer(index, None))];
            for container in prefs.zen.iter().flat_map(|z| &z.containers) {
                let chosen = item.container.as_deref() == Some(container.name.as_str());
                let action = Action::SetContainer(index, Some(container.name.clone()));
                list.push((container.name.clone(), None, Some(container.color), chosen, action));
            }
            ("Открыть в контейнере Zen", list)
        }
    };
    let row = if menu == Menu::IfRunning { 52 } else { 36 };
    let missing_addon = menu == Menu::Container && prefs.zen.as_ref().is_some_and(|z| !z.addon);
    let footer = if missing_addon { 60 } else { 0 };
    let width = w.max(260);
    let height = 36 + choices.len() as i32 * row + footer + 6;
    // Under the button, or over it when there is no room below.
    let top = if y + h + 4 + height <= HEIGHT - 8 { y + h + 4 } else { (y - 4 - height).max(8) };
    let left = (x + w - width).max(8);
    let rect = ui.rect(Area(left, top, width, height));
    let radius = ui.canvas.px(8);
    ui.canvas.fill(rect, radius, 0xFF28_282C);
    ui.canvas.stroke(rect, radius, 1, 0x26FF_FFFF);
    ui.styled(Area(left + 14, top + 4, width - 28, 32), heading, 12, Weight::Semibold, FAINT, Align::Left);

    let mut y = top + 36;
    for (title, hint, dot, chosen, action) in choices {
        let area = Area(left + 4, y, width - 8, row);
        if ui.hotspot(area, action) || chosen {
            ui.panel(area, if chosen { 0x1AFF_FFFF } else { 0x12FF_FFFF });
        }
        let mut text_left = left + 16;
        if let Some(color) = dot {
            let dot = ui.rect(Area(text_left, y + row / 2 - 5, 10, 10));
            let r = ui.canvas.px(5);
            ui.canvas.fill(dot, r, 0xFF00_0000 | color);
            text_left += 20;
        }
        let text_width = width - (text_left - left) - 44;
        match hint {
            Some(hint) => {
                ui.text(Area(text_left, y + 7, text_width, 20), &title, 14, WHITE);
                ui.text(Area(text_left, y + 27, text_width, 18), hint, 12, FAINT);
            }
            None => ui.text(Area(text_left, y, text_width, row), &title, 14, WHITE),
        }
        if chosen {
            ui.glyph(Area(left + width - 36, y, 20, row), '\u{E73E}', 12, WHITE);
        }
        y += row;
    }
    if missing_addon {
        let area = Area(left + 4, y + 4, width - 8, footer - 4);
        if ui.hotspot(area, Action::OpenAddon) {
            ui.panel(area, 0x12FF_FFFF);
        }
        ui.rule(left + 12, y + 1, width - 24);
        ui.text(Area(left + 16, y + 10, width - 32, 20), "Нужно дополнение для Zen:", 12, FAINT);
        ui.text(Area(left + 16, y + 30, width - 32, 20), "Open external links in a container ›", 13, WHITE);
    }
}

/// "− 2,0 с +", 120 wide, centred on `middle`.
fn stepper(ui: &mut Ui<Action>, x: i32, middle: i32, value: u32, item: Option<usize>) {
    ui.icon_button(Area(x, middle - 15, 30, 30), '\u{E738}', "", Style::Normal, Action::Delay(item, -500));
    let seconds = format!("{:.1} с", f64::from(value) / 1000.0).replace('.', ",");
    ui.styled(Area(x + 30, middle - 15, 60, 30), &seconds, 13, Weight::Normal, WHITE, Align::Center);
    ui.icon_button(Area(x + 90, middle - 15, 30, 30), '\u{E710}', "", Style::Normal, Action::Delay(item, 500));
}

fn matching<'a>(prefs: &Prefs, picker: &'a Picker) -> Vec<(usize, &'a shell::App)> {
    let query = if prefs.focus == Some(Field::Search) { prefs.input.text() } else { String::new() };
    let mut found: Vec<(i32, usize, &shell::App)> = picker
        .apps
        .iter()
        .enumerate()
        .filter_map(|(i, app)| Some((search::score(&app.name, &query)?, i, app)))
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.name.to_lowercase().cmp(&b.2.name.to_lowercase())));
    found.into_iter().map(|(_, i, app)| (i, app)).collect()
}

fn pick_rows(top: i32) -> usize {
    ((BOTTOM - top - 44) / PICK_ROW).max(1) as usize
}

fn draw_picker(prefs: &Prefs, ui: &mut Ui<Action>, top: i32) {
    let Some(picker) = &prefs.picker else { return };
    prefs.field(ui, Area(PAGE, top, PAGE_WIDTH - 112, 36), Field::Search, "", "Найти приложение…");
    ui.button(Area(PAGE + PAGE_WIDTH - 104, top, 104, 36), "Отмена", Style::Normal, Action::CancelAdd);
    let list_top = top + 44;
    if picker.apps.is_empty() {
        ui.text(Area(PAGE + 2, list_top, PAGE_WIDTH, 28), "Собираю список…", 13, FAINT);
        return;
    }
    let found = matching(prefs, picker);
    let rows = pick_rows(top);
    let shown = found.len().saturating_sub(picker.scroll).min(rows) as i32;
    if shown > 0 {
        ui.card(Area(PAGE, list_top, PAGE_WIDTH, shown * PICK_ROW + 8));
    }
    for (row, (index, app)) in found.into_iter().skip(picker.scroll).take(rows).enumerate() {
        let area = Area(PAGE + 4, list_top + 4 + row as i32 * PICK_ROW, PAGE_WIDTH - 8, PICK_ROW);
        if ui.hotspot(area, Action::PickApp(index)) {
            ui.panel(area, 0x17FF_FFFF);
        }
        let Area(x, y, w, h) = area;
        let size = ui.canvas.px(24);
        let icon = prefs.cached_icon(&format!("{size}:app:{}", app.id), || shell::icon(&app.id, size));
        if let Some(pixels) = icon {
            let rect = ui.rect(Area(x + 8, y + h / 2 - 12, 24, 24));
            ui.canvas.image(rect.left, rect.top, rect.width(), &pixels);
        } else {
            ui.glyph(Area(x + 10, y, 20, h), '\u{ECAA}', 16, FAINT);
        }
        ui.text(Area(x + 44, y, w - 56, h), &app.name, 14, WHITE);
    }
}

pub fn open_picker(prefs: &mut Prefs, window: HWND) {
    prefs.picker = Some(Picker::default());
    prefs.focus = Some(Field::Search);
    prefs.input = Default::default();
    let (send, receive) = std::sync::mpsc::channel();
    prefs.loading = Some(receive);
    let window = window as usize;
    let _ = std::thread::Builder::new().name("apps".into()).spawn(move || {
        let _ = send.send(shell::installed_apps());
        // SAFETY: posting; fails harmlessly if the window is gone.
        unsafe { PostMessageW(window as HWND, WM_APPS_LOADED, 0, 0) };
    });
}

fn add(prefs: &mut Prefs, item: Item) {
    prefs.edit(|p| p.items.push(item));
    prefs.item_scroll = prefs.profile().map_or(0, |p| p.items.len().saturating_sub(item_rows(p)));
}

fn pick(prefs: &mut Prefs, index: usize) {
    if let Some(app) = prefs.picker.as_ref().and_then(|p| p.apps.get(index)).cloned() {
        add(prefs, Item { name: app.name, kind: Kind::StoreApp, target: app.id, ..Item::default() });
    }
    prefs.picker = None;
    prefs.focus = None;
}

/// Enter in the search field takes the best match.
pub fn pick_first(prefs: &mut Prefs) {
    let first = prefs.picker.as_ref().and_then(|p| matching(prefs, p).first().map(|m| m.0));
    if let Some(index) = first {
        pick(prefs, index);
    }
}

/// The item a file or folder path becomes.
pub fn item_for(path: &str) -> Item {
    let file = std::path::Path::new(path);
    let extension = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let kind = if file.is_dir() {
        Kind::Folder
    } else {
        match extension.as_str() {
            "exe" => Kind::Executable,
            "lnk" => Kind::Shortcut,
            "bat" | "cmd" => Kind::Command,
            _ => Kind::File,
        }
    };
    let name = if kind == Kind::Folder { file.file_name() } else { file.file_stem() };
    Item {
        name: name.map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned()),
        kind,
        target: path.to_owned(),
        ..Item::default()
    }
}

pub fn add_path(prefs: &mut Prefs, path: &str) {
    add(prefs, item_for(path));
}

/// Adds what is typed in the link field, if it looks like a link.
pub fn add_url(prefs: &mut Prefs) {
    let url = prefs.input.text().trim().to_owned();
    let Some((scheme, rest)) = url.split_once(':') else { return };
    let rest = rest.trim_start_matches('/');
    if scheme.len() < 2 || rest.is_empty() {
        return;
    }
    let name = if scheme.starts_with("http") { rest.split('/').next().unwrap_or(rest).to_owned() } else { url.clone() };
    add(prefs, Item { name, kind: Kind::Url, target: url, ..Item::default() });
}

pub fn act(prefs: &mut Prefs, action: Action) {
    match action {
        Action::NewProfile => {
            if let Some(list) = &mut prefs.profiles {
                list.push(Profile { name: format!("Профиль {}", list.len() + 1), ..Profile::default() });
                prefs.selected = list.len() - 1;
                prefs.list_scroll = list.len().saturating_sub(LIST_ROWS);
                prefs.item_scroll = 0;
                prefs.picker = None;
                prefs.editing = true;
                prefs.save_profiles();
            }
        }
        Action::Back => {
            prefs.editing = false;
            prefs.picker = None;
            prefs.focus = None;
        }
        Action::DeleteProfile => {
            // A second, deliberate click does it.
            if prefs.confirm_delete.press(prefs.selected)
                && let Some(list) = &mut prefs.profiles
                && prefs.selected < list.len()
            {
                list.remove(prefs.selected);
                prefs.selected = prefs.selected.min(list.len().saturating_sub(1));
                prefs.list_scroll = prefs.list_scroll.min(list.len().saturating_sub(LIST_ROWS));
                prefs.item_scroll = 0;
                prefs.editing = false;
                prefs.save_profiles();
            }
        }
        Action::RunProfile => {
            if let Some(profile) = prefs.profile() {
                app::run_profile(&profile.id);
            }
        }
        Action::Run(index) => {
            if let Some(profile) = prefs.profiles.as_ref().and_then(|l| l.get(index)) {
                app::run_profile(&profile.id);
            }
        }
        Action::Mode(mode) => prefs.edit(|p| p.launch_mode = mode),
        Action::Delay(item, change) => prefs.edit(|p| {
            let value = match item {
                Some(i) => p.items.get_mut(i).map(|item| &mut item.delay_ms),
                None => Some(&mut p.step_delay_ms),
            };
            if let Some(value) = value {
                *value = value.saturating_add_signed(change).min(600_000);
            }
        }),
        Action::ItemSwitch(i) => prefs.edit(|p| {
            if let Some(item) = p.items.get_mut(i) {
                item.enabled = !item.enabled;
            }
        }),
        Action::ItemAdmin(i) => prefs.edit(|p| {
            if let Some(item) = p.items.get_mut(i) {
                item.run_as_admin = !item.run_as_admin;
            }
        }),
        Action::SetRunning(i, choice) => prefs.edit(|p| {
            if let Some(item) = p.items.get_mut(i) {
                item.if_running = choice;
            }
        }),
        Action::SetContainer(i, container) => prefs.edit(|p| {
            if let Some(item) = p.items.get_mut(i) {
                item.container = container;
            }
        }),
        Action::ItemMove(i, up) => prefs.edit(|p| {
            let other = if up { i.checked_sub(1) } else { Some(i + 1) };
            if let Some(other) = other.filter(|&o| o < p.items.len() && i < p.items.len()) {
                p.items.swap(i, other);
            }
        }),
        Action::ItemRemove(i) => {
            prefs.edit(|p| {
                if i < p.items.len() {
                    p.items.remove(i);
                }
            });
            let (count, rows) = prefs.profile().map_or((0, 1), |p| (p.items.len(), item_rows(p)));
            prefs.item_scroll = prefs.item_scroll.min(count.saturating_sub(rows));
        }
        // commit() has already added the link when the field lost focus to this button.
        Action::AddUrl => {}
        Action::PickApp(index) => pick(prefs, index),
        Action::CancelAdd => {
            prefs.picker = None;
            prefs.focus = None;
        }
        _ => {}
    }
}

pub fn wheel(prefs: &mut Prefs, _window: HWND, step: isize) {
    let scroll = |value: usize, count: usize, rows: usize| value.saturating_add_signed(step).min(count.saturating_sub(rows));
    if !prefs.editing {
        let count = prefs.profiles.as_ref().map_or(0, Vec::len);
        prefs.list_scroll = scroll(prefs.list_scroll, count, LIST_ROWS);
        return;
    }
    let Some(profile) = prefs.profile() else { return };
    let (count, rows) = (profile.items.len(), item_rows(profile));
    let pick_top = items_top(profile) - 44;
    if let Some(count) = prefs.picker.as_ref().map(|p| matching(prefs, p).len()) {
        if let Some(picker) = &mut prefs.picker {
            picker.scroll = scroll(picker.scroll, count, pick_rows(pick_top));
        }
    } else {
        prefs.item_scroll = scroll(prefs.item_scroll, count, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_becomes_the_right_kind_of_item() {
        let exe = item_for(r"C:\x\Tool.exe");
        assert_eq!((exe.kind, exe.name.as_str()), (Kind::Executable, "Tool"));
        assert_eq!(item_for(r"C:\x\Game.lnk").kind, Kind::Shortcut);
        assert_eq!(item_for(r"C:\x\notes.txt").kind, Kind::File);
        assert_eq!(item_for(r"C:\Windows").kind, Kind::Folder);
    }

    #[test]
    fn counts_in_russian() {
        assert_eq!(plural(1, "программа", "программы", "программ"), "1 программа");
        assert_eq!(plural(3, "программа", "программы", "программ"), "3 программы");
        assert_eq!(plural(11, "программа", "программы", "программ"), "11 программ");
        assert_eq!(plural(22, "программа", "программы", "программ"), "22 программы");
    }
}
