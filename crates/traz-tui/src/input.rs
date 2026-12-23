use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::cmp::min;
use std::collections::HashSet;

use traz_db::RewindScope;

use crate::app::{App, AppMode, CompressDialog, ConfirmAction, MAX_COMPRESS_NOTE};
use crate::notes;

/// The character that `key` types, if it types one. With Ctrl or Alt a key is
/// a shortcut, but with both it is text: that is how Windows reports AltGr,
/// which types "@" and "{" on many keyboards.
pub(crate) fn typed_char(key: &KeyEvent) -> Option<char> {
    let KeyCode::Char(c) = key.code else {
        return None;
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    (ctrl == alt).then_some(c)
}

/// Where a terminal does not mark pasted text, this many keys without a pause
/// are taken for it. Nobody types that fast.
pub(crate) const PASTED_KEYS: usize = 4;

/// Said when something is pasted where nothing can be typed. It also tells
/// somebody who typed that fast why nothing happened.
pub(crate) const PASTE_IGNORED: &str = "Pasted text is ignored here";

/// The text that `key` adds when it is part of pasted text.
pub(crate) fn pasted_char(key: &KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Enter => Some('\n'),
        KeyCode::Tab => Some('\t'),
        _ => typed_char(key),
    }
}

/// Whether `event` is a key that types text, or its release.
pub(crate) fn is_text_key(event: &Event) -> bool {
    matches!(event, Event::Key(key) if pasted_char(key).is_some())
}

/// The events in which something is typed, without those in which a key is only
/// let go. `keys_down` holds the characters whose keys are down.
///
/// Windows reports a character that is on no key, such as a pasted "…" or an
/// Alt code, by a release alone. So a release is taken for typed text if no key
/// is down that it could belong to.
///
/// It can also be the end of a shortcut whose start went somewhere else: the
/// Ctrl+V that the terminal pastes for, or the one that led to this window. So
/// it does not count if Ctrl or Alt is down, if the character does have a key,
/// or, for an ASCII one, if it comes alone.
fn typed_events(events: Vec<Event>, keys_down: &mut Vec<char>) -> Vec<Event> {
    let pressed = events.iter().filter_map(|event| match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
            KeyCode::Char(c) => Some(c),
            _ => None,
        },
        _ => None,
    });
    let pressed: HashSet<char> = pressed.collect();
    // Where one Latin letter or digit has a key, they all do.
    let has_latin_keys = pressed.iter().any(char::is_ascii_alphanumeric);
    let typed = events.into_iter().filter_map(|event| {
        let Event::Key(key) = event else {
            return Some(event);
        };
        let released = key.kind == KeyEventKind::Release;
        let KeyCode::Char(c) = key.code else {
            return (!released).then_some(event);
        };
        let down = keys_down.iter().position(|k| *k == c);
        if !released {
            // The release of an emoji is not reported.
            if down.is_none() && c.len_utf16() == 1 {
                keys_down.push(c);
            }
            return Some(event);
        }
        if let Some(down) = down {
            keys_down.remove(down);
            return None;
        }
        // With Shift let go first, "!" is released as "1".
        if keys_down.pop().is_some() {
            return None;
        }
        let has_a_key = pressed.contains(&c) || (has_latin_keys && c.is_ascii_alphanumeric());
        let alone = c.is_ascii() && pressed.is_empty();
        let typed = typed_char(&key).is_some() && !has_a_key && !alone;
        typed.then(|| Event::Key(KeyCode::Char(c).into()))
    });
    typed.collect()
}

/// Handle everything that arrived since the screen was drawn last. Returns
/// whether to quit.
///
/// `windows` is for what is special there. Pasted text is not marked, there is
/// a key for every character: such bursts are turned back into pasted text, so
/// that a pasted line break does not continue a list, and a pasted "uy" is no
/// command that deletes something. And see [`typed_events`].
pub async fn handle_events(
    app: &mut App,
    mut events: Vec<Event>,
    windows: bool,
) -> anyhow::Result<bool> {
    if windows {
        events = typed_events(events, &mut app.keys_down);
    }
    let mut events = events
        .into_iter()
        .filter(|e| !matches!(e, Event::Key(key) if key.kind == KeyEventKind::Release))
        .peekable();
    while let Some(event) = events.next() {
        match event {
            Event::Paste(text) => handle_paste(app, &text).await,
            Event::Key(key) => {
                let mut burst = vec![key];
                while let Some(Event::Key(next)) = events.next_if(|next| {
                    windows
                        && pasted_char(&key).is_some()
                        && matches!(next, Event::Key(next) if pasted_char(next).is_some())
                }) {
                    burst.push(next);
                }
                // The same key over and over is one that is held down.
                let held = burst.iter().all(|k| k.code == key.code);
                if burst.len() >= PASTED_KEYS && !held {
                    let text: String = burst.iter().filter_map(pasted_char).collect();
                    handle_paste(app, &text).await;
                    continue;
                }
                for key in burst {
                    if handle_input(app, key).await? {
                        return Ok(true);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(false)
}

/// "branch 'x'", or "events outside git" when there is no branch.
pub(crate) fn branch_label(branch: Option<&str>) -> String {
    match branch {
        Some(branch) => format!("branch '{branch}'"),
        None => "events outside git".to_string(),
    }
}

/// Ask to rewind the current branch to `anchor`. Opens the confirmation
/// dialog only if the branch is known and `anchor` is on it; otherwise shows
/// why in the status line and changes nothing.
async fn request_rewind(app: &mut App, anchor: i64, return_to: AppMode) {
    let branch = match (app.branch_probe)() {
        Ok(branch) => branch,
        Err(e) => {
            app.set_status(&format!("✗ {e}"));
            return;
        }
    };
    match app
        .db
        .preview_rewind(anchor, RewindScope::Branch(branch.as_deref()))
        .await
    {
        Ok(preview) => {
            app.previous_mode = Some(return_to);
            app.mode = AppMode::Confirm(ConfirmAction::Rewind(preview));
        }
        Err(e) => app.set_status(&format!("✗ {e}")),
    }
}

/// Perform a confirmed rewind. Returns `true` if the dialog should stay open:
/// memory changed since the preview, so nothing was deleted and the dialog now
/// shows a fresh preview to confirm again.
async fn confirm_rewind(app: &mut App, preview: &traz_db::RewindPreview) -> bool {
    let label = branch_label(match preview.scope() {
        RewindScope::Branch(branch) => branch,
        RewindScope::AllBranches => None,
    });
    match app.db.rewind_previewed(preview).await {
        Ok(outcome) => {
            app.set_status(&format!(
                "✓ Rewound {} — {} events removed",
                label, outcome.deleted_events
            ));
            false
        }
        Err(e)
            if matches!(
                e.downcast_ref::<traz_db::RewindError>(),
                Some(traz_db::RewindError::SelectionChanged { .. })
            ) =>
        {
            match app
                .db
                .preview_rewind(preview.anchor_id(), preview.scope())
                .await
            {
                Ok(fresh) => {
                    app.set_status(&format!(
                        "✗ Memory changed while you were confirming; nothing was deleted. \
                         Review: {} events now. Press y again to rewind",
                        fresh.event_count()
                    ));
                    app.mode = AppMode::Confirm(ConfirmAction::Rewind(fresh));
                    true
                }
                Err(e) => {
                    app.set_status(&format!("✗ {e}"));
                    false
                }
            }
        }
        Err(e) => {
            app.set_status(&format!("✗ {e}"));
            false
        }
    }
}

/// Open (or refresh) the compress dialog for events older than `days`,
/// keeping the note typed so far.
async fn request_compress(app: &mut App, days: u32, note: String, return_to: AppMode) {
    match app.db.preview_compress(days).await {
        Ok(preview) => {
            if !matches!(app.mode, AppMode::Confirm(_)) {
                app.previous_mode = Some(return_to);
            }
            app.mode = AppMode::Confirm(ConfirmAction::Compress(CompressDialog {
                preview,
                note,
                editing_note: false,
            }));
        }
        Err(e) => app.set_status(&format!("✗ {e}")),
    }
}

/// Append `text` to a compress note, as one line and within
/// [`MAX_COMPRESS_NOTE`] characters.
fn push_note(note: &mut String, text: &str) {
    for c in text.chars() {
        if note.chars().count() >= MAX_COMPRESS_NOTE {
            break;
        }
        // Line breaks (a pasted paragraph) become spaces; other control
        // characters are dropped.
        match c {
            '\n' | '\r' | '\t' => {
                if !note.ends_with(' ') && !note.is_empty() {
                    note.push(' ');
                }
            }
            c if c.is_control() => {}
            c => note.push(c),
        }
    }
}

/// Pasted text (terminals with bracketed paste deliver it in one piece). It
/// goes where typing goes: into a note, a search or the compress summary.
/// Elsewhere a paste is ignored, which is said, rather than being read as a
/// burst of commands.
pub async fn handle_paste(app: &mut App, text: &str) {
    match &mut app.mode {
        AppMode::Confirm(ConfirmAction::Compress(dialog)) if dialog.editing_note => {
            push_note(&mut dialog.note, text);
        }
        AppMode::Search => {
            push_note(&mut app.search_query, text);
            app.filter_events().await;
        }
        AppMode::Notes => notes::paste(app, text),
        _ => app.set_status(PASTE_IGNORED),
    }
}

/// Keys in the compress dialog. While the note is being edited, typing goes
/// into it (so `y` and `n` are letters, not answers), and only Esc finishes
/// it: where a terminal sends a paste as keystrokes, a pasted newline arrives
/// as Enter, and treating that as "done" would let the rest of the paste
/// (say "yes") confirm the compress.
async fn handle_compress_key(
    app: &mut App,
    key: KeyEvent,
    mut dialog: CompressDialog,
) -> anyhow::Result<()> {
    if dialog.editing_note {
        match key.code {
            KeyCode::Esc => dialog.editing_note = false,
            KeyCode::Enter => push_note(&mut dialog.note, "\n"),
            KeyCode::Backspace => {
                dialog.note.pop();
            }
            _ => {
                if let Some(c) = typed_char(&key) {
                    push_note(&mut dialog.note, &c.to_string());
                }
            }
        }
        app.mode = AppMode::Confirm(ConfirmAction::Compress(dialog));
        return Ok(());
    }

    match key.code {
        KeyCode::Char('y') | KeyCode::Char('Y') => {
            if confirm_compress(app, &dialog).await {
                // Memory changed: the dialog shows the fresh preview.
                app.reload_events().await?;
                return Ok(());
            }
            app.reload_events().await?;
            app.mode = AppMode::List;
        }
        KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
            app.mode = app.previous_mode.clone().unwrap_or(AppMode::List);
        }
        // With nothing to compress there is no summary to write.
        KeyCode::Char('e') if dialog.preview.event_count() > 0 => {
            dialog.editing_note = true;
            app.mode = AppMode::Confirm(ConfirmAction::Compress(dialog));
        }
        KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('-') => {
            let days = dialog.stepped_age(-1);
            request_compress(app, days, dialog.note, AppMode::List).await;
        }
        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('+') => {
            let days = dialog.stepped_age(1);
            request_compress(app, days, dialog.note, AppMode::List).await;
        }
        _ => {}
    }
    Ok(())
}

/// Perform a confirmed compress. Returns `true` if the dialog should stay
/// open because memory changed and it now shows a fresh preview.
async fn confirm_compress(app: &mut App, dialog: &CompressDialog) -> bool {
    let days = dialog.preview.older_than_days();
    if dialog.preview.event_count() == 0 {
        app.set_status(&format!(
            "No events are older than {days} days; nothing was changed"
        ));
        return false;
    }
    match app
        .db
        .compress_previewed(&dialog.preview, Some(&dialog.note))
        .await
    {
        Ok(outcome) => {
            app.set_status(&format!(
                "✓ Compressed {} events older than {days} days into epoch #{}",
                outcome.compressed_events,
                outcome.epoch_event_id.unwrap_or_default()
            ));
            false
        }
        Err(e)
            if matches!(
                e.downcast_ref::<traz_db::CompressError>(),
                Some(traz_db::CompressError::SelectionChanged { .. })
            ) =>
        {
            match app.db.preview_compress(days).await {
                Ok(preview) => {
                    app.set_status(&format!(
                        "✗ Memory changed while you were confirming; nothing was compressed. \
                         Review: {} events now. Press y again to compress",
                        preview.event_count()
                    ));
                    app.mode = AppMode::Confirm(ConfirmAction::Compress(CompressDialog {
                        preview,
                        note: dialog.note.clone(),
                        editing_note: false,
                    }));
                    true
                }
                Err(e) => {
                    app.set_status(&format!("✗ {e}"));
                    false
                }
            }
        }
        Err(e) => {
            app.set_status(&format!("✗ {e}"));
            false
        }
    }
}

/// Rows PgUp/PgDn move in the list.
const LIST_PAGE: usize = 10;

/// Move the selection `by` events down. Moving past the last loaded event
/// loads the next page of older ones, so the whole history can be reached.
async fn move_down(app: &mut App, by: usize) -> anyhow::Result<()> {
    if app.events.is_empty() {
        return Ok(());
    }
    let target = app.selected + by;
    if target >= app.events.len() && app.search_query.is_empty() && app.remaining() > 0 {
        app.load_more().await?;
    }
    app.selected = min(target, app.events.len() - 1);
    Ok(())
}

/// Process terminal keyboard input. Returns `Ok(true)` if the application should exit.
pub async fn handle_input(app: &mut App, key: KeyEvent) -> anyhow::Result<bool> {
    // The key list covers the screen: keys close it and do nothing else.
    if app.show_help {
        if matches!(
            key.code,
            KeyCode::Char('?') | KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter
        ) {
            app.show_help = false;
        }
        return Ok(false);
    }
    if key.code == KeyCode::Char('?')
        && match app.mode {
            AppMode::List | AppMode::Detail(_) | AppMode::Diff(_) => true,
            AppMode::Notes => !notes::is_typing(app),
            _ => false,
        }
    {
        app.show_help = true;
        return Ok(false);
    }

    match &app.mode {
        AppMode::List => match key.code {
            KeyCode::Char('q') => return Ok(true),
            KeyCode::Esc if !app.search_query.is_empty() => {
                app.search_query.clear();
                app.filter_events().await;
            }
            KeyCode::Esc => return Ok(app.leave_page()),
            KeyCode::Char('n') | KeyCode::Tab | KeyCode::BackTab => notes::open(app).await,
            KeyCode::Up | KeyCode::Char('k') => {
                app.selected = app.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => move_down(app, 1).await?,
            KeyCode::PageDown => move_down(app, LIST_PAGE).await?,
            KeyCode::PageUp => app.selected = app.selected.saturating_sub(LIST_PAGE),
            KeyCode::Char('g') | KeyCode::Home => app.selected = 0,
            KeyCode::Char('G') | KeyCode::End => {
                app.selected = app.events.len().saturating_sub(1);
            }
            KeyCode::Enter => {
                if !app.events.is_empty()
                    && let Some(id) = app.events[app.selected].id
                {
                    app.scroll_offset = 0;
                    app.mode = AppMode::Detail(id);
                }
            }
            KeyCode::Char('d') => {
                if !app.events.is_empty()
                    && let Some(id) = app.events[app.selected].id
                {
                    app.scroll_offset = 0;
                    app.mode = AppMode::Diff(id);
                }
            }
            KeyCode::Char('u') => {
                if !app.events.is_empty()
                    && let Some(id) = app.events[app.selected].id
                {
                    app.previous_mode = Some(AppMode::List);
                    app.mode = AppMode::Confirm(ConfirmAction::Undo(id));
                }
            }
            KeyCode::Char('r') => {
                if !app.events.is_empty()
                    && let Some(id) = app.events[app.selected].id
                {
                    request_rewind(app, id, AppMode::List).await;
                }
            }
            KeyCode::Char('c') => {
                request_compress(
                    app,
                    traz_db::DEFAULT_COMPRESS_DAYS,
                    String::new(),
                    AppMode::List,
                )
                .await;
            }
            KeyCode::Char('/') => {
                app.mode = AppMode::Search;
                app.search_query.clear();
                app.filter_events().await;
            }
            KeyCode::Char('s') | KeyCode::Char(',') => {
                app.previous_mode = Some(AppMode::List);
                app.mode = AppMode::Settings;
                app.selected_setting = 0;
            }
            _ => {}
        },
        AppMode::Detail(id) => {
            let current_id = *id;
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    app.scroll_offset = 0;
                    app.mode = AppMode::List;
                }
                KeyCode::Char('d') => {
                    app.scroll_offset = 0;
                    app.mode = AppMode::Diff(current_id);
                }
                KeyCode::Char('u') => {
                    app.previous_mode = Some(AppMode::Detail(current_id));
                    app.mode = AppMode::Confirm(ConfirmAction::Undo(current_id));
                }
                KeyCode::Char('r') => {
                    request_rewind(app, current_id, AppMode::Detail(current_id)).await;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    app.scroll_offset = app.scroll_offset.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    app.scroll_offset = app.scroll_offset.saturating_add(1);
                }
                KeyCode::PageUp => {
                    app.scroll_offset = app.scroll_offset.saturating_sub(10);
                }
                KeyCode::PageDown => {
                    app.scroll_offset = app.scroll_offset.saturating_add(10);
                }
                _ => {}
            }
        }
        AppMode::Diff(id) => {
            let current_id = *id;
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    app.scroll_offset = 0;
                    app.mode = AppMode::Detail(current_id);
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    app.scroll_offset = app.scroll_offset.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    app.scroll_offset = app.scroll_offset.saturating_add(1);
                }
                KeyCode::PageUp => {
                    app.scroll_offset = app.scroll_offset.saturating_sub(10);
                }
                KeyCode::PageDown => {
                    app.scroll_offset = app.scroll_offset.saturating_add(10);
                }
                _ => {}
            }
        }
        AppMode::Search => match key.code {
            KeyCode::Esc => {
                app.search_query.clear();
                app.filter_events().await;
                app.mode = AppMode::List;
            }
            KeyCode::Enter => {
                app.mode = AppMode::List;
            }
            KeyCode::Backspace => {
                app.search_query.pop();
                app.filter_events().await;
            }
            KeyCode::Char(c) => {
                app.search_query.push(c);
                app.filter_events().await;
            }
            _ => {}
        },
        AppMode::Confirm(ConfirmAction::Compress(dialog)) => {
            let dialog = dialog.clone();
            handle_compress_key(app, key, dialog).await?;
        }
        AppMode::Confirm(action) => match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                match action {
                    ConfirmAction::Undo(id) => match app.db.delete_event(*id).await {
                        Ok(true) => {
                            app.set_status("✓ Event deleted");
                        }
                        Ok(false) => {
                            app.set_status("✗ Event not found");
                        }
                        Err(e) => {
                            app.set_status(&format!("✗ {}", e));
                        }
                    },
                    ConfirmAction::Rewind(preview) => {
                        let preview = preview.clone();
                        if confirm_rewind(app, &preview).await {
                            // Ask again with the fresh preview.
                            app.reload_events().await?;
                            return Ok(false);
                        }
                    }
                    ConfirmAction::PurgeNote { id, .. } => {
                        let id = *id;
                        app.mode = AppMode::Notes;
                        notes::purge(app, id).await;
                        return Ok(false);
                    }
                    // Handled by `handle_compress_key`.
                    ConfirmAction::Compress(_) => {}
                }
                app.reload_events().await?;
                app.mode = AppMode::List;
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                // Return to the previous mode
                app.mode = app.previous_mode.clone().unwrap_or(AppMode::List);
            }
            _ => {}
        },
        AppMode::Settings => match key.code {
            KeyCode::Esc | KeyCode::Char('s') | KeyCode::Char('q') => {
                app.mode = app.previous_mode.clone().unwrap_or(AppMode::List);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                app.selected_setting = app.selected_setting.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                app.selected_setting = std::cmp::min(app.selected_setting + 1, 2);
            }
            KeyCode::Char(' ') | KeyCode::Enter => {
                match app.selected_setting {
                    0 => {
                        match app.theme_option {
                            crate::app::ThemeOption::Dark => {
                                app.theme_option = crate::app::ThemeOption::Light;
                                app.is_dark_mode = false;
                                app.set_status("✓ Switched theme to Catppuccin Light");
                            }
                            crate::app::ThemeOption::Light => {
                                app.theme_option = crate::app::ThemeOption::Custom;
                                app.is_dark_mode = true;

                                // Proactively write a custom theme template if it does not exist!
                                if !app.custom_theme_path.exists() {
                                    let template = serde_json::json!({
                                        "bg_dark": "#1a1b26",
                                        "panel_bg": "#1f2335",
                                        "sel_bg": "#33467c",
                                        "text_muted": "#565f89",
                                        "text_main": "#c0caf5",
                                        "blue": "#7aa2f7",
                                        "green": "#9ece6a",
                                        "pink": "#bb9af3",
                                        "yellow": "#e0af68",
                                        "red": "#f7768e"
                                    });
                                    if let Ok(pretty) = serde_json::to_string_pretty(&template) {
                                        let _ = std::fs::write(&app.custom_theme_path, pretty);
                                    }
                                }

                                app.set_status("✓ Switched theme to Custom (theme.json)");
                            }
                            crate::app::ThemeOption::Custom => {
                                app.theme_option = crate::app::ThemeOption::Dark;
                                app.is_dark_mode = true;
                                app.set_status("✓ Switched theme to Catppuccin Dark");
                            }
                        }
                    }
                    1 => {
                        app.show_timeline = !app.show_timeline;
                        let status = if app.show_timeline {
                            "Timeline tree enabled"
                        } else {
                            "Timeline tree disabled"
                        };
                        app.set_status(&format!("✓ {}", status));
                    }
                    2 => {
                        app.show_gutters = !app.show_gutters;
                        let status = if app.show_gutters {
                            "Line gutters enabled"
                        } else {
                            "Line gutters disabled"
                        };
                        app.set_status(&format!("✓ {}", status));
                    }
                    _ => {}
                }
            }
            _ => {}
        },
        AppMode::Notes => return notes::handle_key(app, key).await,
    }

    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, AppMode};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::fs;
    use std::time::SystemTime;
    use traz_db::Db;

    async fn setup_test_app(test_name: &str) -> (App, std::path::PathBuf) {
        let ts = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique_dir =
            std::env::temp_dir().join(format!("traz_tui_input_test_{}_{}", test_name, ts));
        let _ = fs::create_dir_all(&unique_dir);
        let db_path = unique_dir.join("traz.db");
        let db = Db::open(&db_path).await.unwrap();

        let event1 = traz_core::Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Title 1".to_string(),
            None,
            None,
            None,
        );
        let event2 = traz_core::Event::new(
            "aider".to_string(),
            "bug_fix".to_string(),
            "Title 2".to_string(),
            None,
            None,
            None,
        );

        let app = App::new(db, vec![event1, event2], 2, unique_dir.join("theme.json"));
        (app, unique_dir)
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    #[tokio::test]
    async fn test_handle_input_exit() {
        let (mut app, test_dir) = setup_test_app("exit").await;

        // Esc or 'q' in List mode should exit
        assert!(
            handle_input(&mut app, press(KeyCode::Char('q')))
                .await
                .unwrap()
        );
        assert!(handle_input(&mut app, press(KeyCode::Esc)).await.unwrap());

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(test_dir);
    }

    #[tokio::test]
    async fn test_handle_input_navigation() {
        let (mut mut_app, test_dir) = setup_test_app("nav").await;

        // Starts at index 0
        assert_eq!(mut_app.selected, 0);

        // Press down
        handle_input(&mut mut_app, press(KeyCode::Char('j')))
            .await
            .unwrap();
        assert_eq!(mut_app.selected, 1);

        // Press down again (saturates at length - 1, which is 1)
        handle_input(&mut mut_app, press(KeyCode::Down))
            .await
            .unwrap();
        assert_eq!(mut_app.selected, 1);

        // Press up
        handle_input(&mut mut_app, press(KeyCode::Char('k')))
            .await
            .unwrap();
        assert_eq!(mut_app.selected, 0);

        // Press up again (saturates at 0)
        handle_input(&mut mut_app, press(KeyCode::Up))
            .await
            .unwrap();
        assert_eq!(mut_app.selected, 0);

        // Close the database first: Windows cannot delete an open file.
        drop(mut_app);
        let _ = fs::remove_dir_all(test_dir);
    }

    #[tokio::test]
    async fn test_handle_input_search_mode() {
        let (mut app, test_dir) = setup_test_app("search").await;

        // Press '/' to search
        handle_input(&mut app, press(KeyCode::Char('/')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::Search);
        assert_eq!(app.search_query, "");

        // Type characters
        handle_input(&mut app, press(KeyCode::Char('a')))
            .await
            .unwrap();
        assert_eq!(app.search_query, "a");

        handle_input(&mut app, press(KeyCode::Char('b')))
            .await
            .unwrap();
        assert_eq!(app.search_query, "ab");

        // Backspace
        handle_input(&mut app, press(KeyCode::Backspace))
            .await
            .unwrap();
        assert_eq!(app.search_query, "a");

        // Press Enter to confirm search query and return to list mode
        handle_input(&mut app, press(KeyCode::Enter)).await.unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(app.search_query, "a");

        // Esc clears search query and returns to list mode
        handle_input(&mut app, press(KeyCode::Char('/')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::Search);
        handle_input(&mut app, press(KeyCode::Esc)).await.unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(app.search_query, "");

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(test_dir);
    }

    #[tokio::test]
    async fn test_handle_input_settings_mode() {
        let (mut app, test_dir) = setup_test_app("settings").await;

        // Press 's' to enter settings
        handle_input(&mut app, press(KeyCode::Char('s')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::Settings);
        assert_eq!(app.selected_setting, 0);

        // Select next setting
        handle_input(&mut app, press(KeyCode::Char('j')))
            .await
            .unwrap();
        assert_eq!(app.selected_setting, 1);

        // Press Esc to exit settings
        handle_input(&mut app, press(KeyCode::Esc)).await.unwrap();
        assert_eq!(app.mode, AppMode::List);

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(test_dir);
    }

    // --- Rewind (issue #33) ---

    fn on_feature_a() -> anyhow::Result<Option<String>> {
        Ok(Some("feature-a".to_string()))
    }

    fn on_main() -> anyhow::Result<Option<String>> {
        Ok(Some("main".to_string()))
    }

    fn git_broken() -> anyhow::Result<Option<String>> {
        anyhow::bail!("Could not determine the current git branch: test; nothing was deleted")
    }

    /// An app over a real database with events on `main` and `feature-a`.
    /// Returns the app and the IDs of the `feature-a` anchor and the `main`
    /// event recorded before it.
    async fn rewind_app(test_name: &str) -> (App, std::path::PathBuf, i64, i64) {
        let (mut app, dir) = setup_test_app(test_name).await;
        let insert = |title: &str, branch: &str| {
            traz_core::Event::new(
                "cli".to_string(),
                "note".to_string(),
                title.to_string(),
                None,
                None,
                None,
            )
            .with_branch(Some(branch.to_string()))
        };
        let main_before = app
            .db
            .insert_event(&insert("main before", "main"))
            .await
            .unwrap();
        let anchor = app
            .db
            .insert_event(&insert("a anchor", "feature-a"))
            .await
            .unwrap();
        for (title, branch) in [
            ("main after", "main"),
            ("a after 1", "feature-a"),
            ("a after 2", "feature-a"),
        ] {
            app.db.insert_event(&insert(title, branch)).await.unwrap();
        }
        app.reload_events().await.unwrap();
        (app, dir, anchor, main_before)
    }

    fn select(app: &mut App, id: i64) {
        app.selected = app
            .events
            .iter()
            .position(|e| e.id == Some(id))
            .expect("event is listed");
    }

    async fn titles(app: &App) -> Vec<String> {
        let mut t: Vec<String> = app
            .db
            .get_all_events()
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.title)
            .collect();
        t.sort();
        t
    }

    #[tokio::test]
    async fn test_rewind_only_deletes_the_current_branch() {
        let (mut app, dir, anchor, _) = rewind_app("rewind_branch").await;
        app.branch_probe = on_feature_a;
        select(&mut app, anchor);

        handle_input(&mut app, press(KeyCode::Char('r')))
            .await
            .unwrap();
        let AppMode::Confirm(ConfirmAction::Rewind(preview)) = &app.mode else {
            panic!("expected the rewind dialog, got {:?}", app.mode);
        };
        assert_eq!(preview.anchor_id(), anchor);
        assert_eq!(preview.scope(), RewindScope::Branch(Some("feature-a")));
        assert_eq!(preview.event_count(), 2);

        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(
            titles(&app).await,
            ["a anchor", "main after", "main before"]
        );
        let status = app.status_message.clone().unwrap();
        assert!(
            status.contains("feature-a") && status.contains('2'),
            "{status}"
        );

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn test_rewind_from_detail_view_is_scoped_too() {
        let (mut app, dir, anchor, _) = rewind_app("rewind_detail").await;
        app.branch_probe = on_feature_a;
        app.mode = AppMode::Detail(anchor);

        handle_input(&mut app, press(KeyCode::Char('r')))
            .await
            .unwrap();
        assert_eq!(app.previous_mode, Some(AppMode::Detail(anchor)));
        // Declining returns to the detail view and deletes nothing.
        handle_input(&mut app, press(KeyCode::Char('n')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::Detail(anchor));
        assert_eq!(titles(&app).await.len(), 5);

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn test_rewind_to_an_event_on_another_branch_is_refused() {
        let (mut app, dir, _, main_before) = rewind_app("rewind_other").await;
        app.branch_probe = on_feature_a;
        select(&mut app, main_before);

        handle_input(&mut app, press(KeyCode::Char('r')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List, "no confirmation is offered");
        let status = app.status_message.clone().unwrap();
        assert!(status.contains("nothing was deleted"), "{status}");
        assert_eq!(titles(&app).await.len(), 5);

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn test_rewind_is_refused_when_git_fails() {
        let (mut app, dir, anchor, _) = rewind_app("rewind_git").await;
        app.branch_probe = git_broken;
        select(&mut app, anchor);

        handle_input(&mut app, press(KeyCode::Char('r')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert!(
            app.status_message
                .clone()
                .unwrap()
                .contains("Could not determine the current git branch")
        );
        assert_eq!(titles(&app).await.len(), 5);

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(dir);
    }

    // The branch is fixed when the dialog opens: switching branches before
    // confirming still rewinds the branch the dialog named.
    #[tokio::test]
    async fn test_rewind_uses_the_branch_shown_in_the_dialog() {
        let (mut app, dir, anchor, _) = rewind_app("rewind_switch").await;
        app.branch_probe = on_feature_a;
        select(&mut app, anchor);
        handle_input(&mut app, press(KeyCode::Char('r')))
            .await
            .unwrap();

        app.branch_probe = on_main;
        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        assert_eq!(
            titles(&app).await,
            ["a anchor", "main after", "main before"]
        );

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(dir);
    }

    // Review of #51, P1: an event written while the dialog is open is never
    // deleted unseen. Confirming deletes nothing and shows the new list.
    #[tokio::test]
    async fn test_rewind_refuses_events_written_while_confirming() {
        let (mut app, dir, anchor, _) = rewind_app("rewind_race").await;
        app.branch_probe = on_feature_a;
        select(&mut app, anchor);
        handle_input(&mut app, press(KeyCode::Char('r')))
            .await
            .unwrap();

        // Another client writes to this branch before the user presses y.
        let late = traz_core::Event::new(
            "claude-code".to_string(),
            "note".to_string(),
            "written while confirming".to_string(),
            None,
            None,
            None,
        )
        .with_branch(Some("feature-a".to_string()));
        app.db.insert_event(&late).await.unwrap();

        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        assert_eq!(titles(&app).await.len(), 6, "nothing was deleted");
        let status = app.status_message.clone().unwrap();
        assert!(status.contains("nothing was deleted"), "{status}");
        let AppMode::Confirm(ConfirmAction::Rewind(fresh)) = &app.mode else {
            panic!("expected the dialog to stay open, got {:?}", app.mode);
        };
        assert_eq!(fresh.event_count(), 3, "the new event is now listed");

        // Confirming the refreshed dialog deletes what it now shows.
        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(
            titles(&app).await,
            ["a anchor", "main after", "main before"]
        );

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn test_rewind_dialog_closes_if_the_anchor_disappears() {
        let (mut app, dir, anchor, _) = rewind_app("rewind_gone").await;
        app.branch_probe = on_feature_a;
        select(&mut app, anchor);
        handle_input(&mut app, press(KeyCode::Char('r')))
            .await
            .unwrap();

        assert!(app.db.delete_event(anchor).await.unwrap());
        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert!(app.status_message.clone().unwrap().contains("not found"));
        assert_eq!(titles(&app).await.len(), 4, "only the anchor is gone");

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(dir);
    }

    /// An app on its own database with `old` events 30 days old and one
    /// recent event, and the event list loaded.
    async fn app_with_old_events(old: usize) -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        db.config.embeddings_enabled = false;
        for i in 0..old {
            let mut event = traz_core::Event::new(
                "cli".into(),
                "bug_fix".into(),
                format!("Old fix {i}"),
                None,
                None,
                None,
            );
            event.timestamp = chrono::Utc::now() - chrono::Duration::days(30);
            db.insert_event(&event).await.unwrap();
        }
        db.insert_event(&traz_core::Event::new(
            "cli".into(),
            "note".into(),
            "Recent".into(),
            None,
            None,
            None,
        ))
        .await
        .unwrap();
        let mut app = App::new(db, vec![], 0, dir.path().join("theme.json"));
        app.reload_events().await.unwrap();
        // The folder comes first so the app (and its database) is dropped
        // before it: Windows cannot delete an open file.
        (dir, app)
    }

    fn compress_state(app: &App) -> CompressDialog {
        match &app.mode {
            AppMode::Confirm(ConfirmAction::Compress(dialog)) => dialog.clone(),
            other => panic!("not in the compress dialog: {other:?}"),
        }
    }

    async fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            handle_input(app, press(KeyCode::Char(c))).await.unwrap();
        }
    }

    /// #37 acceptance: compressing from the TUI never stores a placeholder.
    /// The epoch holds the user's note and a list of what it replaced.
    #[tokio::test]
    async fn tui_compress_stores_a_real_summary() {
        let (_dir, mut app) = app_with_old_events(2).await;
        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        let dialog = compress_state(&app);
        assert_eq!(dialog.preview.older_than_days(), 14);
        assert_eq!(dialog.preview.event_count(), 2);

        handle_input(&mut app, press(KeyCode::Char('e')))
            .await
            .unwrap();
        // While typing, y and n are letters, not answers.
        type_text(&mut app, "Login yak shaving, now done").await;
        handle_input(&mut app, press(KeyCode::Backspace))
            .await
            .unwrap();
        assert_eq!(compress_state(&app).note, "Login yak shaving, now don");
        handle_input(&mut app, press(KeyCode::Esc)).await.unwrap();
        assert!(!compress_state(&app).editing_note);

        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List);
        let events = app.db.get_all_events().await.unwrap();
        let epoch = events.iter().find(|e| e.event_type == "epoch").unwrap();
        let summary = epoch.summary.as_deref().unwrap();
        assert!(
            summary.starts_with("Login yak shaving, now don\n\nCompressed 2 event(s):"),
            "{summary}"
        );
        assert!(
            summary.contains("Old fix 0") && summary.contains("Old fix 1"),
            "{summary}"
        );
        assert!(!summary.contains("Interactive TUI compression"));
        assert_eq!(events.len(), 2, "recent event and the epoch");
        assert!(
            app.status_message
                .as_deref()
                .unwrap()
                .contains("Compressed 2 events")
        );
    }

    #[tokio::test]
    async fn tui_compress_without_a_note_stores_the_digest() {
        let (_dir, mut app) = app_with_old_events(1).await;
        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        let epoch = app
            .db
            .get_all_events()
            .await
            .unwrap()
            .into_iter()
            .find(|e| e.event_type == "epoch")
            .unwrap();
        assert!(
            epoch
                .summary
                .unwrap()
                .starts_with("Compressed 1 event(s):\n- ")
        );
    }

    #[tokio::test]
    async fn arrow_keys_change_the_age_and_the_preview() {
        let (_dir, mut app) = app_with_old_events(3).await;
        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        handle_input(&mut app, press(KeyCode::Char('e')))
            .await
            .unwrap();
        type_text(&mut app, "kept").await;
        handle_input(&mut app, press(KeyCode::Esc)).await.unwrap();

        // 14 -> 30 -> 60: the 30-day-old events are no longer old enough.
        handle_input(&mut app, press(KeyCode::Right)).await.unwrap();
        assert_eq!(compress_state(&app).preview.older_than_days(), 30);
        handle_input(&mut app, press(KeyCode::Right)).await.unwrap();
        let dialog = compress_state(&app);
        assert_eq!(dialog.preview.older_than_days(), 60);
        assert_eq!(dialog.preview.event_count(), 0);
        assert_eq!(dialog.note, "kept", "the note survives a change of age");

        // Back down to 7, and the ends of the range are sticky.
        for _ in 0..3 {
            handle_input(&mut app, press(KeyCode::Left)).await.unwrap();
        }
        assert_eq!(compress_state(&app).preview.older_than_days(), 7);
        assert_eq!(compress_state(&app).preview.event_count(), 3);
        for _ in 0..10 {
            handle_input(&mut app, press(KeyCode::Left)).await.unwrap();
        }
        assert_eq!(compress_state(&app).preview.older_than_days(), 1);

        // Cancelling returns to the list and changes nothing.
        handle_input(&mut app, press(KeyCode::Esc)).await.unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(app.db.get_all_events().await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn confirming_with_nothing_old_enough_changes_nothing() {
        let (_dir, mut app) = app_with_old_events(0).await;
        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        assert_eq!(compress_state(&app).preview.event_count(), 0);
        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(app.db.get_all_events().await.unwrap().len(), 1);
        assert!(
            app.status_message
                .as_deref()
                .unwrap()
                .contains("nothing was changed")
        );
    }

    /// Events that become eligible while the dialog is open are not
    /// compressed unseen: the dialog refreshes and asks again.
    #[tokio::test]
    async fn events_added_while_confirming_compress_are_refused_then_confirmed() {
        let (_dir, mut app) = app_with_old_events(1).await;
        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        let mut late = traz_core::Event::new(
            "cli".into(),
            "note".into(),
            "Imported late".into(),
            None,
            None,
            None,
        );
        late.timestamp = chrono::Utc::now() - chrono::Duration::days(30);
        app.db.insert_event(&late).await.unwrap();

        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        let dialog = compress_state(&app);
        assert_eq!(dialog.preview.event_count(), 2, "fresh preview");
        assert!(
            app.status_message
                .as_deref()
                .unwrap()
                .contains("nothing was compressed")
        );
        assert_eq!(app.db.get_all_events().await.unwrap().len(), 3);

        handle_input(&mut app, press(KeyCode::Char('y')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(app.db.get_all_events().await.unwrap().len(), 2);
    }

    /// Review of #55, P2: a paste that a terminal delivers as keystrokes
    /// (newline = Enter) must not end the note and let "yes" confirm.
    #[tokio::test]
    async fn pasted_keystrokes_cannot_confirm_the_compress() {
        let (_dir, mut app) = app_with_old_events(2).await;
        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        handle_input(&mut app, press(KeyCode::Char('e')))
            .await
            .unwrap();
        type_text(&mut app, "Auth work").await;
        handle_input(&mut app, press(KeyCode::Enter)).await.unwrap();
        type_text(&mut app, "fixed tokens, yes").await;

        let dialog = compress_state(&app);
        assert!(dialog.editing_note, "still typing");
        assert_eq!(dialog.note, "Auth work fixed tokens, yes");
        assert_eq!(
            app.db.get_all_events().await.unwrap().len(),
            3,
            "nothing compressed"
        );
    }

    /// Bracketed paste arrives in one piece; line breaks become spaces, and
    /// outside the note a paste does nothing.
    #[tokio::test]
    async fn pastes_go_into_the_note_only() {
        let (_dir, mut app) = app_with_old_events(1).await;
        handle_paste(&mut app, "y").await;
        assert_eq!(app.mode, AppMode::List, "a paste is not a command");

        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        handle_paste(&mut app, "ignored while not typing").await;
        assert_eq!(compress_state(&app).note, "");
        handle_input(&mut app, press(KeyCode::Char('e')))
            .await
            .unwrap();
        handle_paste(&mut app, "line one\r\nline two\n\nyes\u{7}").await;
        assert_eq!(compress_state(&app).note, "line one line two yes");

        handle_paste(&mut app, &"x".repeat(2 * MAX_COMPRESS_NOTE)).await;
        assert_eq!(compress_state(&app).note.chars().count(), MAX_COMPRESS_NOTE);
    }

    #[tokio::test]
    async fn control_chords_are_not_typed_into_the_note() {
        let (_dir, mut app) = app_with_old_events(1).await;
        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        handle_input(&mut app, press(KeyCode::Char('e')))
            .await
            .unwrap();
        let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
        handle_input(&mut app, ctrl_y).await.unwrap();
        type_text(&mut app, "ok").await;
        assert_eq!(compress_state(&app).note, "ok");
    }

    #[tokio::test]
    async fn nothing_to_compress_means_no_note_to_write() {
        let (_dir, mut app) = app_with_old_events(0).await;
        handle_input(&mut app, press(KeyCode::Char('c')))
            .await
            .unwrap();
        handle_input(&mut app, press(KeyCode::Char('e')))
            .await
            .unwrap();
        assert!(!compress_state(&app).editing_note);
    }

    /// An app over `n` events, a minute apart, loaded as `traz tui` loads
    /// them; also returns the database path for a second connection.
    async fn app_with_events(n: usize) -> (tempfile::TempDir, App, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("traz.db");
        let db = Db::open(&path).await.unwrap();
        for i in 0..n {
            let mut e = traz_core::Event::new(
                "cli".into(),
                "note".into(),
                format!("event {i}"),
                None,
                None,
                None,
            );
            e.timestamp = chrono::Utc::now() - chrono::Duration::minutes((n - i) as i64);
            db.insert_event(&e).await.unwrap();
        }
        let loaded = db
            .get_latest_events(crate::timeline::PAGE_SIZE)
            .await
            .unwrap();
        let total = db.count_events().await.unwrap();
        let app = App::new(db, loaded, total, dir.path().join("theme.json"));
        (dir, app, path)
    }

    #[tokio::test]
    async fn the_key_list_opens_with_a_question_mark_and_blocks_other_keys() {
        let (_dir, mut app, _) = app_with_events(3).await;
        handle_input(&mut app, press(KeyCode::Char('?')))
            .await
            .unwrap();
        assert!(app.show_help);
        // While it is open, keys do not act on the list underneath.
        handle_input(&mut app, press(KeyCode::Char('u')))
            .await
            .unwrap();
        handle_input(&mut app, press(KeyCode::Char('j')))
            .await
            .unwrap();
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(app.selected, 0);
        // q closes it rather than quitting traz.
        assert!(
            !handle_input(&mut app, press(KeyCode::Char('q')))
                .await
                .unwrap()
        );
        assert!(!app.show_help);

        // It opens from an event too, and ? is still a letter in a search.
        handle_input(&mut app, press(KeyCode::Enter)).await.unwrap();
        handle_input(&mut app, press(KeyCode::Char('?')))
            .await
            .unwrap();
        assert!(app.show_help);
        handle_input(&mut app, press(KeyCode::Esc)).await.unwrap();
        assert!(matches!(app.mode, AppMode::Detail(_)));
        handle_input(&mut app, press(KeyCode::Esc)).await.unwrap();
        handle_input(&mut app, press(KeyCode::Char('/')))
            .await
            .unwrap();
        handle_input(&mut app, press(KeyCode::Char('?')))
            .await
            .unwrap();
        assert!(!app.show_help);
        assert_eq!(app.search_query, "?");
    }

    #[tokio::test]
    async fn jumps_and_pages_move_the_selection() {
        let (_dir, mut app, _) = app_with_events(25).await;
        handle_input(&mut app, press(KeyCode::Char('G')))
            .await
            .unwrap();
        assert_eq!(app.selected, 24);
        handle_input(&mut app, press(KeyCode::Char('g')))
            .await
            .unwrap();
        assert_eq!(app.selected, 0);
        handle_input(&mut app, press(KeyCode::PageDown))
            .await
            .unwrap();
        assert_eq!(app.selected, 10);
        handle_input(&mut app, press(KeyCode::PageUp))
            .await
            .unwrap();
        assert_eq!(app.selected, 0);
        for _ in 0..5 {
            handle_input(&mut app, press(KeyCode::PageDown))
                .await
                .unwrap();
        }
        assert_eq!(app.selected, 24, "stops at the last event");
    }

    /// Only the newest page is loaded; moving past its end loads the next,
    /// so every event can be reached (it used to stop at 100).
    #[tokio::test]
    async fn moving_past_the_end_loads_older_events() {
        let (_dir, mut app, _) = app_with_events(105).await;
        assert_eq!(app.events.len(), 100);
        assert_eq!(app.remaining(), 5);
        handle_input(&mut app, press(KeyCode::Char('G')))
            .await
            .unwrap();
        let last_loaded = app.events[99].id;
        handle_input(&mut app, press(KeyCode::Char('j')))
            .await
            .unwrap();
        assert_eq!(app.events.len(), 105);
        assert_eq!(app.remaining(), 0);
        assert_eq!(app.selected, 100);
        assert_eq!(
            app.events[99].id, last_loaded,
            "older events are added below"
        );
        assert_eq!(app.events[104].title, "event 0");
        handle_input(&mut app, press(KeyCode::Char('G')))
            .await
            .unwrap();
        handle_input(&mut app, press(KeyCode::Char('j')))
            .await
            .unwrap();
        assert_eq!(app.selected, 104, "nothing older to load");
    }

    /// Events written by another process (an agent, a hook, the CLI) show up
    /// without restarting, highlighted, and the selection stays put.
    #[tokio::test]
    async fn events_written_elsewhere_appear_while_open() {
        let (_dir, mut app, path) = app_with_events(3).await;
        app.selected = 1;
        let watched = app.events[1].id;
        app.poll_for_changes().await.unwrap();
        assert_eq!(app.events.len(), 3, "nothing changed yet");

        let agent = Db::open(&path).await.unwrap();
        let new = traz_core::Event::new(
            "claude-code".into(),
            "bug_fix".into(),
            "Fix token refresh".into(),
            None,
            None,
            None,
        );
        let new_id = agent.insert_event(&new).await.unwrap();

        // Checks are spaced out; a check right away waits its turn.
        app.poll_for_changes().await.unwrap();
        assert_eq!(app.events.len(), 3);
        app.last_poll = None;
        app.poll_for_changes().await.unwrap();

        assert_eq!(app.events.len(), 4);
        assert_eq!(app.total_count, 4);
        assert_eq!(app.events[0].title, "Fix token refresh");
        assert_eq!(app.events[app.selected].id, watched, "selection kept");
        assert!(app.is_fresh(new_id));
        assert!(!app.is_fresh(app.events[1].id.unwrap()));
        assert_eq!(app.arrivals(), Some(1));
        drop(agent);
    }

    /// A search's results are not replaced by a refresh.
    #[tokio::test]
    async fn a_refresh_leaves_search_results_alone() {
        let (_dir, mut app, path) = app_with_events(3).await;
        app.search_query = "event 1".into();
        app.events.truncate(1);
        app.poll_for_changes().await.unwrap();
        let agent = Db::open(&path).await.unwrap();
        let e = traz_core::Event::new("cursor".into(), "note".into(), "x".into(), None, None, None);
        agent.insert_event(&e).await.unwrap();
        app.last_poll = None;
        app.poll_for_changes().await.unwrap();
        assert_eq!(app.events.len(), 1);
        assert_eq!(app.all_events.len(), 4);
        drop(agent);
    }
}
