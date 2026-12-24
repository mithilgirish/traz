use anyhow::Result;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::Event;
use traz_core::{Note, TuiSettings};
use traz_db::SavedNote;

pub mod agents;
mod agents_view;
pub mod app;
pub mod cuby;
pub mod diff;
pub mod editor;
pub mod facts;
pub mod input;
pub mod notes;
mod notes_view;
pub mod pixels;
pub mod room;
mod room_view;
pub mod timeline;
pub mod ui;

use app::{App, AppMode};
use ui::draw;

/// RAII Guard that ensures raw mode is disabled and alternate screen is left on drop/panic.
struct RawModeGuard;

impl RawModeGuard {
    fn new() -> Result<Self> {
        crossterm::terminal::enable_raw_mode().map_err(|_| {
            eprintln!("Error: traz tui requires raw mode terminal support.");
            eprintln!("Try running in a local terminal, not over pipe or dumb terminal.");
            std::process::exit(1);
        })?;

        let mut stdout = std::io::stdout();
        crossterm::execute!(stdout, crossterm::terminal::EnterAlternateScreen)?;
        // Pasted text then arrives as one Event::Paste instead of keystrokes,
        // so a pasted newline or "y" cannot answer a dialog. Not every
        // terminal supports it (the input handlers cope either way).
        let _ = crossterm::execute!(stdout, crossterm::event::EnableBracketedPaste);
        Ok(RawModeGuard)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
        let _ = crossterm::terminal::disable_raw_mode();
        let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::LeaveAlternateScreen);
    }
}

/// Run the TUI on the timeline.
pub async fn run(db_path: PathBuf) -> Result<()> {
    // Say what is about to open, on the plain terminal.
    println!();
    println!(
        "  \x1b[38;5;51m◆\x1b[0m \x1b[1mtraz-tui\x1b[0m \x1b[38;5;240m•\x1b[0m interactive timeline explorer \x1b[38;5;245m(v{})\x1b[0m",
        env!("CARGO_PKG_VERSION")
    );
    println!("  \x1b[38;5;240m├─\x1b[0m \x1b[38;5;77m✓\x1b[0m local-first engine online");
    println!(
        "  \x1b[38;5;240m├─\x1b[0m \x1b[38;5;245mnavigate:  \x1b[1mj\x1b[0m/\x1b[1mk\x1b[0m or \x1b[1m↑\x1b[0m/\x1b[1m↓\x1b[0m  │  select: \x1b[1mEnter\x1b[0m  │  settings: \x1b[1ms\x1b[0m or \x1b[1m,\x1b[0m"
    );
    println!(
        "  \x1b[38;5;240m└─\x1b[0m \x1b[38;5;245mcommands:  \x1b[1md\x1b[0m diff      │  \x1b[1mn\x1b[0m notes    │  \x1b[1mr\x1b[0m rewind    │  \x1b[1mq\x1b[0m quit"
    );
    println!();
    println!("  \x1b[38;5;208m⚡ Entering visual workspace...\x1b[0m");
    let _ = std::io::stdout().flush();
    tokio::time::sleep(Duration::from_millis(1800)).await;
    for _ in 0..8 {
        print!("\x1b[1A\x1b[2K");
    }
    let _ = std::io::stdout().flush();

    let mut app = load_app(&db_path).await?;
    run_app(&mut app).await
}

/// Run the TUI on the notes page.
pub async fn run_notes(db_path: PathBuf) -> Result<()> {
    let mut app = load_app(&db_path).await?;
    app.home = AppMode::Notes;
    app.mode = AppMode::Notes;
    run_app(&mut app).await
}

/// Run the TUI on the page with the coding agents.
pub async fn run_agents(db_path: PathBuf) -> Result<()> {
    let mut app = load_app(&db_path).await?;
    app.home = AppMode::Agents;
    app.mode = AppMode::Agents;
    run_app(&mut app).await
}

/// Run the TUI on the page with Cuby's room.
pub async fn run_cuby(db_path: PathBuf) -> Result<()> {
    let mut app = load_app(&db_path).await?;
    app.home = AppMode::Cuby;
    app.mode = AppMode::Cuby;
    run_app(&mut app).await
}

/// Open the note editor for `note`, or for a new one. Returns the note as it
/// was saved, or `None` if nothing was.
pub async fn edit_note(db_path: PathBuf, note: Option<Note>) -> Result<Option<SavedNote>> {
    let mut app = load_app(&db_path).await?;
    notes::open_single(&mut app, note);
    run_app(&mut app).await?;
    Ok(app.notes.written)
}

/// Open the database and load the newest page of events (all branches, hook
/// events included) and the notes.
async fn load_app(db_path: &Path) -> Result<App> {
    let project = db_path.parent().unwrap_or(Path::new("."));
    let shared = TuiSettings::dir().unwrap_or_else(|| project.to_path_buf());
    let mut app = load_app_with(db_path, &shared).await?;
    // Not for the tests: the agents are those of the whole computer.
    agents::meet(&mut app);
    Ok(app)
}

/// The same, with the settings that are saved in the folder `shared`.
async fn load_app_with(db_path: &Path, shared: &Path) -> Result<App> {
    let db = traz_db::Db::open(db_path).await?;
    let events = db.get_latest_events(timeline::PAGE_SIZE).await?;
    let total_count = db.count_events().await.unwrap_or(0);
    let project = db_path.parent().unwrap_or(Path::new("."));
    let mut app = App::new(db, events, total_count, theme_file(project, shared));
    match TuiSettings::load(shared) {
        Ok(settings) => app.settings = settings,
        Err(e) => {
            let why = app::in_one_line(&e);
            app.set_status(&format!("✗ {why}"));
            app.not_saved = Some(why);
        }
    }
    app.settings_dir = Some(shared.to_path_buf());
    room::meet(&mut app);
    notes::reload(&mut app).await?;
    Ok(app)
}

/// The file with the user's own colours: that of the project, if it has one,
/// or the one for all projects.
fn theme_file(project: &Path, shared: &Path) -> PathBuf {
    let own = project.join("theme.json");
    if own.exists() {
        own
    } else {
        shared.join("theme.json")
    }
}

/// Take over the terminal until the user quits.
async fn run_app(app: &mut App) -> Result<()> {
    let _guard = RawModeGuard::new()?;
    let backend = ratatui::backend::CrosstermBackend::new(std::io::stdout());
    let mut terminal = ratatui::Terminal::new(backend)?;

    let result = event_loop(app, &mut terminal).await;
    // Only an error leaves a note open: keep what was written.
    notes::keep_draft(app).await;
    room::leave(app);
    result
}

async fn event_loop(
    app: &mut App,
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
) -> Result<()> {
    loop {
        // Periodically clear transient status message
        app.check_status_message();
        // Pick up events and notes that agents, hooks and other commands write
        // while traz is open. A failed check is not worth interrupting the
        // user for; the next one retries.
        let _ = app.poll_for_changes().await;
        notes::autosave(app).await;
        cuby::watch(app).await;
        room::live(app).await;
        agents::look(app).await;

        terminal.draw(|f| draw(f, app))?;

        let events = read_events(room::patience(app))?;
        if input::handle_events(app, events, cfg!(windows)).await? {
            return Ok(());
        }
    }
}

/// Everything that arrives until there is a pause: usually one key, but where
/// pasted text comes as single keys, all of it. Without any, come back after
/// `wait`.
fn read_events(mut wait: Duration) -> Result<Vec<Event>> {
    /// More than a whole note, so that a paste is one step.
    const MOST: usize = 100_000;
    let mut events = Vec::new();
    while events.len() < MOST && crossterm::event::poll(wait)? {
        events.push(crossterm::event::read()?);
        // A long paste arrives in pieces, with short gaps between them.
        let mut keys = events.iter().rev().take(2 * input::PASTED_KEYS);
        let pasting = keys.len() == 2 * input::PASTED_KEYS && keys.all(input::is_text_key);
        wait = Duration::from_millis(if pasting { 20 } else { 0 });
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;
    use traz_core::TuiTheme;

    async fn press(app: &mut App, keys: &str) {
        for key in keys.chars() {
            let key = if key == '<' {
                KeyCode::Esc
            } else {
                KeyCode::Char(key)
            };
            input::handle_input(app, key.into()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn settings_are_there_the_next_time_in_every_project() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("user");
        let [one, two] = ["one", "two"].map(|p| dir.path().join(p).join("traz.db"));

        let mut app = load_app_with(&one, &shared).await.unwrap();
        assert_eq!(app.settings, TuiSettings::default());
        press(&mut app, "s jj j <").await;
        let light = TuiSettings {
            theme: TuiTheme::Light,
            timeline_line: true,
            event_ids: false,
            cuby: false,
        };
        assert_eq!(app.settings, light);
        assert_eq!(app.not_saved, None);
        drop(app);

        let mut app = load_app_with(&two, &shared).await.unwrap();
        assert_eq!(app.settings, light);
        // The user's own colours are for every project, too…
        press(&mut app, "s <").await;
        assert_eq!(app.settings.theme, TuiTheme::Custom);
        assert!(shared.join("theme.json").exists());
        drop(app);
        let app = load_app_with(&one, &shared).await.unwrap();
        assert_eq!(app.settings.theme, TuiTheme::Custom);
        assert_eq!(app.custom_theme_path, shared.join("theme.json"));
        drop(app);
        // …unless a project has its own.
        let own = one.with_file_name("theme.json");
        std::fs::write(&own, "{}").unwrap();
        let app = load_app_with(&one, &shared).await.unwrap();
        assert_eq!(app.custom_theme_path, own);
    }

    #[tokio::test]
    async fn a_setting_that_cannot_be_saved_still_counts_for_now() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tui.toml");
        std::fs::write(&file, "theme = \"blue\"\n").unwrap();
        let mut app = load_app_with(&dir.path().join("traz.db"), dir.path())
            .await
            .unwrap();
        let said = app.status_message.clone().unwrap();
        assert!(said.contains("tui.toml is invalid"), "{said}");
        assert!(!said.contains('\n'), "{said:?}");
        // The settings window says it as well.
        let why = app.not_saved.clone().unwrap();
        assert!(why.contains("the defaults are used"), "{why}");
        press(&mut app, "sj ").await;
        assert!(!app.settings.timeline_line);
        let why = app.not_saved.clone().unwrap();
        assert!(why.contains("was not changed"), "{why}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "theme = \"blue\"\n"
        );
        // With the file repaired, the next change is saved, and with it the one
        // before. The rest is as somebody wrote it.
        std::fs::write(&file, "event_ids = false\n").unwrap();
        press(&mut app, "jj ").await;
        assert_eq!(app.not_saved, None);
        let saved = || std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            saved(),
            "event_ids = false\ntimeline_line = false\ncuby = false\n"
        );
        // Once it is saved, another window can change it.
        std::fs::write(&file, "").unwrap();
        press(&mut app, " ").await;
        assert_eq!(saved(), "cuby = true\n");
    }
}
