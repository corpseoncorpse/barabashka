//! The "Игры" page: programs whose maximized windows take the whole screen down to the bottom, under
//! the floating taskbar (see `stretch`).

use super::{Action, CONTENT_TOP, HEIGHT, PAGE, PAGE_WIDTH, Prefs};
use crate::ui::panel::{Area, FAINT, Style, Ui, WHITE};

const ROW: i32 = 52;
const GAME: char = '\u{E7FC}';

/// The icon of a program by its path, or the game sign.
fn icon(prefs: &Prefs, ui: &mut Ui<Action>, path: Option<&str>, x: i32, middle: i32) {
    let size = ui.canvas.px(24);
    let pixels = path.and_then(|p| prefs.cached_icon(&format!("{size}:file:{p}"), || crate::palette::shell::file_icon(p, size)));
    match pixels {
        Some(pixels) => {
            let rect = ui.rect(Area(x, middle - 12, 24, 24));
            ui.canvas.image(rect.left, rect.top, rect.width(), &pixels);
        }
        None => ui.glyph(Area(x, middle - 12, 24, 24), GAME, 18, WHITE),
    }
}

/// The program's file name without ".exe", as it reads best.
fn display_name(file: &str) -> &str {
    file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file)
}

pub fn draw(prefs: &mut Prefs, ui: &mut Ui<Action>) {
    let mut y = CONTENT_TOP - 8;
    ui.text(Area(PAGE + 2, y, PAGE_WIDTH, 20), "Развёрнутое окно этих программ занимает экран до самого низа, а панель задач остаётся видна поверх.", 13, FAINT);
    ui.text(Area(PAGE + 2, y + 20, PAGE_WIDTH, 20), "Кнопки окна работают как обычно. Это не полный экран: панель задач не прячется.", 13, FAINT);
    y += 56;

    let games = prefs.settings.full_height.clone();
    let rows = games.len().max(1) as i32;
    ui.card(Area(PAGE, y, PAGE_WIDTH, rows * ROW));
    if games.is_empty() {
        ui.text(Area(PAGE + 20, y, PAGE_WIDTH - 40, ROW), "Пока ни одной — добавьте игру из открытых программ.", 14, FAINT);
    }
    for (i, game) in games.iter().enumerate() {
        let top = y + i as i32 * ROW;
        if i > 0 {
            ui.rule(PAGE + 1, top, PAGE_WIDTH - 2);
        }
        let middle = top + ROW / 2;
        let path = prefs.running.iter().find(|(name, _)| name.eq_ignore_ascii_case(game)).map(|(_, path)| path.clone());
        icon(prefs, ui, path.as_deref(), PAGE + 18, middle);
        ui.text(Area(PAGE + 56, top, PAGE_WIDTH - 140, ROW), display_name(game), 14, WHITE);
        ui.icon_button(Area(PAGE + PAGE_WIDTH - 52, middle - 18, 36, 36), '\u{E74D}', "", Style::Quiet, Action::RemoveGame(i));
    }
    y += rows * ROW + 14;

    let (glyph, label) =
        if prefs.choosing_game { ('\u{E70E}', "Скрыть список") } else { ('\u{E710}', "Добавить из открытых программ") };
    ui.icon_button(Area(PAGE, y, 300, 36), glyph, label, Style::Normal, Action::ChooseGame);
    y += 52;
    if !prefs.choosing_game {
        return;
    }

    // What is open now, but not on the list yet; as many as fit.
    let choices: Vec<(String, String)> = prefs
        .running
        .iter()
        .filter(|(name, _)| !games.iter().any(|g| g.eq_ignore_ascii_case(name)))
        .cloned()
        .collect();
    ui.heading(Area(PAGE + 2, y, PAGE_WIDTH, 26), "Сейчас открыты");
    y += 34;
    let fit = ((HEIGHT - 20 - y) / ROW).max(1) as usize;
    let shown = choices.len().min(fit);
    if shown == 0 {
        ui.text(Area(PAGE + 2, y, PAGE_WIDTH, 24), "Откройте игру — она появится здесь.", 13, FAINT);
        return;
    }
    ui.card(Area(PAGE, y, PAGE_WIDTH, shown as i32 * ROW));
    for (i, (name, path)) in choices.iter().take(shown).enumerate() {
        let top = y + i as i32 * ROW;
        if i > 0 {
            ui.rule(PAGE + 1, top, PAGE_WIDTH - 2);
        }
        let middle = top + ROW / 2;
        icon(prefs, ui, Some(path), PAGE + 18, middle);
        ui.text(Area(PAGE + 56, top, PAGE_WIDTH - 220, ROW), display_name(name), 14, WHITE);
        ui.icon_button(Area(PAGE + PAGE_WIDTH - 136, middle - 16, 120, 32), '\u{E710}', "Добавить", Style::Selected, Action::AddGame(name.clone()));
    }
}

/// Changes to the list, saved and put into effect at once.
pub fn act(prefs: &mut Prefs, action: Action) {
    match action {
        Action::ChooseGame => {
            prefs.choosing_game = !prefs.choosing_game;
            prefs.running = crate::stretch::running_programs();
        }
        Action::AddGame(name) => prefs.change_settings(|s| {
            if !s.full_height.iter().any(|g| g.eq_ignore_ascii_case(&name)) {
                s.full_height.push(name);
            }
        }),
        Action::RemoveGame(index) => prefs.change_settings(|s| {
            if index < s.full_height.len() {
                s.full_height.remove(index);
            }
        }),
        _ => {}
    }
}
