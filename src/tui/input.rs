//! Keyboard and mouse input.
//!
//! All interaction rules live here. The functions are deliberately small and
//! side-effect free with respect to the terminal: they mutate [`App`] and
//! [`UiState`] only. Rendering reads the result on the next frame.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::app::{Action, App, KeyOutcome, Screen, WizardFocus};
use crate::editor::{EditorKind, EditorMode};
use crate::events::NoticeLevel;
use crate::models::BuildOp;
use crate::tui::state::{ButtonId, HitId, PanelId, ScrollState, UiState};

/// Commands offered by the Ctrl+K palette. Keeping the table static makes the
/// palette predictable and cheap to filter.
pub const PALETTE_COMMANDS: &[(&str, &str)] = &[
    ("Build selected package", "build pkg"),
    ("Run checks", "build check"),
    ("Cancel active build", "build cancel"),
    ("Open Build Center", "view build"),
    ("Open Packages", "view packages"),
    ("Open Package Studio", "view template"),
    ("Open Dependencies", "view deps"),
    ("Open Patches", "view patches"),
    ("Open Diagnostics", "view diagnostics"),
    ("Open Git & Repos", "view git"),
    ("Open Workspaces", "view workspaces"),
    ("Open Settings", "view settings"),
    ("Validate template", "template validate"),
    ("Edit template (external)", "template edit"),
    ("Edit template (built-in studio)", "template studio"),
    ("Update wizard (guided)", "update wizard"),
    ("Lint template with xlint", "lint"),
    ("Build flags", "flags"),
    ("xbps-src show package", "xbps show"),
    ("xbps-src show-files", "xbps show-files"),
    ("xbps-src show-options", "xbps show-options"),
    ("xbps-src show-deps", "xbps show-deps"),
    ("xbps-src show-shlib-provides", "xbps show-shlib-provides"),
    ("xbps-src show-shlib-requires", "xbps show-shlib-requires"),
    ("xbps-src consistency-check", "xbps consistency-check"),
    ("Inspect built .xbps", "xbps inspect"),
    ("Test-install built package", "xbps install-test"),
    ("Dependency cycles", "deps cycles"),
    ("Create patch from git diff", "patch from-git"),
    ("Verify distfiles", "source verify"),
    ("Check for updates", "update check"),
    ("Open upstream GitHub", "update open"),
    ("Git status", "git status"),
    ("Git diff", "git diff"),
    ("Git fetch", "git fetch"),
    ("Git pull", "git pull"),
    ("Git push", "git push"),
    ("List releases", "release list"),
    ("Index repository", "release index"),
    ("Diagnose last build", "diagnose last"),
    ("Toggle theme", "theme toggle"),
    ("Toggle confirmations", "confirm"),
    ("Toggle installed checks", "check-installed"),
    ("Refresh workspace", "workspace refresh"),
    ("Help", "help"),
    ("Quit", "quit"),
];

pub fn handle_key(app: &mut App, ui: &mut UiState, key: KeyEvent) -> KeyOutcome {
    if ui.palette.open {
        return palette_key(app, ui, key);
    }
    if app.confirm.is_some() {
        return confirm_key(app, key);
    }
    if app.command_mode {
        return command_key(app, ui, key);
    }
    if app.help {
        return help_key(app, ui, key);
    }
    if app.inspect.is_some() {
        return inspect_key(app, ui, key);
    }
    if app.wizard.open {
        return wizard_key(app, ui, key);
    }
    if app.editor.is_some() {
        return editor_key(app, ui, key);
    }

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        match key.code {
            KeyCode::Char('c') => app.request_quit(),
            KeyCode::Char('k') => ui.palette.open(),
            _ => {}
        }
        return KeyOutcome::Continue;
    }

    match key.code {
        KeyCode::Tab => ui.focus.next(1),
        KeyCode::BackTab => ui.focus.next(-1),
        KeyCode::Char(c) if c.is_ascii_digit() => {
            let index = if c == '0' {
                9
            } else {
                c.to_digit(10).expect("digit") as usize - 1
            };
            app.select_screen(Screen::ALL[index]);
        }
        KeyCode::Char('?') | KeyCode::F(1) => app.help = true,
        KeyCode::Char(':') => {
            app.command_mode = true;
            app.command = ":".into();
            ui.begin_command(&app.command);
        }
        KeyCode::Char('/') => {
            app.select_screen(Screen::Packages);
            app.command_mode = true;
            app.command = ":filter ".into();
            ui.begin_command(&app.command);
        }
        KeyCode::Char('q') => app.request_quit(),
        KeyCode::Char('r') => {
            app.refresh_all();
            app.notify(NoticeLevel::Info, "workspace data refreshed");
        }
        KeyCode::Char('e') => return edit_selected(app),
        KeyCode::Char('E') => {
            let result = if app.screen == Screen::Patches {
                app.open_patch_editor(None)
            } else {
                app.open_template_editor()
            };
            notify_command(app, result);
        }
        KeyCode::Char('U') => {
            if let Err(error) = app.open_update_wizard(None) {
                app.notify(NoticeLevel::Error, error.to_string());
            }
        }
        KeyCode::Char('l') => {
            run_command(app, "lint");
        }
        KeyCode::Char('u') => {
            app.select_screen(Screen::Packages);
            if let Err(error) = app.request_update_check(None) {
                app.notify(NoticeLevel::Error, error.to_string());
            } else {
                app.notify(NoticeLevel::Info, "checking upstream for updates...");
            }
        }
        KeyCode::Char('v') => {
            return run_command(app, "template validate");
        }
        KeyCode::Char('b') => {
            start_selected_build(app);
        }
        KeyCode::Char('x') => {
            if let Err(error) = app.cancel_active_build() {
                app.notify(NoticeLevel::Error, error.to_string());
            } else {
                app.notify(NoticeLevel::Warning, "build termination requested");
            }
        }
        KeyCode::Char('t') if app.screen == Screen::Settings => {
            if let Err(error) = app.toggle_theme() {
                app.notify(NoticeLevel::Error, error.to_string());
            }
        }
        KeyCode::Esc => app.message = None,
        _ => focused_key(app, ui, key),
    }
    KeyOutcome::Continue
}

fn confirm_key(app: &mut App, key: KeyEvent) -> KeyOutcome {
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    match key.code {
        KeyCode::Enter => {
            let confirm = app.confirm.take().expect("confirm present");
            match app.apply_action(confirm.action) {
                Ok(message) => {
                    if !message.is_empty() {
                        app.notify(NoticeLevel::Success, message);
                    }
                }
                Err(error) => app.notify(NoticeLevel::Error, error.to_string()),
            }
        }
        KeyCode::Esc | KeyCode::Char('q') => app.confirm = None,
        _ => {}
    }
    if ctrl_c {
        app.confirm = None;
        app.request_quit();
    }
    KeyOutcome::Continue
}

fn command_key(app: &mut App, ui: &mut UiState, key: KeyEvent) -> KeyOutcome {
    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
    if ctrl_c {
        app.command_mode = false;
        app.command.clear();
        app.request_quit();
        return KeyOutcome::Continue;
    }
    match key.code {
        KeyCode::Char(c) => {
            let byte = ui.command_cursor_byte(&app.command);
            app.command.insert(byte, c);
            ui.command_cursor += 1;
        }
        KeyCode::Backspace => {
            if ui.command_cursor > 0 {
                let target = ui.command_cursor - 1;
                let start = char_byte(&app.command, target);
                let end = char_byte(&app.command, ui.command_cursor);
                app.command.replace_range(start..end, "");
                ui.command_cursor = target;
            }
        }
        KeyCode::Delete => {
            let start = ui.command_cursor_byte(&app.command);
            if start < app.command.len() {
                let end = app.command[start..]
                    .char_indices()
                    .nth(1)
                    .map(|(index, _)| start + index)
                    .unwrap_or(app.command.len());
                app.command.replace_range(start..end, "");
            }
        }
        KeyCode::Left => {
            ui.command_cursor = ui.command_cursor.saturating_sub(1);
        }
        KeyCode::Right => {
            if ui.command_cursor < app.command.chars().count() {
                ui.command_cursor += 1;
            }
        }
        KeyCode::Home => ui.command_cursor = 0,
        KeyCode::End => ui.command_cursor = app.command.chars().count(),
        KeyCode::Enter => {
            let command = app.command.clone();
            app.command_mode = false;
            app.command.clear();
            ui.command_cursor = 0;
            match app.execute_command(&command) {
                Ok(message) if !message.is_empty() => app.notify(NoticeLevel::Info, message),
                Ok(_) => {}
                Err(error) => app.notify(NoticeLevel::Error, error.to_string()),
            }
        }
        KeyCode::Esc => {
            app.command_mode = false;
            app.command.clear();
            ui.command_cursor = 0;
        }
        _ => {}
    }
    KeyOutcome::Continue
}

fn help_key(app: &mut App, ui: &mut UiState, key: KeyEvent) -> KeyOutcome {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        app.request_quit();
        return KeyOutcome::Continue;
    }
    let total = ui.help.total;
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::F(1) => {
            app.help = false;
            ui.help.home();
        }
        KeyCode::Up | KeyCode::Char('k') => ui.help.scroll(-1),
        KeyCode::Down | KeyCode::Char('j') => ui.help.scroll(1),
        KeyCode::PageUp => ui.help.page(-1, total),
        KeyCode::PageDown => ui.help.page(1, total),
        KeyCode::Home => ui.help.home(),
        KeyCode::End => ui.help.end(total),
        _ => {}
    }
    KeyOutcome::Continue
}

fn inspect_key(app: &mut App, ui: &mut UiState, key: KeyEvent) -> KeyOutcome {
    let total = ui.inspect.total;
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => app.inspect = None,
        KeyCode::Up | KeyCode::Char('k') => ui.inspect.scroll(-1),
        KeyCode::Down | KeyCode::Char('j') => ui.inspect.scroll(1),
        KeyCode::PageUp => ui.inspect.page(-1, total),
        KeyCode::PageDown => ui.inspect.page(1, total),
        KeyCode::Home => ui.inspect.home(),
        KeyCode::End => ui.inspect.end(total),
        _ => {}
    }
    KeyOutcome::Continue
}

fn wizard_select_candidate(app: &mut App, delta: isize) {
    let len = app.wizard.candidates.len();
    if len == 0 {
        return;
    }
    let current = app.wizard.selected_candidate.min(len - 1) as isize;
    let next = (current + delta).rem_euclid(len as isize) as usize;
    app.wizard.selected_candidate = next;
    let version = app.wizard.candidates[next].version.clone();
    app.wizard.set_version(&version);
}

fn wizard_prepare(app: &mut App) {
    match app.wizard_prepare() {
        Ok(message) => app.notify(NoticeLevel::Info, message),
        Err(error) => {
            app.wizard.error = Some(error.to_string());
            app.notify(NoticeLevel::Error, error.to_string());
        }
    }
}

fn wizard_apply(app: &mut App) {
    match app.wizard_apply() {
        Ok(message) => app.notify(NoticeLevel::Info, message),
        Err(error) => {
            app.wizard.error = Some(error.to_string());
            app.notify(NoticeLevel::Error, error.to_string());
        }
    }
}

fn wizard_commit(app: &mut App) {
    match app.wizard_commit() {
        Ok(message) => {
            app.wizard.error = None;
            app.notify(NoticeLevel::Success, format!("committed: {message}"));
        }
        Err(error) => {
            app.wizard.error = Some(error.to_string());
            app.notify(NoticeLevel::Error, error.to_string());
        }
    }
}

fn wizard_undo(app: &mut App) {
    match app.wizard_undo() {
        Ok(message) => {
            app.wizard.error = None;
            app.notify(NoticeLevel::Success, message);
        }
        Err(error) => {
            app.wizard.error = Some(error.to_string());
            app.notify(NoticeLevel::Error, error.to_string());
        }
    }
}

fn wizard_key(app: &mut App, ui: &mut UiState, key: KeyEvent) -> KeyOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        match key.code {
            KeyCode::Char('c') => app.request_quit(),
            KeyCode::Char('r') => {
                app.wizard_start_discovery();
                app.notify(
                    NoticeLevel::Info,
                    "scanning GitHub and xbps-src update-check...",
                );
            }
            _ => {}
        }
        return KeyOutcome::Continue;
    }
    match key.code {
        KeyCode::Esc => {
            app.wizard.open = false;
            app.notify(NoticeLevel::Info, "update wizard closed");
        }
        KeyCode::Tab => app.wizard.next_focus(1),
        KeyCode::BackTab => app.wizard.next_focus(-1),
        _ => match app.wizard.focus {
            WizardFocus::Version => match key.code {
                KeyCode::Char(c) => app.wizard.insert_char(c),
                KeyCode::Backspace => app.wizard.backspace(),
                KeyCode::Delete => app.wizard.backspace(),
                KeyCode::Left => app.wizard.left(),
                KeyCode::Right => app.wizard.right(),
                KeyCode::Home => app.wizard.home(),
                KeyCode::End => app.wizard.end(),
                KeyCode::Enter => wizard_prepare(app),
                KeyCode::Up => wizard_select_candidate(app, -1),
                KeyCode::Down => wizard_select_candidate(app, 1),
                _ => {}
            },
            WizardFocus::Candidates => match key.code {
                KeyCode::Up | KeyCode::Char('k') => wizard_select_candidate(app, -1),
                KeyCode::Down | KeyCode::Char('j') => wizard_select_candidate(app, 1),
                KeyCode::Home => {
                    if !app.wizard.candidates.is_empty() {
                        app.wizard.selected_candidate = 0;
                        let version = app.wizard.candidates[0].version.clone();
                        app.wizard.set_version(&version);
                    }
                }
                KeyCode::End => {
                    if !app.wizard.candidates.is_empty() {
                        let last = app.wizard.candidates.len() - 1;
                        app.wizard.selected_candidate = last;
                        let version = app.wizard.candidates[last].version.clone();
                        app.wizard.set_version(&version);
                    }
                }
                KeyCode::Enter => app.wizard.focus = WizardFocus::Version,
                KeyCode::Char('p') => wizard_prepare(app),
                KeyCode::Char('r') => app.wizard_start_discovery(),
                _ => {}
            },
            WizardFocus::Preview => match key.code {
                KeyCode::Up | KeyCode::Char('k') => ui.wizard.scroll(-1),
                KeyCode::Down | KeyCode::Char('j') => ui.wizard.scroll(1),
                KeyCode::PageUp => {
                    let total = ui.wizard.total;
                    ui.wizard.page(-1, total);
                }
                KeyCode::PageDown => {
                    let total = ui.wizard.total;
                    ui.wizard.page(1, total);
                }
                KeyCode::Home => ui.wizard.home(),
                KeyCode::End => {
                    let total = ui.wizard.total;
                    ui.wizard.end(total);
                }
                KeyCode::Enter => wizard_apply(app),
                KeyCode::Char('p') => wizard_prepare(app),
                KeyCode::Char('r') => app.wizard_start_discovery(),
                KeyCode::Char('c') => wizard_commit(app),
                KeyCode::Char('u') => wizard_undo(app),
                _ => {}
            },
        },
    }
    KeyOutcome::Continue
}

fn save_editor(app: &mut App) {
    match app.editor_save() {
        Ok(message) => app.notify(NoticeLevel::Success, message),
        Err(error) => app.notify(NoticeLevel::Error, error.to_string()),
    }
}

fn editor_key(app: &mut App, ui: &mut UiState, key: KeyEvent) -> KeyOutcome {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        match key.code {
            KeyCode::Char('c') => app.request_quit(),
            KeyCode::Char('s') => save_editor(app),
            KeyCode::Char('z') => {
                let ws = app.active_workspace().cloned();
                let undo = app.editor.as_mut().is_some_and(|session| session.undo());
                if let Some(session) = app.editor.as_mut() {
                    if undo {
                        session.refresh_validation(ws.as_ref());
                        session.message = Some("undo".into());
                    } else {
                        session.message = Some("nothing to undo".into());
                    }
                }
            }
            KeyCode::Char('y') => {
                let ws = app.active_workspace().cloned();
                let redo = app.editor.as_mut().is_some_and(|session| session.redo());
                if let Some(session) = app.editor.as_mut() {
                    if redo {
                        session.refresh_validation(ws.as_ref());
                        session.message = Some("redo".into());
                    } else {
                        session.message = Some("nothing to redo".into());
                    }
                }
            }
            KeyCode::Char('f') => {
                if let Some(session) = app.editor.as_mut() {
                    session.mode = EditorMode::Search;
                    session.search_query.clear();
                    session.message =
                        Some("search: type text, Enter finds next, Esc leaves".into());
                }
            }
            KeyCode::Char('u') => {
                let ws = app.active_workspace().cloned();
                if let Some(session) = app.editor.as_mut() {
                    if session.mode == EditorMode::Form {
                        session.set_field_value("", ws.as_ref());
                    }
                }
            }
            _ => {}
        }
        return KeyOutcome::Continue;
    }

    let ws = app.active_workspace().cloned();

    match key.code {
        KeyCode::Esc => {
            if let Some(session) = app.editor.as_mut() {
                if session.mode != EditorMode::Raw {
                    session.mode = EditorMode::Raw;
                    session.message = None;
                    return KeyOutcome::Continue;
                }
            }
            if let Err(error) = app.close_editor(false) {
                app.notify(NoticeLevel::Error, error.to_string());
            }
            return KeyOutcome::Continue;
        }
        KeyCode::F(2) => {
            if let Some(session) = app.editor.as_mut() {
                session.mode = match (session.kind, session.mode) {
                    (EditorKind::Template, EditorMode::Raw) => EditorMode::Form,
                    (EditorKind::Template, EditorMode::Form) => EditorMode::Snippets,
                    (EditorKind::Template, EditorMode::Snippets) => EditorMode::Raw,
                    (EditorKind::Patch, EditorMode::Raw) => EditorMode::Snippets,
                    (EditorKind::Patch, EditorMode::Snippets) => EditorMode::Raw,
                    (_, other) => other,
                };
                session.message = Some(match session.mode {
                    EditorMode::Raw => "raw text mode".into(),
                    EditorMode::Form => {
                        "form mode — Up/Down choose field, Tab next, type to edit".into()
                    }
                    EditorMode::Snippets => "snippets — Up/Down choose, Enter inserts".into(),
                    EditorMode::Search => "search".into(),
                });
            }
            return KeyOutcome::Continue;
        }
        KeyCode::F(5) => {
            save_editor(app);
            return KeyOutcome::Continue;
        }
        _ => {}
    }

    let mode = app
        .editor
        .as_ref()
        .map(|session| session.mode)
        .unwrap_or(EditorMode::Raw);

    match mode {
        EditorMode::Raw => {
            let Some(session) = app.editor.as_mut() else {
                return KeyOutcome::Continue;
            };
            match key.code {
                KeyCode::Char(c) => session.insert_char(c, ws.as_ref()),
                KeyCode::Enter => session.insert_char('\n', ws.as_ref()),
                KeyCode::Tab => session.insert_char('\t', ws.as_ref()),
                KeyCode::Backspace => session.backspace(ws.as_ref()),
                KeyCode::Delete => session.delete(ws.as_ref()),
                KeyCode::Left => session.buffer.move_left(),
                KeyCode::Right => session.buffer.move_right(),
                KeyCode::Up => session.buffer.move_up(),
                KeyCode::Down => session.buffer.move_down(),
                KeyCode::Home => session.buffer.move_home(),
                KeyCode::End => session.buffer.move_end(),
                KeyCode::PageUp => session.buffer.move_page(-1, 15),
                KeyCode::PageDown => session.buffer.move_page(1, 15),
                _ => {}
            }
        }
        EditorMode::Search => {
            let Some(session) = app.editor.as_mut() else {
                return KeyOutcome::Continue;
            };
            match key.code {
                KeyCode::Char(c) => {
                    session.search_query.push(c);
                    session.message = None;
                }
                KeyCode::Backspace => {
                    session.search_query.pop();
                }
                KeyCode::Enter => {
                    let query = session.search_query.clone();
                    if session.find_next(&query) {
                        let line = session.buffer.cursor_line + 1;
                        session.message = Some(format!("match on line {line}"));
                    } else {
                        session.message = Some(format!("not found: {query}"));
                    }
                }
                _ => {}
            }
        }
        EditorMode::Form => {
            let Some(session) = app.editor.as_mut() else {
                return KeyOutcome::Continue;
            };
            let len = session.fields.len();
            if len == 0 {
                session.mode = EditorMode::Raw;
                return KeyOutcome::Continue;
            }
            session.field_index = session.field_index.min(len - 1);
            match key.code {
                KeyCode::Up => {
                    session.field_index = if session.field_index == 0 {
                        len - 1
                    } else {
                        session.field_index - 1
                    };
                }
                KeyCode::Down | KeyCode::Tab => {
                    session.field_index = (session.field_index + 1) % len;
                }
                KeyCode::BackTab => {
                    session.field_index = if session.field_index == 0 {
                        len - 1
                    } else {
                        session.field_index - 1
                    };
                }
                KeyCode::Backspace => session.edit_field_backspace(ws.as_ref()),
                KeyCode::Enter => {
                    session.field_index = (session.field_index + 1) % len;
                }
                KeyCode::Char(c) => session.edit_field_char(c, ws.as_ref()),
                _ => {}
            }
        }
        EditorMode::Snippets => {
            let Some(session) = app.editor.as_mut() else {
                return KeyOutcome::Continue;
            };
            let len = session.snippets().len();
            if len == 0 {
                return KeyOutcome::Continue;
            }
            session.snippet_index = session.snippet_index.min(len - 1);
            match key.code {
                KeyCode::Up => {
                    session.snippet_index = if session.snippet_index == 0 {
                        len - 1
                    } else {
                        session.snippet_index - 1
                    };
                }
                KeyCode::Down => {
                    session.snippet_index = (session.snippet_index + 1) % len;
                }
                KeyCode::Home => session.snippet_index = 0,
                KeyCode::End => session.snippet_index = len - 1,
                KeyCode::Enter => {
                    let name = session.snippets()[session.snippet_index].name;
                    session.insert_snippet(ws.as_ref());
                    session.message = Some(format!("inserted snippet: {name}"));
                }
                _ => {}
            }
        }
    }
    let _ = ui;
    KeyOutcome::Continue
}

fn palette_key(app: &mut App, ui: &mut UiState, key: KeyEvent) -> KeyOutcome {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        app.request_quit();
        return KeyOutcome::Continue;
    }
    let matches = palette_matches(&ui.palette.query);
    match key.code {
        KeyCode::Esc => ui.palette.close(),
        KeyCode::Enter => {
            if let Some(index) = matches.get(ui.palette.selected).copied() {
                let command = PALETTE_COMMANDS[index].1;
                ui.palette.close();
                match app.execute_command(command) {
                    Ok(message) if !message.is_empty() => app.notify(NoticeLevel::Info, message),
                    Ok(_) => {}
                    Err(error) => app.notify(NoticeLevel::Error, error.to_string()),
                }
            }
        }
        KeyCode::Up => {
            if !matches.is_empty() {
                ui.palette.selected = if ui.palette.selected == 0 {
                    matches.len() - 1
                } else {
                    ui.palette.selected - 1
                };
            }
        }
        KeyCode::Down => {
            if !matches.is_empty() {
                ui.palette.selected = (ui.palette.selected + 1) % matches.len();
            }
        }
        KeyCode::PageUp => {
            ui.palette.selected = ui.palette.selected.saturating_sub(5);
        }
        KeyCode::PageDown => {
            ui.palette.selected = (ui.palette.selected + 5).min(matches.len().saturating_sub(1));
        }
        KeyCode::Home => ui.palette.selected = 0,
        KeyCode::End => ui.palette.selected = matches.len().saturating_sub(1),
        KeyCode::Char(c) => ui.palette.insert(c),
        KeyCode::Backspace => ui.palette.backspace(),
        KeyCode::Left => ui.palette.left(),
        KeyCode::Right => ui.palette.right(),
        _ => {}
    }
    KeyOutcome::Continue
}

fn focused_key(app: &mut App, ui: &mut UiState, key: KeyEvent) {
    let panel = ui.focus.focused();
    match panel {
        PanelId::Sidebar => match key.code {
            KeyCode::Up | KeyCode::Char('k') => app.move_screen(-1),
            KeyCode::Down | KeyCode::Char('j') => app.move_screen(1),
            KeyCode::Home => app.select_screen(Screen::ALL[0]),
            KeyCode::End => app.select_screen(Screen::ALL[Screen::ALL.len() - 1]),
            KeyCode::Enter => ui.focus.first_content(),
            _ => {}
        },
        PanelId::PackageList => {
            let len = app.filtered_packages().len();
            list_key(app, key, len, |app, delta| app.move_package(delta));
            if key.code == KeyCode::Enter {
                app.select_screen(Screen::Template);
            }
        }
        PanelId::WorkspaceList => {
            let len = app.workspaces.len();
            list_key(app, key, len, |app, delta| app.move_workspace(delta));
        }
        PanelId::PatchList => {
            let len = app.patches.len();
            list_key(app, key, len, |app, delta| app.move_patch(delta));
            if key.code == KeyCode::Enter {
                ui.focus.focus(PanelId::PatchPreview);
            }
        }
        PanelId::BuildPhases => {
            let len = BuildOp::all().len();
            list_key(app, key, len, |app, delta| app.move_op(delta));
            if key.code == KeyCode::Enter {
                start_selected_build(app);
            }
        }
        PanelId::BuildHistory => {
            let len = app.builds.len();
            list_key(app, key, len, |app, delta| app.move_build(delta));
            if key.code == KeyCode::Enter {
                if let Err(error) = app.load_build_log(app.build_index) {
                    app.notify(NoticeLevel::Error, error.to_string());
                } else {
                    ui.build_log.resume_follow();
                }
            }
        }
        PanelId::DiagnosticList => {
            let len = app.findings.len();
            list_key(app, key, len, |app, delta| app.move_finding(delta));
            if key.code == KeyCode::Enter {
                if let Some(finding) = app.findings.get(app.diagnostic_index) {
                    app.notify(
                        NoticeLevel::Info,
                        finding
                            .evidence
                            .clone()
                            .unwrap_or_else(|| finding.detail.clone()),
                    );
                }
            }
        }
        PanelId::GitChanges => {
            let len = app.git.changes.len();
            list_key(app, key, len, |app, delta| app.move_git(delta));
            if key.code == KeyCode::Enter {
                ui.focus.focus(PanelId::GitDiff);
            }
        }
        PanelId::TemplateVars => {
            let len = app
                .template
                .as_ref()
                .map(|info| info.vars.len())
                .unwrap_or(0);
            ui.lists.template_vars.scroll(key_delta(key), len, false);
        }
        PanelId::DependencyList => {
            let len = app.dependencies.len();
            ui.lists.dependencies.scroll(key_delta(key), len, false);
        }
        PanelId::BuildOutputs => {
            let len = app.outputs.len();
            ui.lists.outputs.scroll(key_delta(key), len, false);
        }
        PanelId::DashboardTools => {
            let len = app.tools.len();
            ui.lists.tools.scroll(key_delta(key), len, false);
        }
        PanelId::DashboardActivity => {
            let len = app.builds.len().min(20);
            ui.lists.activity.scroll(key_delta(key), len, false);
        }
        PanelId::BuildLog => match key.code {
            KeyCode::Up | KeyCode::Char('k') => ui.build_log.scroll(-1),
            KeyCode::Down | KeyCode::Char('j') => ui.build_log.scroll(1),
            KeyCode::PageUp => ui.build_log.page(-1),
            KeyCode::PageDown => ui.build_log.page(1),
            KeyCode::Home => ui.build_log.home(),
            KeyCode::End => ui.build_log.end(),
            _ => {}
        },
        PanelId::WorkspaceDetail => text_key(&mut ui.text.workspace_detail, key),
        PanelId::PackageDetail => text_key(&mut ui.text.package_detail, key),
        PanelId::TemplateRaw => text_key(&mut ui.text.template_raw, key),
        PanelId::TemplateValidation => text_key(&mut ui.text.template_validation, key),
        PanelId::PatchPreview => text_key(&mut ui.text.patch_preview, key),
        PanelId::DiagnosticDetail => text_key(&mut ui.text.diagnostic_detail, key),
        PanelId::GitSummary => text_key(&mut ui.text.git_summary, key),
        PanelId::GitDiff => text_key(&mut ui.text.git_diff, key),
        PanelId::Settings => text_key(&mut ui.text.settings, key),
        PanelId::Help | PanelId::Confirm | PanelId::Palette | PanelId::Inspect => {}
        PanelId::DashboardHost | PanelId::DashboardMetrics => {}
    }
}

fn list_key<F>(app: &mut App, key: KeyEvent, len: usize, move_fn: F)
where
    F: Fn(&mut App, isize),
{
    if len == 0 {
        return;
    }
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => move_fn(app, -1),
        KeyCode::Down | KeyCode::Char('j') => move_fn(app, 1),
        KeyCode::PageUp => move_fn(app, -10),
        KeyCode::PageDown => move_fn(app, 10),
        KeyCode::Home => move_fn(app, isize::MIN / 4),
        KeyCode::End => move_fn(app, isize::MAX / 4),
        _ => {}
    }
}

fn text_key(state: &mut ScrollState, key: KeyEvent) {
    let total = state.total;
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => state.scroll(-1),
        KeyCode::Down | KeyCode::Char('j') => state.scroll(1),
        KeyCode::PageUp => state.page(-1, total),
        KeyCode::PageDown => state.page(1, total),
        KeyCode::Home => state.home(),
        KeyCode::End => state.end(total),
        _ => {}
    }
}

fn key_delta(key: KeyEvent) -> isize {
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => -1,
        KeyCode::Down | KeyCode::Char('j') => 1,
        KeyCode::PageUp => -10,
        KeyCode::PageDown => 10,
        KeyCode::Home => isize::MIN / 4,
        KeyCode::End => isize::MAX / 4,
        _ => 0,
    }
}

fn start_selected_build(app: &mut App) {
    let Some(name) = app.selected_package().map(|item| item.name) else {
        app.notify(
            NoticeLevel::Warning,
            "no package selected; open the Packages screen first",
        );
        return;
    };
    let op = app.selected_op();
    if op == BuildOp::Clean {
        app.confirm(
            "Clean package build directory?",
            format!("xbps-src clean {name} removes build artifacts."),
            Action::CleanBuild(name),
        );
    } else if let Err(error) = app.start_build(&name, op) {
        app.notify(NoticeLevel::Error, error.to_string());
    }
}

fn edit_selected(app: &mut App) -> KeyOutcome {
    if matches!(
        app.screen,
        Screen::Template | Screen::Packages | Screen::Patches
    ) {
        match app.selected_template_for_edit() {
            Ok(path) => KeyOutcome::Edit(path),
            Err(error) => {
                app.notify(NoticeLevel::Error, error.to_string());
                KeyOutcome::Continue
            }
        }
    } else {
        KeyOutcome::Continue
    }
}

fn run_command(app: &mut App, command: &str) -> KeyOutcome {
    let output = app.execute_command(command);
    notify_command(app, output);
    KeyOutcome::Continue
}

fn notify_command(app: &mut App, output: crate::error::Result<String>) {
    match output {
        Ok(message) => {
            if !message.is_empty() {
                app.notify(NoticeLevel::Info, message);
            }
        }
        Err(error) => app.notify(NoticeLevel::Error, error.to_string()),
    }
}

fn char_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

// ---- mouse ---------------------------------------------------------------

pub fn handle_mouse(app: &mut App, ui: &mut UiState, mouse: MouseEvent) {
    if app.inspect.is_some() {
        match mouse.kind {
            MouseEventKind::ScrollUp => ui.inspect.scroll(-3),
            MouseEventKind::ScrollDown => ui.inspect.scroll(3),
            _ => {}
        }
        return;
    }
    if app.wizard.open {
        match mouse.kind {
            MouseEventKind::ScrollUp => ui.wizard.scroll(-3),
            MouseEventKind::ScrollDown => ui.wizard.scroll(3),
            _ => {}
        }
        return;
    }
    if app.editor.is_some() {
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if let Some(session) = app.editor.as_mut() {
                    session.buffer.move_page(-1, 3);
                }
            }
            MouseEventKind::ScrollDown => {
                if let Some(session) = app.editor.as_mut() {
                    session.buffer.move_page(1, 3);
                }
            }
            _ => {}
        }
        return;
    }
    match mouse.kind {
        MouseEventKind::ScrollUp => {
            let id = ui
                .mouse
                .hit(mouse.column, mouse.row)
                .unwrap_or_else(|| HitId::Panel(ui.focus.focused()));
            scroll_panel(app, ui, id, -3);
        }
        MouseEventKind::ScrollDown => {
            let id = ui
                .mouse
                .hit(mouse.column, mouse.row)
                .unwrap_or_else(|| HitId::Panel(ui.focus.focused()));
            scroll_panel(app, ui, id, 3);
        }
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some(id) = ui.mouse.hit(mouse.column, mouse.row) {
                activate_hit(app, ui, id);
            }
        }
        MouseEventKind::Moved => {
            ui.mouse.hover = ui.mouse.hit(mouse.column, mouse.row);
        }
        _ => {}
    }
}

fn scroll_panel(app: &mut App, ui: &mut UiState, id: HitId, delta: isize) {
    match id {
        HitId::Panel(panel) => scroll_panel_id(app, ui, panel, delta),
        HitId::ListItem { panel, .. } => scroll_panel_id(app, ui, panel, delta),
        HitId::PaletteItem(_) => scroll_panel_id(app, ui, PanelId::Palette, delta),
        HitId::Button(_) | HitId::Screen(_) => {}
    }
}

fn scroll_panel_id(app: &mut App, ui: &mut UiState, panel: PanelId, delta: isize) {
    match panel {
        PanelId::Sidebar => app.move_screen(delta.signum()),
        PanelId::PackageList => app.move_package(delta),
        PanelId::WorkspaceList => app.move_workspace(delta),
        PanelId::PatchList => app.move_patch(delta),
        PanelId::BuildPhases => app.move_op(delta),
        PanelId::BuildHistory => app.move_build(delta),
        PanelId::DiagnosticList => app.move_finding(delta),
        PanelId::GitChanges => app.move_git(delta),
        PanelId::TemplateVars => {
            let len = app
                .template
                .as_ref()
                .map(|info| info.vars.len())
                .unwrap_or(0);
            ui.lists.template_vars.scroll(delta, len, false);
        }
        PanelId::DependencyList => {
            let len = app.dependencies.len();
            ui.lists.dependencies.scroll(delta, len, false);
        }
        PanelId::BuildOutputs => {
            let len = app.outputs.len();
            ui.lists.outputs.scroll(delta, len, false);
        }
        PanelId::DashboardTools => {
            let len = app.tools.len();
            ui.lists.tools.scroll(delta, len, false);
        }
        PanelId::DashboardActivity => {
            let len = app.builds.len().min(20);
            ui.lists.activity.scroll(delta, len, false);
        }
        PanelId::BuildLog => ui.build_log.scroll(delta),
        PanelId::WorkspaceDetail => ui.text.workspace_detail.scroll(delta),
        PanelId::PackageDetail => ui.text.package_detail.scroll(delta),
        PanelId::TemplateRaw => ui.text.template_raw.scroll(delta),
        PanelId::TemplateValidation => ui.text.template_validation.scroll(delta),
        PanelId::PatchPreview => ui.text.patch_preview.scroll(delta),
        PanelId::DiagnosticDetail => ui.text.diagnostic_detail.scroll(delta),
        PanelId::GitSummary => ui.text.git_summary.scroll(delta),
        PanelId::GitDiff => ui.text.git_diff.scroll(delta),
        PanelId::Settings => ui.text.settings.scroll(delta),
        PanelId::Help => ui.help.scroll(delta),
        PanelId::Inspect => ui.inspect.scroll(delta),
        PanelId::Palette => {
            let len = palette_matches(&ui.palette.query).len();
            if len > 0 {
                let next = ui.palette.selected as isize + delta;
                ui.palette.selected = next.clamp(0, len as isize - 1) as usize;
            }
        }
        PanelId::Confirm | PanelId::DashboardHost | PanelId::DashboardMetrics => {}
    }
}

fn activate_hit(app: &mut App, ui: &mut UiState, id: HitId) {
    match id {
        HitId::Screen(screen) => app.select_screen(screen),
        HitId::Panel(panel) => ui.focus.focus(panel),
        HitId::ListItem { panel, index } => {
            ui.focus.focus(panel);
            match panel {
                PanelId::PackageList => app.select_package(index),
                PanelId::WorkspaceList => app.select_workspace(index),
                PanelId::PatchList => app.select_patch(index),
                PanelId::BuildPhases => app.select_op(index),
                PanelId::BuildHistory => app.select_build(index),
                PanelId::DiagnosticList => app.select_finding(index),
                PanelId::GitChanges => app.select_git(index),
                PanelId::TemplateVars
                | PanelId::DependencyList
                | PanelId::BuildOutputs
                | PanelId::DashboardTools
                | PanelId::DashboardActivity => {
                    let slot = match panel {
                        PanelId::TemplateVars => &mut ui.lists.template_vars,
                        PanelId::DependencyList => &mut ui.lists.dependencies,
                        PanelId::BuildOutputs => &mut ui.lists.outputs,
                        PanelId::DashboardTools => &mut ui.lists.tools,
                        _ => &mut ui.lists.activity,
                    };
                    let half = slot.viewport.saturating_sub(1) / 2;
                    *slot.state.offset_mut() = index.saturating_sub(half);
                }
                _ => {}
            }
        }
        HitId::Button(button) => {
            button_action(app, ui, button);
        }
        HitId::PaletteItem(index) => {
            ui.palette.selected = index;
            let matches = palette_matches(&ui.palette.query);
            if let Some(command_index) = matches.get(index).copied() {
                let command = PALETTE_COMMANDS[command_index].1;
                ui.palette.close();
                match app.execute_command(command) {
                    Ok(message) if !message.is_empty() => app.notify(NoticeLevel::Info, message),
                    Ok(_) => {}
                    Err(error) => app.notify(NoticeLevel::Error, error.to_string()),
                }
            }
        }
    }
}

fn button_action(app: &mut App, ui: &mut UiState, button: ButtonId) {
    match button {
        ButtonId::Build => start_selected_build(app),
        ButtonId::CancelBuild => {
            if let Err(error) = app.cancel_active_build() {
                app.notify(NoticeLevel::Error, error.to_string());
            } else {
                app.notify(NoticeLevel::Warning, "build termination requested");
            }
        }
        ButtonId::Refresh => {
            app.refresh_all();
            app.notify(NoticeLevel::Info, "workspace data refreshed");
        }
        ButtonId::ClearLog => {
            app.clear_build_logs();
            ui.build_log.clear();
            ui.build_log.resume_follow();
        }
        ButtonId::EditTemplate => {
            let outcome = edit_selected(app);
            if let KeyOutcome::Edit(path) = outcome {
                app.edit_request = Some(path);
            }
        }
        ButtonId::ValidateTemplate => {
            run_command(app, "template validate");
        }
        ButtonId::ApplyPatch => confirm_patch(app, false),
        ButtonId::RevertPatch => confirm_patch(app, true),
        ButtonId::GitStatus => {
            run_command(app, "git status");
        }
        ButtonId::GitDiff => {
            run_command(app, "git diff");
        }
        ButtonId::StageSelected => {
            let Some(change) = app.git.changes.get(app.git_index).cloned() else {
                app.notify(NoticeLevel::Warning, "no file selected");
                return;
            };
            let Some(ws) = app.active_workspace().cloned() else {
                app.notify(NoticeLevel::Error, "no active workspace");
                return;
            };
            match crate::git::stage(&ws.path, &change.path) {
                Ok(()) => {
                    app.refresh_all();
                    app.notify(NoticeLevel::Success, format!("staged {}", change.path));
                }
                Err(error) => app.notify(NoticeLevel::Error, error.to_string()),
            }
        }
        ButtonId::ToggleTheme => {
            if let Err(error) = app.toggle_theme() {
                app.notify(NoticeLevel::Error, error.to_string());
            }
        }
        ButtonId::CheckUpdates => {
            if let Err(error) = app.request_update_check(None) {
                app.notify(NoticeLevel::Error, error.to_string());
            } else {
                app.notify(NoticeLevel::Info, "checking upstream for updates...");
            }
        }
        ButtonId::OpenGithub => {
            if let Err(error) = app.open_github() {
                app.notify(NoticeLevel::Error, error.to_string());
            }
        }
    }
}

fn confirm_patch(app: &mut App, reverse: bool) {
    let Some(patch) = app.patches.get(app.patch_index).cloned() else {
        app.notify(NoticeLevel::Warning, "no patch selected");
        return;
    };
    app.confirm(
        if reverse {
            "Revert patch?"
        } else {
            "Apply patch?"
        },
        "Backups of affected files will be created before modification.",
        Action::ApplyPatch { patch, reverse },
    );
}

pub fn palette_matches(query: &str) -> Vec<usize> {
    let query = query.trim().to_ascii_lowercase();
    PALETTE_COMMANDS
        .iter()
        .enumerate()
        .filter(|(_, (label, command))| {
            query.is_empty()
                || label.to_ascii_lowercase().contains(&query)
                || command.to_ascii_lowercase().contains(&query)
        })
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn palette_filters_labels_and_commands() {
        let matches = palette_matches("build");
        assert!(matches
            .iter()
            .any(|index| PALETTE_COMMANDS[*index].1 == "build pkg"));
        assert!(palette_matches("zzzz").is_empty());
    }

    #[test]
    fn tab_moves_focus_without_changing_screen() {
        let mut app = App::test_new();
        let mut ui = UiState::new(app.screen);
        let before = app.screen;
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Tab));
        assert_eq!(app.screen, before);
        assert_ne!(ui.focus.focused(), PanelId::Sidebar);
    }

    #[test]
    fn number_keys_switch_screen() {
        let mut app = App::test_new();
        let mut ui = UiState::new(app.screen);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char('7')));
        assert_eq!(app.screen, Screen::BuildCenter);
    }

    #[test]
    fn mouse_wheel_targets_panel_under_cursor() {
        let mut app = App::test_new();
        let mut ui = UiState::new(app.screen);
        ui.mouse.push(
            ratatui::layout::Rect::new(0, 0, 20, 10),
            HitId::Panel(PanelId::BuildLog),
        );
        ui.build_log.viewport = 3;
        let lines: Vec<String> = (0..20).map(|i| format!("line {i}")).collect();
        app.build_logs = lines;
        ui.build_log.sync(&app.build_logs, 40, 1, 1);
        let before = ui.build_log.offset;
        let mouse = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        handle_mouse(&mut app, &mut ui, mouse);
        assert!(ui.build_log.offset < before);
    }

    #[test]
    fn mouse_wheel_moves_palette_selection() {
        let mut app = App::test_new();
        let mut ui = UiState::new(app.screen);
        ui.palette.open();
        ui.mouse.push(
            ratatui::layout::Rect::new(0, 0, 20, 10),
            HitId::Panel(PanelId::Palette),
        );
        let mouse = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        handle_mouse(&mut app, &mut ui, mouse);
        assert_eq!(ui.palette.selected, 3);
    }

    #[test]
    fn ctrl_c_quits_from_palette() {
        let mut app = App::test_new();
        let mut ui = UiState::new(app.screen);
        ui.palette.open();
        let _ = handle_key(
            &mut app,
            &mut ui,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        );
        assert!(!app.running);
    }

    #[test]
    fn mouse_click_selects_list_entry() {
        let mut app = App::test_new();
        app.packages = vec![
            crate::models::PackageEntry {
                name: "a".into(),
                version: Some("1".into()),
                description: None,
                build_style: None,
                path: "srcpkgs/a".into(),
            },
            crate::models::PackageEntry {
                name: "b".into(),
                version: Some("1".into()),
                description: None,
                build_style: None,
                path: "srcpkgs/b".into(),
            },
        ];
        let mut ui = UiState::new(Screen::Packages);
        ui.mouse.push(
            ratatui::layout::Rect::new(0, 0, 20, 2),
            HitId::ListItem {
                panel: PanelId::PackageList,
                index: 1,
            },
        );
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: 1,
            modifiers: KeyModifiers::NONE,
        };
        handle_mouse(&mut app, &mut ui, mouse);
        assert_eq!(app.package_index, 1);
        assert!(ui.focus.is_focused(PanelId::PackageList));
    }

    #[test]
    fn command_input_supports_cursor_editing() {
        let mut app = App::test_new();
        let mut ui = UiState::new(app.screen);
        app.command_mode = true;
        app.command = ":jobs".into();
        ui.begin_command(&app.command);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char(' ')));
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char('4')));
        assert_eq!(app.command, ":jobs 4");
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Backspace));
        assert_eq!(app.command, ":jobs ");
    }

    #[test]
    fn f1_opens_and_closes_help() {
        let mut app = App::test_new();
        let mut ui = UiState::new(app.screen);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::F(1)));
        assert!(app.help);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::F(1)));
        assert!(!app.help);
    }

    #[test]
    fn palette_exposes_version_two_actions() {
        for command in [
            "theme toggle",
            "confirm",
            "check-installed",
            "git fetch",
            "git push",
            "patch from-git",
        ] {
            assert!(
                PALETTE_COMMANDS
                    .iter()
                    .any(|(_, candidate)| *candidate == command),
                "palette missing {command}"
            );
        }
    }
}
