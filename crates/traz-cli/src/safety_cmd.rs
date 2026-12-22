//! Safety copies (see `Db::save_safety_copy`): when they are saved, and how a
//! lost memory comes back.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use traz_core::TrazConfig;
use traz_db::{Db, LostMemory};

use crate::cli::Commands;
use crate::confirm::Confirmation;
use crate::display::{get_colors, print_info, print_success, print_warning};

/// How often a program that runs for hours looks whether a copy is due.
const LOOK_EVERY: Duration = Duration::from_secs(30 * 60);

/// Whether `command` runs until somebody stops it. Such a command saves safety
/// copies while it runs, every other one after its work.
pub fn runs_for_hours(command: &Commands) -> bool {
    matches!(
        command,
        Commands::Mcp | Commands::Serve { .. } | Commands::Tui | Commands::Notes { command: None }
    )
}

/// Save a safety copy if one is due. If that fails, the command does not:
/// `traz doctor` shows the time of the latest one.
pub async fn save(db: &Db) {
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
/// uses the shared memory then, as in any folder that is not a project.
pub fn lost_memory(config: &TrazConfig) -> Option<LostMemory> {
    let has_memory = config.data_dir().ends_with(".traz") || std::env::var_os("TRAZ_DB").is_some();
    if has_memory {
        return None;
    }
    traz_db::lost_memory(&std::env::current_dir().ok()?, config)
}

/// Say on stderr that this project's memory is lost, if it is. Hooks do not:
/// nobody is there to read it, and git's would log it as an error.
pub fn warn_about_loss(command: &Commands, config: &TrazConfig) {
    if matches!(command, Commands::Hook { .. } | Commands::Capture { .. }) {
        return;
    }
    if let Some(lost) = lost_memory(config) {
        let copies = lost.copy.path.parent().unwrap_or(&lost.copy.path);
        eprintln!("  ⚠ {}", describe_loss(&lost));
        eprintln!("    To forget it instead, delete {}", copies.display());
    }
}

/// What to know and do about a lost memory, for people and AI agents. It does
/// not say how to delete the copies: an agent could do that.
pub fn describe_loss(lost: &LostMemory) -> String {
    format!(
        "The memory of {} is missing. Run `traz init` there to bring back its safety copy \
         from {}.",
        lost.project.display(),
        day(&lost.copy)
    )
}

fn amount(events: u64, notes: u64) -> String {
    match notes {
        0 => format!("{events} event(s)"),
        _ => format!("{events} event(s) and {notes} internal note(s)"),
    }
}

fn day(copy: &traz_db::Backup) -> String {
    let time = copy.created_at.with_timezone(&chrono::Local);
    time.format("%Y-%m-%d").to_string()
}

/// For `traz init`: if this project's memory is empty but has a safety copy,
/// offer to bring that back.
pub async fn offer_lost_memory(db: &Db, confirmation: Confirmation<'_>) -> Result<()> {
    let notes = db.count_notes().await?;
    if db.count_events().await? > 0 || notes.open + notes.done > 0 {
        return Ok(());
    }
    let Some(copy) = db.safety_copies()?.into_iter().next() else {
        return Ok(());
    };
    let content = match db.inspect_backup(&copy.path).await {
        Ok(content) => content,
        Err(e) => {
            print_warning(&format!(
                "This project had a memory before, but its safety copy {} cannot be read: {e:#}",
                copy.path.display()
            ));
            return Ok(());
        }
    };
    println!();
    print_info(&format!(
        "This project had a memory before. Its safety copy from {} holds {}.",
        day(&copy),
        amount(content.events, content.notes)
    ));
    let bring_back = match confirmation {
        Confirmation::Given => true,
        Confirmation::Ask(ask) => ask("  Bring it back?"),
        Confirmation::Unavailable => false,
    };
    if bring_back {
        let restored = db.restore_backup(&copy.path).await?;
        print_success(&format!(
            "Brought back {}. Restart the AI tools that are open in this project, \
             so that they use it.",
            amount(restored.restored_events, restored.restored_notes)
        ));
    } else {
        print_info(&format!(
            "To bring it back later: traz restore {}",
            copy.file_name()
        ));
    }
    println!();
    Ok(())
}

/// The lines of `traz doctor`.
pub fn print_doctor_safety(db: &Db) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let Some(dir) = db.safety_dir() else {
        let why = if db.config.safety_copies == 0 {
            "Off (safety_copies = 0)"
        } else {
            "None: this memory is not in a project"
        };
        println!("     - Safety Copies:    {DIM}{why}{RESET}");
        return;
    };
    println!("     - Safety Copies:    {}", dir.display());
    let latest = match db.safety_copies() {
        Ok(copies) => match copies.first() {
            Some(latest) => crate::backup_cmd::describe(latest),
            None => format!("{DIM}None yet{RESET}"),
        },
        Err(e) => format!("{MAGENTA}✗ Could not list: {e:#}{RESET}"),
    };
    println!("     - Latest Copy:      {latest}");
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

    #[test]
    fn programs_that_run_for_hours_save_copies_meanwhile() {
        for (command, expected) in [
            ("mcp", true),
            ("serve", true),
            ("tui", true),
            ("notes", true),
            ("notes list", false),
            ("recent", false),
            ("capture", false),
        ] {
            let args = ["traz"].into_iter().chain(command.split(' '));
            let command = Cli::try_parse_from(args).unwrap().command.unwrap();
            assert_eq!(runs_for_hours(&command), expected, "{command:?}");
        }
    }

    #[tokio::test]
    async fn init_offers_to_bring_a_lost_memory_back() {
        let dir = tempfile::tempdir().unwrap();
        let db = project_db(dir.path()).await;
        let event = |title: &str| {
            let [tool, kind] = ["cli", "note"].map(String::from);
            traz_core::Event::new(tool, kind, title.into(), None, None, None)
        };
        db.insert_event(&event("a")).await.unwrap();
        db.save_safety_copy().await.unwrap().unwrap();
        drop(db);
        std::fs::remove_dir_all(dir.path().join("shop").join(".traz")).unwrap();

        let db = project_db(dir.path()).await;
        for no in [Confirmation::Unavailable, Confirmation::Ask(&|_| false)] {
            offer_lost_memory(&db, no).await.unwrap();
            assert_eq!(db.count_events().await.unwrap(), 0);
        }
        offer_lost_memory(&db, Confirmation::Ask(&|_| true))
            .await
            .unwrap();
        assert_eq!(db.count_events().await.unwrap(), 1);

        // A memory with something in it is never replaced.
        db.insert_event(&event("b")).await.unwrap();
        offer_lost_memory(&db, Confirmation::Given).await.unwrap();
        assert_eq!(db.count_events().await.unwrap(), 2);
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
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert!(text.contains("shop is missing"), "{text}");
        assert!(text.ends_with(&format!("copy from {today}.")), "{text}");
        assert!(text.contains("`traz init`"), "{text}");
        assert!(!text.contains(r"\\?\"), "{text}");
    }
}
