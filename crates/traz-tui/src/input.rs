use crossterm::event::{KeyCode, KeyEvent};
use std::cmp::min;

use traz_db::RewindScope;

use crate::app::{App, AppMode, ConfirmAction};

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
        .count_rewind(anchor, RewindScope::Branch(branch.as_deref()))
        .await
    {
        Ok(count) => {
            app.rewind_count = count;
            app.previous_mode = Some(return_to);
            app.mode = AppMode::Confirm(ConfirmAction::Rewind { anchor, branch });
        }
        Err(e) => app.set_status(&format!("✗ {e}")),
    }
}

/// Process terminal keyboard input. Returns `Ok(true)` if the application should exit.
pub async fn handle_input(app: &mut App, key: KeyEvent) -> anyhow::Result<bool> {
    match &app.mode {
        AppMode::List => match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                return Ok(true);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                app.selected = app.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') if !app.events.is_empty() => {
                app.selected = min(app.selected + 1, app.events.len() - 1);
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
                app.previous_mode = Some(AppMode::List);
                app.mode = AppMode::Confirm(ConfirmAction::Compress);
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
                    ConfirmAction::Rewind { anchor, branch } => {
                        let scope = RewindScope::Branch(branch.as_deref());
                        match app.db.rewind_to(*anchor, scope).await {
                            Ok(outcome) => {
                                app.set_status(&format!(
                                    "✓ Rewound {} — {} events removed",
                                    branch_label(branch.as_deref()),
                                    outcome.deleted_events
                                ));
                            }
                            Err(e) => {
                                app.set_status(&format!("✗ {}", e));
                            }
                        }
                    }
                    ConfirmAction::Compress => {
                        match app
                            .db
                            .compress_events(14, "Interactive TUI compression".to_string())
                            .await
                        {
                            Ok((count, _)) => {
                                if count > 0 {
                                    app.set_status(&format!(
                                        "✓ Compressed {} events into epoch",
                                        count
                                    ));
                                } else {
                                    app.set_status("✓ No events older than 14 days to compress");
                                }
                            }
                            Err(e) => {
                                app.set_status(&format!("✗ {}", e));
                            }
                        }
                    }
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
        assert_eq!(
            app.mode,
            AppMode::Confirm(ConfirmAction::Rewind {
                anchor,
                branch: Some("feature-a".to_string())
            })
        );
        assert_eq!(app.rewind_count, 2);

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

        let _ = fs::remove_dir_all(dir);
    }
}
