//! `traz note` and `traz notes`: internal notes on the command line.

use std::io::{IsTerminal, Read};
use std::path::Path;

use anyhow::{Context, Result};
use traz_core::note::{NOTE_PERSON, Note, NoteState};
use traz_db::{Db, NOTE_TRASH_DAYS, NoteChange, NoteCounts, NoteError, SavedNote, note_time_left};
use traz_tui::notes::who;

use crate::cli::NotesCommand;
use crate::confirm::Confirmation;
use crate::display::{
    get_colors, print_empty, print_header, print_info, print_success, print_warning, relative_time,
};

/// `traz note [<text>...]`.
pub async fn run_note(
    db: &Db,
    db_path: &Path,
    words: &[String],
    text: Option<String>,
    pin: bool,
    by: &str,
) -> Result<()> {
    let words = words.join(" ");
    let (title, text) = match text {
        Some(text) => (Some(words), given_or_piped(text)?),
        // The first line becomes the title.
        None if !words.trim().is_empty() => (None, words),
        None if !std::io::stdin().is_terminal() => (None, piped()?),
        None => {
            ensure_editor("traz note \"Try the new cache\"")?;
            let Some(saved) = traz_tui::edit_note(db_path.to_path_buf(), None).await? else {
                print_info("Nothing was written, so no note was saved.");
                return Ok(());
            };
            if pin {
                set(db, &[saved.note.id], Some(true), None).await?;
            }
            print_saved(&saved);
            return Ok(());
        }
    };
    let change = NoteChange {
        title: title.as_deref(),
        text: Some(&text),
        pinned: Some(pin),
        ..Default::default()
    };
    save(db, None, &change, by).await
}

/// `traz notes [<command>]`.
pub async fn run_notes(db: &Db, db_path: &Path, command: Option<NotesCommand>) -> Result<()> {
    match command {
        None if on_a_terminal() => traz_tui::run_notes(db_path.to_path_buf()).await?,
        None => print_list(db, Some(NoteState::Open), false).await?,
        Some(NotesCommand::List {
            done,
            deleted,
            all,
            json,
        }) => {
            let state = match (all, done, deleted) {
                (true, ..) => None,
                (_, true, _) => Some(NoteState::Done),
                (_, _, true) => Some(NoteState::Deleted),
                _ => Some(NoteState::Open),
            };
            print_list(db, state, json).await?;
        }
        Some(NotesCommand::Search { words, json }) => {
            let query = words.join(" ");
            let mut notes = db.notes().await?;
            notes.retain(|n| n.state() != NoteState::Deleted && n.matches(&query));
            if json {
                print_json(&notes)?;
            } else if notes.is_empty() {
                print_empty(&format!("No notes match \"{query}\"."));
            } else {
                print_notes(&format!("Notes that match \"{query}\""), &notes);
            }
        }
        Some(NotesCommand::Show { id, json }) => run_show(db, id, json).await?,
        Some(NotesCommand::Edit {
            id,
            title,
            text,
            append,
            tool,
        }) => {
            if title.is_none() && text.is_none() && append.is_none() {
                return edit(db, db_path, id).await;
            }
            let text = text.map(given_or_piped).transpose()?;
            let append = append.map(given_or_piped).transpose()?;
            let change = NoteChange {
                title: title.as_deref(),
                text: text.as_deref(),
                append: append.as_deref(),
                ..Default::default()
            };
            save(db, Some(id), &change, &tool).await?;
        }
        Some(NotesCommand::Done { ids }) => say(set(db, &ids, None, Some(true)).await?, "is done"),
        Some(NotesCommand::Open { ids }) => say(set(db, &ids, None, Some(false)).await?, "is open"),
        Some(NotesCommand::Pin { ids }) => say(set(db, &ids, Some(true), None).await?, "is pinned"),
        Some(NotesCommand::Unpin { ids }) => say(
            set(db, &ids, Some(false), None).await?,
            "is not pinned any more",
        ),
        Some(NotesCommand::Delete { ids, forever, yes }) => {
            if forever {
                delete_forever(db, &ids, Confirmation::from_yes(yes)).await?;
                return Ok(());
            }
            let mut deleted = Vec::new();
            for note in known(db, &ids).await? {
                deleted.push(db.delete_note(note.id).await?);
            }
            let first = deleted[0].label();
            say(deleted, "is deleted");
            print_info(&format!(
                "`traz notes restore {first}` brings it back, for {NOTE_TRASH_DAYS} days."
            ));
        }
        Some(NotesCommand::Restore { ids }) => {
            let mut restored = Vec::new();
            for note in known(db, &ids).await? {
                restored.push(db.restore_note(note.id).await?);
            }
            say(restored, "is back");
        }
    }
    Ok(())
}

/// `traz notes show <note>`, and `traz show n3`.
pub async fn run_show(db: &Db, id: i64, json: bool) -> Result<()> {
    let note = db.get_note(id).await?.ok_or(NoteError::NotFound(id))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&note)?);
    } else {
        print_note(&note);
    }
    Ok(())
}

/// `traz notes delete <notes> --forever`. Returns whether it went ahead.
async fn delete_forever(db: &Db, ids: &[i64], confirmation: Confirmation<'_>) -> Result<bool> {
    let notes = known(db, ids).await?;
    if !matches!(confirmation, Confirmation::Given) {
        print_info("These notes will be deleted for good, so they cannot be brought back:");
        for note in &notes {
            println!("    {} {}", note.label(), note.title);
        }
    }
    let yes = match confirmation {
        Confirmation::Given => true,
        Confirmation::Ask(ask) => ask(&format!("  Delete {} note(s) for good?", notes.len())),
        Confirmation::Unavailable => anyhow::bail!(
            "Refusing to delete for good without confirmation: input is not a terminal. \
             Re-run with --yes to go ahead; nothing was deleted"
        ),
    };
    if !yes {
        print_info("Cancelled. Nothing was deleted.");
        return Ok(false);
    }
    for note in &notes {
        db.purge_note(note.id).await?;
    }
    say(notes, "is deleted for good");
    Ok(true)
}

/// Open the note in the editor.
async fn edit(db: &Db, db_path: &Path, id: i64) -> Result<()> {
    let note = db.get_note(id).await?.ok_or(NoteError::NotFound(id))?;
    if note.state() == NoteState::Deleted {
        return Err(NoteError::Deleted(id).into());
    }
    ensure_editor(&format!(
        "traz notes edit {} --append \"More text\"",
        note.label()
    ))?;
    match traz_tui::edit_note(db_path.to_path_buf(), Some(note)).await? {
        Some(saved) => print_saved(&saved),
        None => print_info("Nothing was changed."),
    }
    Ok(())
}

async fn save(db: &Db, id: Option<i64>, change: &NoteChange<'_>, by: &str) -> Result<()> {
    print_saved(&db.save_note(id, change, by).await?);
    Ok(())
}

/// Pin notes or mark them as done, or take that back.
async fn set(db: &Db, ids: &[i64], pinned: Option<bool>, done: Option<bool>) -> Result<Vec<Note>> {
    let change = NoteChange {
        pinned,
        done,
        ..Default::default()
    };
    let notes = known(db, ids).await?;
    if let Some(note) = notes.iter().find(|n| n.state() == NoteState::Deleted) {
        return Err(NoteError::Deleted(note.id).into());
    }
    let mut changed = Vec::new();
    for note in notes {
        let saved = db.save_note(Some(note.id), &change, NOTE_PERSON).await?;
        changed.push(saved.note);
    }
    Ok(changed)
}

/// The notes `ids`, each once. An error if one of them does not exist, so that
/// a mistyped number is noticed before the others are changed.
async fn known(db: &Db, ids: &[i64]) -> Result<Vec<Note>> {
    let mut notes: Vec<Note> = Vec::new();
    for id in ids {
        if notes.iter().all(|n| n.id != *id) {
            notes.push(db.get_note(*id).await?.ok_or(NoteError::NotFound(*id))?);
        }
    }
    Ok(notes)
}

// ── Input ───────────────────────────────────────────────────────────

fn on_a_terminal() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Fail with `instead`, a command that does the same, where no editor can open.
fn ensure_editor(instead: &str) -> Result<()> {
    anyhow::ensure!(
        on_a_terminal(),
        "The editor needs a terminal. Give the text in the command instead, such as: {instead}"
    );
    Ok(())
}

/// The text of an option, or for `-`, what comes from a pipe.
fn given_or_piped(text: String) -> Result<String> {
    if text == "-" { piped() } else { Ok(text) }
}

fn piped() -> Result<String> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .read_to_end(&mut bytes)
        .context("Could not read the note from the pipe")?;
    // Windows programs like to start with a byte order mark.
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

// ── Output ──────────────────────────────────────────────────────────

fn print_saved(saved: &SavedNote) {
    let note = &saved.note;
    print_success(&format!("Saved {}: {}", note.label(), note.title));
    if saved.hid_secret {
        print_warning("It held a secret, which is stored as [REDACTED].");
    }
}

fn say(notes: Vec<Note>, what: &str) {
    for note in notes {
        print_success(&format!("{} {what}: {}", note.label(), note.title));
    }
}

/// List the notes in `state`, or all of them.
async fn print_list(db: &Db, state: Option<NoteState>, json: bool) -> Result<()> {
    let mut notes = db.notes().await?;
    notes.retain(|n| state.is_none_or(|s| n.state() == s));
    if json {
        return print_json(&notes);
    }
    if notes.is_empty() {
        let done = db.count_notes().await?.done;
        print_empty(&match state {
            Some(NoteState::Done) => "No notes are done yet.".to_owned(),
            Some(NoteState::Deleted) => "No recently deleted notes.".to_owned(),
            Some(NoteState::Open) if done > 0 => {
                format!("No open notes. {done} are done: `traz notes list --done`.")
            }
            _ => "No internal notes yet. Write one with `traz note <text>`.".to_owned(),
        });
        return Ok(());
    }
    let heading = match state {
        Some(NoteState::Open) => "Internal notes",
        Some(NoteState::Done) => "Internal notes that are done",
        Some(NoteState::Deleted) => "Recently deleted notes",
        None => "All internal notes",
    };
    print_notes(heading, &notes);
    Ok(())
}

fn print_json(notes: &[Note]) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(notes)?);
    Ok(())
}

fn print_notes(heading: &str, notes: &[Note]) {
    print_header(&format!("{heading} ({})", notes.len()));
    let width = notes.iter().map(|n| n.label().len()).max().unwrap_or(0);
    for note in notes {
        for line in entry(note, width) {
            println!("  {line}");
        }
    }
    println!();
}

/// A note in a list: its number, title and state, and below that the start of
/// its text.
fn entry(note: &Note, width: usize) -> Vec<String> {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let mut about = Vec::new();
    if note.pinned {
        about.push("pinned".to_owned());
    }
    about.push(who(&note.author).to_owned());
    about.push(match note.state() {
        NoteState::Open => relative_time(&note.updated_at),
        NoteState::Done => format!(
            "done {}",
            relative_time(&note.done_at.unwrap_or(note.updated_at))
        ),
        NoteState::Deleted => format!("deleted, {}", note_time_left(note)),
    });
    let mut lines = vec![format!(
        "{CYAN}{:<width$}{RESET}  {BOLD}{}{RESET}  {DIM}[{}]{RESET}",
        note.label(),
        note.title,
        about.join(" · "),
    )];
    let preview = note.preview();
    if !preview.is_empty() {
        lines.push(format!(
            "{:width$}  {DIM}{}{RESET}",
            "",
            shorten(&preview, 100)
        ));
    }
    lines
}

fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

fn print_note(note: &Note) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    println!();
    println!("  {BOLD}{}{RESET}", note.title);
    println!(
        "  {CYAN}{}{RESET} {DIM}· {}{RESET}",
        note.label(),
        about(note)
    );
    if !note.text.is_empty() {
        println!();
        for line in note.text.lines() {
            println!("  {line}");
        }
    }
    println!();
}

/// Where a note is, and who wrote and changed it.
fn about(note: &Note) -> String {
    let mut parts = vec![match note.state() {
        NoteState::Open => "open".to_owned(),
        NoteState::Done => match note.done_at {
            Some(at) => format!("done {}", relative_time(&at)),
            None => "done".to_owned(),
        },
        NoteState::Deleted => format!("deleted, {}", note_time_left(note)),
    }];
    if note.pinned {
        parts.push("pinned".to_owned());
    }
    parts.push(format!(
        "written by {} {}",
        who(&note.author),
        relative_time(&note.created_at)
    ));
    if note.revision > 1 {
        parts.push(format!(
            "changed by {} {}",
            who(&note.updated_by),
            relative_time(&note.updated_at)
        ));
    }
    parts.join(" · ")
}

/// How many notes there are, for `traz stats` and `traz status`.
pub fn describe_counts(counts: NoteCounts) -> String {
    format!("{} open, {} done", counts.open, counts.done)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn db_with(titles: &[&str]) -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        for title in titles {
            let change = NoteChange {
                title: Some(title),
                ..Default::default()
            };
            db.save_note(None, &change, NOTE_PERSON).await.unwrap();
        }
        (dir, db)
    }

    async fn run(db: &Db, args: &[&str]) -> Result<()> {
        use clap::Parser;
        let args = ["traz", "notes"].iter().chain(args);
        let Some(crate::cli::Commands::Notes { command }) =
            crate::cli::Cli::try_parse_from(args)?.command
        else {
            panic!();
        };
        run_notes(db, Path::new("unused"), command).await
    }

    async fn state(db: &Db, id: i64) -> NoteState {
        db.get_note(id).await.unwrap().unwrap().state()
    }

    #[tokio::test]
    async fn the_first_line_of_a_note_is_its_title() {
        let (_dir, db) = db_with(&[]).await;
        let words = ["Release\n- freeze".to_owned(), "it".to_owned()];
        let path = Path::new("unused");
        run_note(&db, path, &words, None, true, "user")
            .await
            .unwrap();
        let text = Some("- a\n- b".to_owned());
        run_note(&db, path, &["Two".into()], text, false, "codex")
            .await
            .unwrap();

        let first = db.get_note(1).await.unwrap().unwrap();
        assert_eq!(
            (&*first.title, &*first.text, first.pinned),
            ("Release", "- freeze it", true)
        );
        let second = db.get_note(2).await.unwrap().unwrap();
        assert_eq!(
            (&*second.title, &*second.text, &*second.author),
            ("Two", "- a\n- b", "codex")
        );
    }

    #[tokio::test]
    async fn notes_are_changed_by_number() {
        let (_dir, db) = db_with(&["a", "b", "c"]).await;
        run(&db, &["done", "n1", "3"]).await.unwrap();
        run(&db, &["open", "n3"]).await.unwrap();
        run(&db, &["pin", "n2"]).await.unwrap();
        run(
            &db,
            &["edit", "n2", "--append", "- more", "--tool", "codex"],
        )
        .await
        .unwrap();
        assert_eq!(state(&db, 1).await, NoteState::Done);
        assert_eq!(state(&db, 3).await, NoteState::Open);
        let note = db.get_note(2).await.unwrap().unwrap();
        assert!(note.pinned);
        assert_eq!((&*note.text, &*note.updated_by), ("- more", "codex"));
        assert!(
            about(&note).contains("changed by codex"),
            "{}",
            about(&note)
        );
        run(&db, &["unpin", "n2"]).await.unwrap();
        assert!(!db.get_note(2).await.unwrap().unwrap().pinned);
    }

    #[tokio::test]
    async fn a_mistyped_number_changes_nothing() {
        let (_dir, db) = db_with(&["a"]).await;
        for command in ["done", "pin", "delete", "restore"] {
            let err = run(&db, &[command, "n1", "n9"]).await.unwrap_err();
            assert_eq!(err.to_string(), "There is no internal note n9");
        }
        let note = db.get_note(1).await.unwrap().unwrap();
        assert_eq!((note.state(), note.pinned), (NoteState::Open, false));
        // A deleted note is not changed, and the message says what to do.
        run(&db, &["delete", "n1"]).await.unwrap();
        let err = run(&db, &["edit", "n1", "--title", "x"]).await.unwrap_err();
        assert!(err.to_string().contains("traz notes restore n1"), "{err}");
        // Nor are the ones that are named with it.
        let change = NoteChange {
            title: Some("b"),
            ..Default::default()
        };
        db.save_note(None, &change, NOTE_PERSON).await.unwrap();
        for command in ["done", "pin"] {
            let err = run(&db, &[command, "n2", "n1"]).await.unwrap_err();
            assert!(err.to_string().contains("traz notes restore n1"), "{err}");
        }
        let note = db.get_note(2).await.unwrap().unwrap();
        assert_eq!((note.state(), note.pinned), (NoteState::Open, false));
    }

    #[tokio::test]
    async fn a_deleted_note_can_be_brought_back_unless_it_is_gone_for_good() {
        let (_dir, db) = db_with(&["a", "b"]).await;
        run(&db, &["delete", "n1", "n2"]).await.unwrap();
        assert_eq!(state(&db, 1).await, NoteState::Deleted);
        run(&db, &["restore", "n1"]).await.unwrap();
        assert_eq!(state(&db, 1).await, NoteState::Open);

        let refused = delete_forever(&db, &[1], Confirmation::Unavailable).await;
        assert!(refused.unwrap_err().to_string().contains("--yes"));
        let no = |_: &str| false;
        assert!(
            !delete_forever(&db, &[1], Confirmation::Ask(&no))
                .await
                .unwrap()
        );
        assert_eq!(state(&db, 1).await, NoteState::Open);

        // A number that is given twice is one note.
        let yes = |question: &str| question.contains("Delete 2 note(s) for good?");
        assert!(
            delete_forever(&db, &[1, 2, 1], Confirmation::Ask(&yes))
                .await
                .unwrap()
        );
        assert!(db.notes().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_list_says_who_wrote_a_note_and_how_it_starts() {
        let (_dir, db) = db_with(&["Smaller traz_show"]).await;
        let change = NoteChange {
            append: Some("# Plan\n- show files first"),
            pinned: Some(true),
            ..Default::default()
        };
        let note = db.save_note(Some(1), &change, "codex").await.unwrap().note;
        // Tests have no terminal, so there are no colours.
        assert_eq!(
            entry(&note, 3),
            [
                "n1   Smaller traz_show  [pinned · you · just now]",
                "     Plan"
            ]
        );
        run(&db, &["done", "n1"]).await.unwrap();
        let note = db.get_note(1).await.unwrap().unwrap();
        assert_eq!(
            entry(&note, 2)[0],
            "n1  Smaller traz_show  [pinned · you · done just now]"
        );
        let note = db.delete_note(1).await.unwrap();
        assert_eq!(
            entry(&note, 2)[0],
            "n1  Smaller traz_show  [pinned · you · deleted, 30 days left]"
        );
    }
}
