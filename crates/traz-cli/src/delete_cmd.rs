//! The commands that delete events: `delete`, `undo`, `rewind`, `rollback`,
//! `rollup` and `compress`.
//!
//! Each one lists the events it would delete and asks first, unless `--yes`
//! was given. It then deletes exactly the events it listed: if memory changed
//! while it was asking, it deletes nothing and says so.
//!
//! Every function returns whether it went ahead, which is `false` when the
//! user said no or there was no such event.

use anyhow::Result;
use traz_core::EventOwner;
use traz_db::{Db, RewindOutcome, RewindScope, RollupError, RollupScope, describe_branch};

use crate::CLI_TOOL;
use crate::confirm::Confirmation;
use crate::display::{print_empty, print_event_line, print_info, print_success, print_warning};

/// Most events listed before asking. The others are only counted.
const MAX_LISTED: usize = 20;

/// Say with `heading` what is about to happen to the events `ids`
/// (ascending), list them, and ask `question`. Returns whether to go ahead.
///
/// With `--yes`, or when there is nothing to delete, it shows and asks
/// nothing. Without a terminal it shows them and fails.
async fn confirmed(
    db: &Db,
    heading: &str,
    ids: &[i64],
    question: &str,
    confirmation: &Confirmation<'_>,
) -> Result<bool> {
    if matches!(confirmation, Confirmation::Given) || ids.is_empty() {
        return Ok(true);
    }
    print_info(heading);
    let (events, more) = db.newest_of(ids, MAX_LISTED).await?;
    for event in &events {
        print_event_line(event);
    }
    if let Some(more) = more {
        println!("    {more}");
    }
    if db.config.backup_keep == 0 {
        print_warning("Automatic backups are off (backup_keep = 0), so this cannot be undone.");
    }

    let yes = match confirmation {
        Confirmation::Given => true,
        Confirmation::Ask(ask) => ask(&format!("  {question}")),
        Confirmation::Unavailable => anyhow::bail!(
            "Refusing to delete without confirmation: input is not a terminal. \
             Re-run with --yes to go ahead; nothing was deleted"
        ),
    };
    if !yes {
        print_info("Cancelled. Nothing was deleted.");
    }
    Ok(yes)
}

/// `traz delete <id> [--yes]`.
pub async fn run_delete(db: &Db, id: i64, confirmation: Confirmation<'_>) -> Result<bool> {
    if db.get_event(id).await?.is_none() {
        print_empty(&format!("Event #{id} not found."));
        return Ok(false);
    }
    let question = format!("Delete event #{id}?");
    if !confirmed(
        db,
        "This event will be deleted:",
        &[id],
        &question,
        &confirmation,
    )
    .await?
    {
        return Ok(false);
    }
    // IDs are never reused, so this is the event that was shown.
    if !db.delete_event(id).await? {
        print_empty(&format!("Event #{id} not found."));
        return Ok(false);
    }
    print_success(&format!("Event #{id} deleted."));
    Ok(true)
}

/// `traz undo [--yes]`: delete the latest event.
pub async fn run_undo(db: &Db, confirmation: Confirmation<'_>) -> Result<bool> {
    let Some(id) = db.get_last_event_id().await? else {
        print_empty("No events to undo.");
        return Ok(false);
    };
    let event = db.get_event(id).await?;
    let question = format!("Delete event #{id}?");
    if !confirmed(
        db,
        "The latest event will be deleted:",
        &[id],
        &question,
        &confirmation,
    )
    .await?
    {
        return Ok(false);
    }
    // The event that was shown, even if a newer one has been added since.
    if !db.delete_event(id).await? {
        print_empty(&format!("Event #{id} not found."));
        return Ok(false);
    }
    match event {
        Some(e) => print_success(&format!("Undone event #{id}: \"{}\" [{}]", e.title, e.tool)),
        None => print_success(&format!("Undone event #{id}.")),
    }
    Ok(true)
}

/// `traz rewind <id> [--all-branches] [--yes]`.
pub async fn run_rewind(
    db: &Db,
    id: i64,
    scope: RewindScope<'_>,
    confirmation: Confirmation<'_>,
) -> Result<bool> {
    let outcome = if let Confirmation::Given = confirmation {
        db.rewind_to(id, scope).await?
    } else {
        let preview = db.preview_rewind(id, scope).await?;
        let count = preview.event_count();
        let heading = format!(
            "Rewinding to event #{id} {} deletes {count} later event(s), from every tool and agent:",
            rewind_scope_label(scope)
        );
        let question = format!("Delete these {count} event(s)?");
        if !confirmed(db, &heading, preview.event_ids(), &question, &confirmation).await? {
            return Ok(false);
        }
        db.rewind_previewed(&preview).await?
    };
    print_rewind_outcome(&outcome, scope);
    Ok(true)
}

/// Where a rewind applies: a branch, or every branch.
fn rewind_scope_label(scope: RewindScope<'_>) -> String {
    match scope {
        RewindScope::Branch(branch) => describe_branch(branch),
        RewindScope::AllBranches => "on every branch".to_string(),
    }
}

fn print_rewind_outcome(outcome: &RewindOutcome, scope: RewindScope<'_>) {
    let label = rewind_scope_label(scope);
    let kept = match scope {
        RewindScope::Branch(_) => " Events on other branches were kept.",
        RewindScope::AllBranches => "",
    };
    if outcome.deleted_events > 0 {
        print_success(&format!(
            "Rewound to event #{} {}. Deleted {} later event(s).{}",
            outcome.anchor_id, label, outcome.deleted_events, kept
        ));
    } else {
        print_info(&format!(
            "Already at event #{} {}. Nothing was deleted.",
            outcome.anchor_id, label
        ));
    }
}

/// `traz rollback [--tool <tool>] [--agent-id <id>] [--yes]`.
pub async fn run_rollback(
    db: &Db,
    owner: &EventOwner,
    branch: Option<&str>,
    confirmation: Confirmation<'_>,
) -> Result<bool> {
    let place = describe_branch(branch);
    let outcome = if let Confirmation::Given = confirmation {
        db.rollback_to_checkpoint(owner, branch).await?
    } else {
        let preview = db.preview_rollback(owner, branch).await?;
        let count = preview.event_ids().len();
        let heading = format!(
            "Rolling {owner} back to checkpoint #{} {place} deletes {count} of its event(s):",
            preview.checkpoint_id()
        );
        let question = format!("Delete these {count} event(s)?");
        if !confirmed(db, &heading, preview.event_ids(), &question, &confirmation).await? {
            return Ok(false);
        }
        db.rollback_previewed(&preview).await?
    };
    if outcome.deleted_events > 0 {
        print_success(&format!(
            "Rolled back {} to checkpoint #{} {}. Deleted {} of its events; \
             other tools' and agents' events were kept.",
            owner, outcome.checkpoint_id, place, outcome.deleted_events
        ));
    } else {
        print_info(&format!(
            "{} is already at checkpoint #{} {}. Nothing was deleted.",
            owner, outcome.checkpoint_id, place
        ));
    }
    Ok(true)
}

/// `traz rollup`: roll up `agent_id` of `target_tool` (or of the only tool
/// that has events for it) on `branch`, with the summary owned by `cli`.
pub async fn run_rollup(
    db: &Db,
    agent_id: &str,
    target_tool: Option<&str>,
    summary: &str,
    branch: Option<&str>,
    confirmation: Confirmation<'_>,
) -> Result<bool> {
    let scope = match target_tool.map(str::trim) {
        Some("") => anyhow::bail!("--target-tool must not be empty"),
        Some(tool) => RollupScope::Exact { tool, agent_id },
        None => RollupScope::UniqueTool { agent_id },
    };
    traz_db::check_rollup_summary(summary)?;
    let author = EventOwner::new(CLI_TOOL);
    let outcome = if let Confirmation::Given = confirmation {
        db.rollup_agent_memory(scope, branch, summary, &author)
            .await
            .map_err(name_the_flag)?
    } else {
        let preview = db
            .preview_rollup(scope, branch, &author)
            .await
            .map_err(name_the_flag)?;
        let count = preview.event_ids().len();
        let heading = format!(
            "Rolling up '{}/{agent_id}' {} replaces {count} event(s) with one summary:",
            preview.tool(),
            describe_branch(branch)
        );
        let question = format!("Replace these {count} event(s)?");
        if !confirmed(db, &heading, preview.event_ids(), &question, &confirmation).await? {
            return Ok(false);
        }
        db.rollup_previewed(&preview, summary, &author).await?
    };
    print_success(&format!(
        "Rolled up {} events of '{}/{}' into summary event #{} (checkpoints kept).",
        outcome.rolled_up_events, outcome.rolled_up_tool, agent_id, outcome.summary_event_id
    ));
    Ok(true)
}

/// Say which flag chooses between the tools of an ambiguous rollup.
fn name_the_flag(e: anyhow::Error) -> anyhow::Error {
    match e.downcast_ref::<RollupError>() {
        Some(RollupError::AmbiguousTarget { .. }) => {
            e.context("Pass --target-tool <tool> to choose which tool's subagent to roll up")
        }
        _ => e,
    }
}

/// `traz compress [--days <days>] --summary <summary> [--yes]`.
pub async fn run_compress(
    db: &Db,
    days: u32,
    summary: &str,
    confirmation: Confirmation<'_>,
) -> Result<bool> {
    let summary = traz_db::check_compress_summary(summary)?;
    let outcome = if let Confirmation::Given = confirmation {
        db.compress_events(days, summary).await?
    } else {
        let preview = db.preview_compress(days).await?;
        let count = preview.event_count();
        let heading = format!(
            "Compressing replaces {count} event(s) older than {days} days, on every branch and \
             from every tool, with one summary:"
        );
        let question = format!("Replace these {count} event(s)?");
        if !confirmed(db, &heading, preview.event_ids(), &question, &confirmation).await? {
            return Ok(false);
        }
        db.compress_previewed(&preview, Some(summary)).await?
    };
    match outcome.epoch_event_id {
        Some(epoch) => print_success(&format!(
            "Compressed {} events older than {} days into epoch event #{}. {}",
            outcome.compressed_events,
            days,
            epoch,
            if outcome.backup.is_some() {
                "A backup was taken first (`traz restore` undoes this)."
            } else {
                "Automatic backups are off, so no backup was taken."
            }
        )),
        None => print_info(&format!(
            "No events older than {days} days found. Nothing was compressed."
        )),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use traz_core::Event;

    const MAIN: Option<&str> = Some("main");
    const COMMANDS: [&str; 6] = ["delete", "undo", "rewind", "rollback", "rollup", "compress"];

    fn note(tool: &str, title: &str) -> Event {
        Event::new(tool.into(), "note".into(), title.into(), None, None, None)
            .with_branch(MAIN.map(str::to_owned))
    }

    fn old_note(title: &str) -> Event {
        let mut event = note("git", title);
        event.timestamp = chrono::Utc::now() - chrono::Duration::days(60);
        event
    }

    async fn db_in(dir: &std::path::Path) -> Db {
        let mut db = Db::open(&dir.join("traz.db")).await.unwrap();
        db.config.embeddings_enabled = false;
        db.config.backup_keep = 5;
        db
    }

    /// Two events for each command to delete: old ones for `compress`, then a
    /// checkpoint (event #3), the CLI's own notes and a subagent's.
    async fn seeded(dir: &std::path::Path) -> Db {
        let db = db_in(dir).await;
        for title in ["old a", "old b"] {
            db.insert_event(&old_note(title)).await.unwrap();
        }
        let cli = EventOwner::new(CLI_TOOL);
        let checkpoint = db.mark_checkpoint(MAIN, Some("cp".into()), &cli).await;
        assert_eq!(checkpoint.unwrap(), 3);
        for title in ["sub a", "sub b"] {
            let event = note("cursor", title).with_agent("planner".into());
            db.insert_event(&event).await.unwrap();
        }
        for title in ["cli a", "cli b"] {
            db.insert_event(&note(CLI_TOOL, title)).await.unwrap();
        }
        db
    }

    async fn run(db: &Db, command: &str, confirmation: Confirmation<'_>) -> Result<bool> {
        match command {
            "delete" => run_delete(db, 6, confirmation).await,
            "undo" => run_undo(db, confirmation).await,
            "rewind" => run_rewind(db, 3, RewindScope::Branch(MAIN), confirmation).await,
            "rollback" => run_rollback(db, &EventOwner::new(CLI_TOOL), MAIN, confirmation).await,
            "rollup" => run_rollup(db, "planner", None, "Planned", MAIN, confirmation).await,
            "compress" => run_compress(db, 30, "Old work", confirmation).await,
            other => panic!("unknown command {other}"),
        }
    }

    /// The titles left, oldest first, without the summaries that a rollup or
    /// compress adds.
    async fn notes_left(db: &Db) -> Vec<String> {
        let mut events = db.get_all_events().await.unwrap();
        events.sort_by_key(|e| e.id);
        events
            .into_iter()
            .filter(|e| e.event_type != "summary" && e.event_type != "epoch")
            .map(|e| e.title)
            .collect()
    }

    const ALL: [&str; 7] = ["old a", "old b", "cp", "sub a", "sub b", "cli a", "cli b"];

    /// What each command leaves when it goes ahead.
    fn expected_left(command: &str) -> Vec<&'static str> {
        let gone: &[&str] = match command {
            "delete" => &["cli a"],
            "undo" => &["cli b"],
            "rewind" => &["sub a", "sub b", "cli a", "cli b"],
            "rollback" => &["cli a", "cli b"],
            "rollup" => &["sub a", "sub b"],
            "compress" => &["old a", "old b"],
            other => panic!("unknown command {other}"),
        };
        ALL.into_iter().filter(|t| !gone.contains(t)).collect()
    }

    #[tokio::test]
    async fn saying_no_deletes_nothing() {
        for command in COMMANDS {
            let tmp = tempfile::tempdir().unwrap();
            let db = seeded(tmp.path()).await;
            let asked = RefCell::new(Vec::new());
            let no = |question: &str| {
                asked.borrow_mut().push(question.trim().to_owned());
                false
            };
            let went_ahead = run(&db, command, Confirmation::Ask(&no)).await.unwrap();
            assert!(!went_ahead, "{command}");
            assert_eq!(notes_left(&db).await, ALL, "{command}");
            assert!(db.backups().unwrap().is_empty(), "{command}");
            let question = match command {
                "delete" => "Delete event #6?",
                "undo" => "Delete event #7?",
                "rewind" => "Delete these 4 event(s)?",
                "rollback" => "Delete these 2 event(s)?",
                _ => "Replace these 2 event(s)?",
            };
            assert_eq!(asked.into_inner(), [question], "{command}");
        }
    }

    #[tokio::test]
    async fn without_a_terminal_or_yes_nothing_is_deleted() {
        for command in COMMANDS {
            let tmp = tempfile::tempdir().unwrap();
            let db = seeded(tmp.path()).await;
            let err = run(&db, command, Confirmation::Unavailable)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("--yes"), "{command}: {err}");
            assert_eq!(notes_left(&db).await, ALL, "{command}");
            assert!(db.backups().unwrap().is_empty(), "{command}");
        }
    }

    #[tokio::test]
    async fn yes_deletes_whether_typed_or_given_as_a_flag() {
        let typed = |_: &str| true;
        for command in COMMANDS {
            for confirmation in [Confirmation::Given, Confirmation::Ask(&typed)] {
                let tmp = tempfile::tempdir().unwrap();
                let db = seeded(tmp.path()).await;
                assert!(run(&db, command, confirmation).await.unwrap(), "{command}");
                assert_eq!(notes_left(&db).await, expected_left(command), "{command}");
                assert_eq!(db.backups().unwrap().len(), 1, "{command}");
            }
        }
    }

    /// Another process, such as a hook or `traz mcp`, can add events while the
    /// question is on the screen. They were never shown, so they must stay.
    #[tokio::test]
    async fn events_added_while_asking_are_never_deleted() {
        for command in ["rewind", "rollback", "rollup", "compress"] {
            let tmp = tempfile::tempdir().unwrap();
            let db = seeded(tmp.path()).await;
            let late = match command {
                "compress" => old_note("late"),
                "rollup" => note("cursor", "late").with_agent("planner".into()),
                _ => note(CLI_TOOL, "late"),
            };
            let dir = tmp.path().to_owned();
            let yes_after_a_write = |_: &str| {
                let (dir, late) = (dir.clone(), late.clone());
                std::thread::spawn(move || {
                    let runtime = tokio::runtime::Runtime::new().unwrap();
                    runtime.block_on(async {
                        db_in(&dir).await.insert_event(&late).await.unwrap();
                    });
                })
                .join()
                .unwrap();
                true
            };
            let err = run(&db, command, Confirmation::Ask(&yes_after_a_write))
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("Memory changed"),
                "{command}: {err}"
            );
            let mut all = ALL.to_vec();
            all.push("late");
            assert_eq!(notes_left(&db).await, all, "{command}");
        }
    }

    #[tokio::test]
    async fn nothing_to_delete_asks_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_in(tmp.path()).await;
        let never = |question: &str| -> bool { panic!("asked: {question}") };
        let ask = || Confirmation::Ask(&never);

        assert!(!run_undo(&db, ask()).await.unwrap());
        assert!(!run_delete(&db, 42, ask()).await.unwrap());
        let cli = EventOwner::new(CLI_TOOL);
        let checkpoint = db.mark_checkpoint(MAIN, None, &cli).await.unwrap();
        run_rollback(&db, &cli, MAIN, ask()).await.unwrap();
        run_rewind(&db, checkpoint, RewindScope::Branch(MAIN), ask())
            .await
            .unwrap();
        run_compress(&db, 30, "s", ask()).await.unwrap();
        // Problems are reported before anything is shown or asked.
        assert!(run_compress(&db, 30, " ", ask()).await.is_err());
        assert!(
            run_rollup(&db, "planner", None, " ", MAIN, ask())
                .await
                .is_err()
        );
        assert_eq!(db.count_events().await.unwrap(), 1);
    }

    #[test]
    fn rewind_scope_labels() {
        assert_eq!(
            rewind_scope_label(RewindScope::Branch(Some("feature-a"))),
            "on branch 'feature-a'"
        );
        assert_eq!(
            rewind_scope_label(RewindScope::Branch(None)),
            "outside a git branch"
        );
        assert_eq!(
            rewind_scope_label(RewindScope::AllBranches),
            "on every branch"
        );
    }

    async fn rollup_db() -> (tempfile::TempDir, Db) {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_in(tmp.path()).await;
        for tool in ["cursor", "claude-code"] {
            let event = note(tool, &format!("{tool} sub")).with_agent("planner".into());
            db.insert_event(&event).await.unwrap();
        }
        (tmp, db)
    }

    #[tokio::test]
    async fn rollup_targets_another_tool_and_is_owned_by_cli() {
        let (_tmp, db) = rollup_db().await;
        let summary = "Cursor planner done";
        run_rollup(
            &db,
            "planner",
            Some(" cursor "),
            summary,
            MAIN,
            Confirmation::Given,
        )
        .await
        .unwrap();

        let id = db.get_last_event_id().await.unwrap().unwrap();
        let summary = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(summary.tool, CLI_TOOL);
        let metadata = summary.metadata.unwrap();
        assert_eq!(metadata["rolled_up_tool"], "cursor");
        assert_eq!(metadata["rolled_up_events"], 1);
        assert_eq!(notes_left(&db).await, ["claude-code sub"]);
    }

    #[tokio::test]
    async fn ambiguous_rollup_asks_for_the_target_tool() {
        let (_tmp, db) = rollup_db().await;
        for confirmation in [Confirmation::Given, Confirmation::Unavailable] {
            let err = run_rollup(&db, "planner", None, "s", MAIN, confirmation)
                .await
                .unwrap_err();
            let msg = format!("{err:#}");
            assert!(msg.contains("--target-tool"), "{msg}");
            assert!(
                msg.contains("claude-code") && msg.contains("cursor"),
                "{msg}"
            );
            assert!(matches!(
                err.downcast_ref::<RollupError>(),
                Some(RollupError::AmbiguousTarget { .. })
            ));
        }
        let blank = run_rollup(&db, "planner", Some("  "), "s", MAIN, Confirmation::Given);
        assert!(blank.await.is_err());
        assert_eq!(notes_left(&db).await.len(), 2, "nothing deleted");
    }

    #[tokio::test]
    async fn rollup_infers_the_only_matching_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_in(tmp.path()).await;
        let mut event = note("cursor", "only").with_agent("planner".into());
        event.branch_name = None;
        db.insert_event(&event).await.unwrap();

        // Outside git (no branch) the rollup matches only events with no branch.
        run_rollup(&db, "planner", None, "s", None, Confirmation::Given)
            .await
            .unwrap();
        assert!(notes_left(&db).await.is_empty());
    }
}
