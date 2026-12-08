//! The "Общие" page: groups of settings in cards, as in Windows 11's own settings.

use super::{Action, CONTENT_TOP, PAGE, PAGE_WIDTH, Prefs, Switch, Target};
use crate::settings::Glass;
use crate::ui::panel::{Area, FAINT, Ui};

const ROW: i32 = 56;
const HEADER: i32 = 34;
const GAP: i32 = 14;

/// A section title and the card under it; returns where the rows start.
fn section(ui: &mut Ui<Action>, y: &mut i32, title: &str, rows: i32) -> i32 {
    ui.heading(Area(PAGE + 2, *y, PAGE_WIDTH, 26), title);
    *y += HEADER;
    let top = *y;
    ui.card(Area(PAGE, top, PAGE_WIDTH, rows * ROW));
    for i in 1..rows {
        ui.rule(PAGE + 1, top + i * ROW, PAGE_WIDTH - 2);
    }
    *y += rows * ROW + GAP;
    top
}

fn switch_row(ui: &mut Ui<Action>, y: i32, glyph: char, title: &str, hint: &str, on: bool, switch: Switch) {
    let middle = ui.row(Area(PAGE, y, PAGE_WIDTH, ROW), Some(glyph), title, hint, FAINT);
    ui.switch(PAGE + PAGE_WIDTH - 56, middle - 10, on, Action::Switch(switch));
}

pub fn draw(prefs: &mut Prefs, ui: &mut Ui<Action>) {
    let mut y = CONTENT_TOP;
    let settings = prefs.settings.clone();

    let top = section(ui, &mut y, "Функции", 3);
    switch_row(ui, top, '\u{E7C2}', "Alt-перетаскивание", "Alt + левая кнопка двигает окно, Alt + правая меняет размер", settings.alt_drag, Switch::AltDrag);
    switch_row(ui, top + ROW, '\u{F0E2}', "Зоны", "Shift при перетаскивании окна; Win + PgUp / PgDn — окна одной зоны", settings.zones, Switch::Zones);
    switch_row(ui, top + 2 * ROW, '\u{E962}', "Найти мышь", "Два раза нажмите левый Ctrl — курсор подсветится", settings.find_mouse, Switch::FindMouse);

    let top = section(ui, &mut y, "Сочетания клавиш", 2);
    for (i, (glyph, title, hint, target, current)) in [
        ('\u{E721}', "Палитра", "Поиск приложений и профилей", Target::Palette, settings.palette_hotkey.clone()),
        ('\u{E840}', "Поверх всех окон", "Закрепляет активное окно над остальными", Target::Top, settings.top_hotkey.clone()),
    ]
    .into_iter()
    .enumerate()
    {
        let row = top + i as i32 * ROW;
        let (hint, color) = prefs.hotkey_hint(target, &current, hint);
        let middle = ui.row(Area(PAGE, row, PAGE_WIDTH, ROW), Some(glyph), title, &hint, color);
        prefs.hotkey_button(ui, PAGE + PAGE_WIDTH - 16, middle, target, &current);
    }

    let top = section(ui, &mut y, "Система и вид", 3);
    switch_row(ui, top, '\u{E7E8}', "Запускать вместе с Windows", "Barabashka стартует сама после входа в систему", prefs.autostart, Switch::Autostart);
    switch_row(ui, top + ROW, '\u{E72E}', "«Кто занимает файл?» в проводнике", "Shift + правый клик по файлу или папке", prefs.menu, Switch::Menu);
    let middle = ui.row(Area(PAGE, top + 2 * ROW, PAGE_WIDTH, ROW), Some('\u{E790}'), "Стекло", "Как выглядят окна Barabashka", FAINT);
    ui.segmented(
        Area(PAGE + PAGE_WIDTH - 16 - 360, middle - 16, 360, 32),
        &[
            ("Как панель", settings.glass == Glass::Taskbar, Action::Glass(Glass::Taskbar)),
            ("Прозрачное", settings.glass == Glass::Clear, Action::Glass(Glass::Clear)),
            ("Плотное", settings.glass == Glass::Dense, Action::Glass(Glass::Dense)),
        ],
    );
}
