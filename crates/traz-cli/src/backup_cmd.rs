//! `traz backup` and `traz restore`.

use anyhow::Result;
use traz_db::{Backup, BackupKind, Db};

use crate::confirm::Confirmation;
use crate::display::{print_empty, print_info, print_success, print_warning};
use crate::scrub_cmd::renew_vectors;

/// `traz backup [--list]`.
pub async fn run_backup(db: &Db, list: bool) -> Result<()> {
    if list {
        let backups = db.backups()?;
        if backups.is_empty() {
            print_empty(&format!(
                "No backups yet in {}. traz takes one before anything deletes events; \
                 run `traz backup` to take one now.",
                backup_dir_label(db)
            ));
        } else {
            print_info(&format!(
                "{} backup(s) in {}, newest first:",
                backups.len(),
                backup_dir_label(db)
            ));
            for backup in &backups {
                println!("    {}", describe(backup));
            }
        }
        let copies = db.safety_copies().unwrap_or_else(|e| {
            print_warning(&format!("Could not list the safety copies: {e:#}"));
            Vec::new()
        });
        if let Some(dir) = db.safety_dir().filter(|_| !copies.is_empty()) {
            print_info(&format!(
                "{} safety cop{} outside the project, in {}:",
                copies.len(),
                if copies.len() == 1 { "y" } else { "ies" },
                dir.display()
            ));
            for copy in &copies {
                println!("    {}", describe(copy));
            }
        }
        if !backups.is_empty() || !copies.is_empty() {
            println!("    Restore one with: traz restore <file name>");
        }
        return Ok(());
    }

    let backup = db.backup().await?;
    print_success(&format!(
        "Backed up to {} ({}).",
        backup.path.display(),
        human_size(backup.size_bytes)
    ));
    Ok(())
}

/// `traz restore <backup> [--yes]`. Returns whether the restore happened.
pub async fn run_restore(db: &Db, name: &str, confirmation: Confirmation<'_>) -> Result<bool> {
    let path = db.resolve_backup(name)?;
    let summary = db.inspect_backup(&path).await?;
    let current = db.count_events().await?;

    print_info(&format!(
        "Backup {}: {} event(s){}.",
        path.display(),
        summary.events,
        summary
            .newest_event_at
            .as_deref()
            .map(|t| format!(", newest from {t}"))
            .unwrap_or_default()
    ));
    print_info(&format!(
        "Current memory: {current} event(s). Restoring replaces all of it."
    ));
    if summary.notes > 0 {
        print_info(
            "Internal notes are not replaced: those that are missing here or newer in the \
             backup are brought in.",
        );
    }
    if summary.prompts > 0 {
        print_info(
            "Saved prompts are not replaced either: missing ones are brought in, also if you \
             deleted them, and so are replies that are missing here.",
        );
    }
    let backups_off = db.config.backup_keep == 0;
    if backups_off && current > 0 {
        print_warning(
            "Automatic backups are off (backup_keep = 0), so the current memory will not be \
             backed up first. Run `traz backup` before restoring to keep a copy.",
        );
    }

    let confirmed = match confirmation {
        Confirmation::Given => true,
        Confirmation::Ask(ask) => ask(&format!(
            "  Replace the current {current} event(s) with the backup's {}?",
            summary.events
        )),
        Confirmation::Unavailable => anyhow::bail!(
            "Refusing to restore without confirmation: input is not a terminal. \
             Re-run with --yes to restore; nothing was changed"
        ),
    };
    if !confirmed {
        print_info("Restore cancelled. Nothing was changed.");
        return Ok(false);
    }

    let outcome = db.restore_backup(&path).await?;
    print_success(&format!(
        "Restored {} event(s) and {} embedding(s) from {}.",
        outcome.restored_events,
        outcome.restored_embeddings,
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
    ));
    if outcome.cleaned > 0 {
        print_info(&format!(
            "The backup held secrets in {} event(s), note(s) or prompt(s). They were replaced with \
             [REDACTED].",
            outcome.cleaned
        ));
    }
    renew_vectors(db, &outcome.without_vectors).await;
    let brought_in = [
        (
            outcome.restored_notes,
            outcome.renumbered_notes,
            "internal note",
            "note",
        ),
        (
            outcome.restored_prompts,
            outcome.renumbered_prompts,
            "saved prompt",
            "prompt",
        ),
    ];
    for (restored, renumbered, name, short) in brought_in {
        if restored > 0 {
            print_success(&format!(
                "Brought in {restored} {name}(s).{}",
                match renumbered {
                    0 => String::new(),
                    n => format!(" {n} got a new number, because another {short} has theirs."),
                }
            ));
        }
    }
    match outcome.safety_backup {
        Some(safety) => {
            print_info(&format!(
                "The memory as it was before is backed up. To undo: traz restore {}",
                safety.file_name()
            ));
            if outcome.restored_notes + outcome.restored_prompts > 0 {
                print_info("Undoing it leaves internal notes and saved prompts as they are now.");
            }
        }
        None if outcome.replaced_events == 0 => {}
        None => print_warning("The replaced memory was not backed up (backup_keep = 0)."),
    }
    Ok(true)
}

/// One line for `traz backup --list` and `traz doctor`.
pub fn describe(backup: &Backup) -> String {
    let kind = match (backup.kind, backup.reason.as_deref()) {
        (BackupKind::Automatic, Some(reason)) => format!("before {reason}"),
        (BackupKind::Automatic, None) => "automatic".to_owned(),
        (BackupKind::Manual, _) => "manual".to_owned(),
        (BackupKind::Daily, _) => "daily".to_owned(),
    };
    format!(
        "{}  {:<16} {:>9}  {}",
        backup
            .created_at
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S"),
        kind,
        human_size(backup.size_bytes),
        backup.file_name()
    )
}

fn backup_dir_label(db: &Db) -> String {
    db.backup_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "(in-memory database)".into())
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn db_in(dir: &std::path::Path) -> Db {
        let mut db = Db::open(&dir.join("traz.db")).await.unwrap();
        db.config.embeddings_enabled = false;
        db.config.backup_keep = 5;
        db
    }

    async fn add(db: &Db, title: &str) -> i64 {
        db.insert_event(&traz_core::Event::new(
            "cli".into(),
            "note".into(),
            title.into(),
            None,
            None,
            None,
        ))
        .await
        .unwrap()
    }

    #[test]
    fn sizes_are_human_readable() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024 + 1024 * 512), "5.5 MB");
    }

    #[tokio::test]
    async fn restore_without_a_terminal_or_yes_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_in(tmp.path()).await;
        add(&db, "old").await;
        let backup = db.backup().await.unwrap();
        add(&db, "new").await;

        let err = run_restore(&db, &backup.file_name(), Confirmation::Unavailable)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("--yes"), "{err}");
        assert_eq!(db.count_events().await.unwrap(), 2);
        assert_eq!(db.backups().unwrap().len(), 1, "no safety backup taken");
    }

    #[tokio::test]
    async fn declining_the_prompt_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_in(tmp.path()).await;
        add(&db, "old").await;
        let backup = db.backup().await.unwrap();
        add(&db, "new").await;

        let asked = std::cell::Cell::new(None);
        let no = |prompt: &str| {
            asked.set(Some(prompt.to_owned()));
            false
        };
        let restored = run_restore(&db, &backup.file_name(), Confirmation::Ask(&no))
            .await
            .unwrap();
        assert!(!restored);
        assert_eq!(
            asked.take().unwrap(),
            "  Replace the current 2 event(s) with the backup's 1?"
        );
        assert_eq!(db.count_events().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn confirmed_restore_replaces_memory() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_in(tmp.path()).await;
        add(&db, "old").await;
        let backup = db.backup().await.unwrap();
        add(&db, "new").await;

        let yes = |_: &str| true;
        assert!(
            run_restore(&db, &backup.file_name(), Confirmation::Ask(&yes))
                .await
                .unwrap()
        );
        assert_eq!(db.count_events().await.unwrap(), 1);
        assert!(
            db.backups()
                .unwrap()
                .iter()
                .any(|b| b.reason.as_deref() == Some("restore")),
            "the replaced memory was backed up"
        );
    }

    #[tokio::test]
    async fn unknown_backup_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_in(tmp.path()).await;
        let err = run_restore(&db, "nope.db", Confirmation::Given)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("traz backup --list"), "{err}");
    }
}
