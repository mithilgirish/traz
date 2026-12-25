//! Safety copies (see `Db::save_safety_copy`): when they are saved, and how a
//! lost memory comes back.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use traz_core::TrazConfig;
use traz_db::{Backup, BackupSummary, Db, LostMemory};

use crate::cli::Commands;
use crate::confirm::Confirmation;
use crate::display::{get_colors, print_info, print_success, print_warning};
use crate::scrub_cmd::renew_vectors;

/// How often a program that runs for hours looks whether a copy is due.
const LOOK_EVERY: Duration = Duration::from_secs(30 * 60);

/// Whether `command` runs until somebody stops it. Such a command saves safety
/// copies while it runs, too, not only after its work.
pub fn runs_for_hours(command: &Commands) -> bool {
    matches!(
        command,
        Commands::Mcp
            | Commands::Serve { .. }
            | Commands::Tui
            | Commands::Notes { command: None }
            | Commands::Agents { command: None }
    )
}

/// Whether `command` saves a safety copy after its work. Claude Code waits for
/// its hooks and stops those that take long, as a copy to a slow drive can. It
/// also runs `traz mcp`, which saves the copies.
pub fn saves_a_copy(command: &Commands) -> bool {
    !matches!(command, Commands::Hook { .. })
}

/// Save a safety copy if one is due. If that fails, the command does not:
/// `traz doctor` says what is wrong.
pub async fn save(db: &Db) {
    // A program that ends can still be busy with one in the background.
    static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one_at_a_time = SAVING.lock().await;
    if let Err(e) = db.save_safety_copy().await {
        tracing::warn!("Could not save a safety copy: {e:#}");
    }
}

/// Save the copies that are due from now on, in the background.
pub fn save_meanwhile(db: &Arc<Db>) {
    let db = db.clone();
    tokio::spawn(async move {
        loop {
            save(&db).await;
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
}

/// The project whose memory should be here, but is gone from its folder. traz
/// uses another one then, as in any folder that is not a project.
pub fn lost_memory(config: &TrazConfig) -> Option<LostMemory> {
    if std::env::var_os("TRAZ_DB").is_some() {
        return None;
    }
    traz_db::lost_memory(&std::env::current_dir().ok()?, config)
}

/// Say on stderr that this project's memory is lost, if it is. `command` is
/// `None` in interactive mode. Hooks do not say it: nobody is there to read it,
/// and git's would log it as an error.
pub fn warn_about_loss(command: Option<&Commands>, config: &TrazConfig) {
    if matches!(
        command,
        Some(Commands::Hook { .. } | Commands::Capture { .. })
    ) {
        return;
    }
    if let Some(lost) = lost_memory(config) {
        let copies = lost.copy.path.parent().unwrap_or(&lost.copy.path);
        eprintln!("  ⚠ {}", describe_loss(&lost));
        eprintln!("    To forget it instead, delete {}", copies.display());
    }
}

/// What an AI agent should know from the start if this project's memory is lost.
pub fn notice_of_loss(config: &TrazConfig) -> Option<String> {
    let lost = lost_memory(config)?;
    Some(format!(
        "Tell the user: {} Until then you see another memory, the one in {}.",
        describe_loss(&lost),
        config.data_dir().display()
    ))
}

/// What to know and do about a lost memory, for people and AI agents. It does
/// not say how to delete the copies: an agent could do that.
pub fn describe_loss(lost: &LostMemory) -> String {
    format!(
        "The memory of {} is missing. Run `traz init` there to bring back its safety copy \
         from {}.",
        lost.project.display(),
        time(&lost.copy)
    )
}

/// Such as "3 events and 1 internal note".
fn amount(events: u64, notes: u64, prompts: u64) -> String {
    list(&amounts(events, notes, prompts))
}

/// The parts of such a list.
pub fn amounts(events: u64, notes: u64, prompts: u64) -> Vec<String> {
    let mut parts = Vec::new();
    if events > 0 || notes + prompts == 0 {
        parts.push(count(events, "event"));
    }
    if notes > 0 {
        parts.push(count(notes, "internal note"));
    }
    if prompts > 0 {
        parts.push(count(prompts, "saved prompt"));
    }
    parts
}

/// "1 event" or "2 events".
pub fn count(number: u64, what: &str) -> String {
    match (number, what.strip_suffix('y')) {
        (1, _) => format!("1 {what}"),
        (_, Some(start)) => format!("{number} {start}ies"),
        _ => format!("{number} {what}s"),
    }
}

/// "a, b and c".
pub fn list(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn time(copy: &Backup) -> String {
    let time = copy.created_at.with_timezone(&chrono::Local);
    time.format("%Y-%m-%d %H:%M").to_string()
}

/// For `traz init`: if this project's memory is empty but has a safety copy,
/// offer to bring that back. If that fails, the setup goes on.
pub async fn offer_lost_memory(db: &Db, confirmation: Confirmation<'_>) {
    if let Err(e) = bring_back(db, confirmation).await {
        print_warning(&format!(
            "Could not bring back a memory that this project had before: {e:#}"
        ));
    }
}

async fn bring_back(db: &Db, confirmation: Confirmation<'_>) -> Result<()> {
    if !db.is_empty().await? {
        return Ok(());
    }
    let copies = db.safety_copies()?;
    let Some((copy, content)) = newest_readable(db, &copies).await else {
        return Ok(());
    };
    println!();
    print_info(&format!(
        "This project had a memory before. Its safety copy from {} holds {}.",
        time(copy),
        amount(content.events, content.notes, content.prompts)
    ));
    if let Some((older, content)) = fuller(db, &copies, &content).await {
        print_info(&format!(
            "An older copy, from {}, holds {}. To bring back that one instead: traz restore {}",
            time(older),
            amount(content.events, content.notes, content.prompts),
            older.file_name()
        ));
    }
    let bring_back = match confirmation {
        Confirmation::Given => true,
        Confirmation::Ask(ask) => ask(&format!("  Bring back the copy from {}?", time(copy))),
        Confirmation::Unavailable => false,
    };
    if bring_back {
        let restored = db.restore_backup(&copy.path).await?;
        print_success(&format!(
            "Brought back {}. Restart the AI tools that are open in this project, \
             so that they use it.",
            amount(
                restored.restored_events,
                restored.restored_notes,
                restored.restored_prompts
            )
        ));
        renew_vectors(db, &restored.without_vectors).await;
    } else {
        print_info(&format!(
            "To bring it back later: traz restore {}",
            copy.file_name()
        ));
    }
    println!();
    Ok(())
}

/// The first of `copies` that holds something, and how much.
async fn newest_readable<'c>(db: &Db, copies: &'c [Backup]) -> Option<(&'c Backup, BackupSummary)> {
    for copy in copies {
        match db.inspect_backup(&copy.path).await {
            Ok(content) if content.is_empty() => {}
            Ok(content) => return Some((copy, content)),
            Err(e) => print_warning(&format!(
                "The safety copy {} cannot be read: {e:#}",
                copy.path.display()
            )),
        }
    }
    None
}

/// The biggest of `copies`, if it holds more than the `newest`. After a loss
/// that nobody noticed, the newest one is of a nearly empty memory.
async fn fuller<'c>(
    db: &Db,
    copies: &'c [Backup],
    newest: &BackupSummary,
) -> Option<(&'c Backup, BackupSummary)> {
    let biggest = copies.iter().max_by_key(|copy| copy.size_bytes)?;
    let content = db.inspect_backup(&biggest.path).await.ok()?;
    (content.total() > newest.total()).then_some((biggest, content))
}

/// The lines of `traz doctor`, which saves a copy if one is due. Returns whether
/// that works.
pub async fn print_doctor_safety(db: &Db) -> bool {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let Some(dir) = db.safety_dir() else {
        let why = if db.config.safety_copies == 0 {
            "Off (safety_copies = 0)"
        } else {
            "None: this memory is not in a project"
        };
        println!("     - Safety Copies:    {DIM}{why}{RESET}");
        return true;
    };
    let saved = db.save_safety_copy().await;
    println!("     - Safety Copies:    {}", dir.display());
    let latest = match db.safety_copies() {
        Ok(copies) => match copies.first() {
            Some(latest) => crate::backup_cmd::describe(latest),
            None => format!("{DIM}None yet{RESET}"),
        },
        Err(e) => format!("{MAGENTA}✗ Could not list: {e:#}{RESET}"),
    };
    println!("     - Latest Copy:      {latest}");
    if let Err(e) = &saved {
        println!("     - Next Copy:        {MAGENTA}✗ Could not be saved: {e:#}{RESET}");
    }
    saved.is_ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use clap::Parser;

    use super::*;
    use crate::cli::Cli;

    async fn project_db(dir: &Path) -> Db {
        let mut db = Db::open(&dir.join("shop").join(".traz").join("traz.db"))
            .await
            .unwrap();
        db.config.embeddings_enabled = false;
        db.config.safety_copies = 3;
        db.config.safety_dir = Some(dir.join("safety"));
        db
    }

    async fn add_event(db: &Db, title: &str) {
        let [tool, kind] = ["cli", "note"].map(String::from);
        let event = traz_core::Event::new(tool, kind, title.into(), None, None, None);
        db.insert_event(&event).await.unwrap();
    }

    /// Save a copy as if it were some days ago.
    async fn save_copy(db: &Db, days: i64) -> std::path::PathBuf {
        let copy = db.save_safety_copy().await.unwrap().unwrap();
        let stamp = copy.created_at - chrono::Duration::days(days);
        let name = format!("daily-{}.db", stamp.format("%Y%m%dT%H%M%S%3fZ"));
        let path = copy.path.with_file_name(name);
        std::fs::rename(&copy.path, &path).unwrap();
        path
    }

    /// The memory of the same project after somebody deleted it.
    async fn lose(db: Db, dir: &Path) -> Db {
        drop(db);
        std::fs::remove_dir_all(dir.join("shop").join(".traz")).unwrap();
        project_db(dir).await
    }

    #[test]
    fn an_amount_names_only_what_there_is() {
        assert_eq!(amount(3, 0, 0), "3 events");
        assert_eq!(amount(0, 0, 0), "0 events");
        assert_eq!(amount(0, 2, 0), "2 internal notes");
        let all = "1 event, 2 internal notes and 40 saved prompts";
        assert_eq!(amount(1, 2, 40), all);
        assert_eq!(count(1, "safety copy"), "1 safety copy");
        assert_eq!(count(2, "safety copy"), "2 safety copies");
    }

    #[test]
    fn a_command_saves_copies_when_nobody_waits_for_it() {
        for (command, for_hours, afterwards) in [
            ("mcp", true, true),
            ("serve", true, true),
            ("tui", true, true),
            ("notes", true, true),
            ("notes list", false, true),
            ("recent", false, true),
            ("capture", false, true),
            ("hook claude context", false, false),
        ] {
            let args = ["traz"].into_iter().chain(command.split(' '));
            let command = Cli::try_parse_from(args).unwrap().command.unwrap();
            assert_eq!(runs_for_hours(&command), for_hours, "{command:?}");
            assert_eq!(saves_a_copy(&command), afterwards, "{command:?}");
        }
    }

    #[tokio::test]
    async fn init_offers_to_bring_a_lost_memory_back() {
        let dir = tempfile::tempdir().unwrap();
        let db = project_db(dir.path()).await;
        add_event(&db, "a").await;
        save_copy(&db, 0).await;

        let db = lose(db, dir.path()).await;
        for no in [Confirmation::Unavailable, Confirmation::Ask(&|_| false)] {
            offer_lost_memory(&db, no).await;
            assert_eq!(db.count_events().await.unwrap(), 0);
        }
        offer_lost_memory(&db, Confirmation::Ask(&|_| true)).await;
        assert_eq!(db.count_events().await.unwrap(), 1);

        // A memory with something in it is never replaced.
        add_event(&db, "b").await;
        offer_lost_memory(&db, Confirmation::Given).await;
        assert_eq!(db.count_events().await.unwrap(), 2);
    }

    /// Lost twice, with a few events in between: the copy with more in it is not
    /// passed over in silence. A copy that cannot be read is.
    #[tokio::test]
    async fn init_knows_the_copies_worth_bringing_back() {
        let dir = tempfile::tempdir().unwrap();
        let db = project_db(dir.path()).await;
        for i in 0..40 {
            add_event(&db, &format!("{i} {}", "x".repeat(400))).await;
        }
        let full = save_copy(&db, 2).await;
        let db = lose(db, dir.path()).await;
        add_event(&db, "a").await;
        let newer = save_copy(&db, 1).await;
        let db = lose(db, dir.path()).await;
        let broken = newer.with_file_name("daily-20260101T100000000Z.db");
        std::fs::write(&broken, "not a database").unwrap();

        let mut copies = db.safety_copies().unwrap();
        copies.rotate_right(1);
        assert_eq!(copies[0].path, broken);
        let (copy, content) = newest_readable(&db, &copies).await.unwrap();
        assert_eq!((&copy.path, content.events), (&newer, 1));
        let (copy, more) = fuller(&db, &copies, &content).await.unwrap();
        assert_eq!((&copy.path, more.events), (&full, 40));
        // Nothing to say when the newest has the most.
        assert!(fuller(&db, &copies, &more).await.is_none());

        offer_lost_memory(&db, Confirmation::Given).await;
        assert_eq!(db.count_events().await.unwrap(), 1);
    }

    /// `traz init` still has to set up the hooks and the AI tools.
    #[tokio::test]
    async fn a_safety_folder_that_cannot_be_used_stops_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = project_db(dir.path()).await;
        assert!(print_doctor_safety(&db).await);
        // A file is where the folder should be.
        std::fs::create_dir(dir.path().join("safety")).unwrap();
        std::fs::write(db.safety_dir().unwrap(), "").unwrap();
        assert!(db.safety_copies().is_err());
        offer_lost_memory(&db, Confirmation::Given).await;
        crate::backup_cmd::run_backup(&db, true).await.unwrap();
        // `traz doctor` tells it.
        add_event(&db, "a").await;
        save(&db).await;
        assert!(!print_doctor_safety(&db).await);
    }

    #[test]
    fn a_loss_is_described_with_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let config = runtime.block_on(async {
            let db = project_db(dir.path()).await;
            let change = traz_db::NoteChange {
                title: Some("a"),
                ..Default::default()
            };
            db.save_note(None, &change, "user").await.unwrap();
            db.save_safety_copy().await.unwrap().unwrap();
            db.config.clone()
        });
        let lost = traz_db::lost_memory(&dir.path().join("shop"), &config).unwrap();
        let text = describe_loss(&lost);
        let time = time(&lost.copy);
        assert!(text.contains("shop is missing"), "{text}");
        assert!(text.ends_with(&format!("copy from {time}.")), "{text}");
        assert!(text.contains("`traz init`"), "{text}");
        assert!(!text.contains(r"\\?\"), "{text}");
    }
}
