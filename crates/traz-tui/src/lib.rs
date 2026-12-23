use anyhow::Result;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::Event;
use traz_core::Note;
use traz_db::SavedNote;

pub mod app;
pub mod cuby_tui;
pub mod diff;
pub mod editor;
pub mod input;
pub mod notes;
mod notes_view;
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
    let db = traz_db::Db::open(db_path).await?;
    let theme = db_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("theme.json");
    let events = db.get_latest_events(timeline::PAGE_SIZE).await?;
    let total_count = db.count_events().await.unwrap_or(0);
    let mut app = App::new(db, events, total_count, theme);
    notes::reload(&mut app).await?;
    Ok(app)
}

/// Take over the terminal until the user quits.
async fn run_app(app: &mut App) -> Result<()> {
    let _guard = RawModeGuard::new()?;
    let backend = ratatui::backend::CrosstermBackend::new(std::io::stdout());
    let mut terminal = ratatui::Terminal::new(backend)?;

    let result = event_loop(app, &mut terminal).await;
    // Only an error leaves a note open: keep what was written.
    notes::keep_draft(app).await;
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

        terminal.draw(|f| draw(f, app))?;

        if input::handle_events(app, read_events()?, cfg!(windows)).await? {
            return Ok(());
        }
    }
}

/// Everything that arrives until there is a pause: usually one key, but where
/// pasted text comes as single keys, all of it.
fn read_events() -> Result<Vec<Event>> {
    /// More than a whole note, so that a paste is one step.
    const MOST: usize = 100_000;
    let mut events = Vec::new();
    let mut wait = Duration::from_millis(50);
    while events.len() < MOST && crossterm::event::poll(wait)? {
        events.push(crossterm::event::read()?);
        // A long paste arrives in pieces, with short gaps between them.
        let mut keys = events.iter().rev().take(2 * input::PASTED_KEYS);
        let pasting = keys.len() == 2 * input::PASTED_KEYS && keys.all(input::is_text_key);
        wait = Duration::from_millis(if pasting { 20 } else { 0 });
    }
    Ok(events)
}
