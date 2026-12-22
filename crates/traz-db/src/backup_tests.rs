//! Backup and restore against real database files (in-memory databases have
//! no backups).

use std::path::PathBuf;

use traz_core::{Event, EventOwner};

use crate::{BackupError, BackupKind, Db, RewindScope, RollupScope, SearchFilters};

/// A database in its own temporary folder, removed on drop.
struct TestDb {
    /// Always `Some` until dropped: the database must be closed before its
    /// folder can be removed on Windows.
    db: Option<Db>,
    dir: PathBuf,
}

impl Drop for TestDb {
    fn drop(&mut self) {
        drop(self.db.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl std::ops::Deref for TestDb {
    type Target = Db;
    fn deref(&self) -> &Db {
        self.db.as_ref().expect("open")
    }
}

impl std::ops::DerefMut for TestDb {
    fn deref_mut(&mut self) -> &mut Db {
        self.db.as_mut().expect("open")
    }
}

async fn test_db() -> TestDb {
    let dir = std::env::temp_dir().join(format!("traz_backup_test_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut db = Db::open(&dir.join("traz.db")).await.unwrap();
    db.config.embeddings_enabled = false;
    db.config.backup_keep = traz_core::config::DEFAULT_BACKUP_KEEP;
    TestDb { db: Some(db), dir }
}

fn event(tool: &str, title: &str) -> Event {
    Event::new(
        tool.into(),
        "note".into(),
        title.into(),
        Some(format!("{title} details")),
        Some(vec!["src/lib.rs".into()]),
        None,
    )
}

async fn add(db: &Db, tool: &str, title: &str) -> i64 {
    db.insert_event(&event(tool, title)).await.unwrap()
}

/// An embedding row, written directly (the model is not loaded in tests).
async fn add_embedding(db: &Db, event_id: i64, byte: u8) {
    db.conn
        .execute(
            "INSERT INTO event_embeddings (event_id, vector, model_version, created_at) \
             VALUES (?1, ?2, 'test-model', '2026-12-20T00:00:00Z')",
            libsql::params![event_id, vec![byte; 16]],
        )
        .await
        .unwrap();
}

/// Every event as (id, title, parent), in id order.
async fn events(db: &Db) -> Vec<(i64, String, Option<i64>)> {
    let mut rows = db
        .conn
        .query(
            "SELECT id, title, parent_event_id FROM events ORDER BY id",
            (),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        out.push((
            row.get(0).unwrap(),
            row.get(1).unwrap(),
            row.get(2).unwrap(),
        ));
    }
    out
}

/// Every embedding as (event_id, vector).
async fn embeddings(db: &Db) -> Vec<(i64, Vec<u8>)> {
    let mut rows = db
        .conn
        .query(
            "SELECT event_id, vector FROM event_embeddings ORDER BY event_id",
            (),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        out.push((row.get(0).unwrap(), row.get(1).unwrap()));
    }
    out
}

async fn search_ids(db: &Db, query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = db
        .search_events(query, &SearchFilters::default(), 50)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|e| e.id)
        .collect();
    ids.sort_unstable();
    ids
}

fn automatic(db: &Db) -> Vec<String> {
    db.backups()
        .unwrap()
        .into_iter()
        .filter(|b| b.kind == BackupKind::Automatic)
        .map(|b| b.file_name())
        .collect()
}

fn reasons(db: &Db) -> Vec<String> {
    db.backups()
        .unwrap()
        .into_iter()
        .filter_map(|b| b.reason)
        .collect()
}

/// Acceptance (#35): rollback, then restore the automatic backup it took:
/// every deleted event is back, with its embedding, and found by search.
#[tokio::test]
async fn restore_after_rollback_brings_back_events_embeddings_and_search() {
    let db = test_db().await;
    let cli = EventOwner::new("cli");
    let kept = add(&db, "cli", "kept before checkpoint").await;
    add_embedding(&db, kept, 1).await;
    db.mark_checkpoint(None, Some("cp".into()), &cli)
        .await
        .unwrap();
    let lost_a = add(&db, "cli", "zebracorn migration").await;
    add_embedding(&db, lost_a, 2).await;
    let lost_b = add(&db, "cli", "zebracorn rollout").await;
    add_embedding(&db, lost_b, 3).await;

    let before_events = events(&db).await;
    let before_embeddings = embeddings(&db).await;
    assert_eq!(search_ids(&db, "zebracorn").await, vec![lost_a, lost_b]);

    let outcome = db.rollback_to_checkpoint(&cli, None).await.unwrap();
    assert_eq!(outcome.deleted_events, 2);
    assert!(search_ids(&db, "zebracorn").await.is_empty());
    assert_eq!(embeddings(&db).await.len(), 1);

    let backups = db.backups().unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].reason.as_deref(), Some("rollback"));

    let restored = db.restore_backup(&backups[0].path).await.unwrap();
    assert_eq!(restored.restored_events, before_events.len() as u64);
    assert_eq!(restored.restored_embeddings, 3);
    assert_eq!(restored.replaced_events, before_events.len() as u64 - 2);

    assert_eq!(events(&db).await, before_events);
    assert_eq!(embeddings(&db).await, before_embeddings);
    assert_eq!(search_ids(&db, "zebracorn").await, vec![lost_a, lost_b]);
    // The index is rebuilt for every row, not just the restored ones.
    assert_eq!(search_ids(&db, "kept").await, vec![kept]);
}

/// Acceptance (#35): with the default of 5, a 6th automatic backup removes
/// the oldest. Manual backups and unrelated files are never removed.
#[tokio::test]
async fn sixth_automatic_backup_removes_the_oldest() {
    let db = test_db().await;
    let manual = db.backup().await.unwrap();
    let dir = db.backup_dir().unwrap();
    std::fs::write(dir.join("notes.txt"), "keep me").unwrap();

    let mut made = Vec::new();
    for i in 0..6 {
        let id = add(&db, "cli", &format!("event {i}")).await;
        assert!(db.delete_event(id).await.unwrap());
        let newest = automatic(&db).into_iter().next().unwrap();
        made.push(newest);
    }

    let mut expected: Vec<String> = made[1..].to_vec();
    expected.reverse();
    assert_eq!(automatic(&db), expected, "newest first, oldest removed");
    assert!(!dir.join(&made[0]).exists());
    assert!(manual.path.exists(), "manual backups are not rotated");
    assert!(
        dir.join("notes.txt").exists(),
        "other files are not touched"
    );
}

#[tokio::test]
async fn retention_follows_backup_keep() {
    let mut db = test_db().await;
    db.config.backup_keep = 2;
    for i in 0..4 {
        let id = add(&db, "cli", &format!("event {i}")).await;
        db.delete_event(id).await.unwrap();
    }
    assert_eq!(automatic(&db).len(), 2);
}

/// Each delete path backs up first, and the backup holds what it deleted.
#[tokio::test]
async fn every_delete_path_backs_up_first() {
    let db = test_db().await;
    let cli = EventOwner::new("cli");

    // delete
    let doomed = add(&db, "cli", "deleted by delete").await;
    db.delete_event(doomed).await.unwrap();

    // rollback
    db.mark_checkpoint(None, None, &cli).await.unwrap();
    add(&db, "cli", "deleted by rollback").await;
    db.rollback_to_checkpoint(&cli, None).await.unwrap();

    // rewind
    let anchor = add(&db, "cli", "rewind anchor").await;
    add(&db, "cli", "deleted by rewind").await;
    db.rewind_to(anchor, RewindScope::Branch(None))
        .await
        .unwrap();

    // rewind confirmed from a preview (the TUI path)
    add(&db, "cli", "deleted by previewed rewind").await;
    let preview = db
        .preview_rewind(anchor, RewindScope::Branch(None))
        .await
        .unwrap();
    db.rewind_previewed(&preview).await.unwrap();

    // rollup
    let sub = event("cursor", "deleted by rollup").with_agent("sub-1".into());
    db.insert_event(&sub).await.unwrap();
    db.rollup_agent_memory(
        RollupScope::Exact {
            tool: "cursor",
            agent_id: "sub-1",
        },
        None,
        "rolled up",
        &cli,
    )
    .await
    .unwrap();

    // compress
    let old = Event::new(
        "cli".into(),
        "note".into(),
        "deleted by compress".into(),
        None,
        None,
        Some(chrono::Utc::now() - chrono::Duration::days(30)),
    );
    db.insert_event(&old).await.unwrap();
    let compressed = db.compress_events(14, "old work").await.unwrap();
    assert!(compressed.backup.as_ref().is_some_and(|p| p.exists()));

    // Six backups were taken; retention (5) has removed the first, from
    // the single delete.
    let mut got = reasons(&db);
    got.reverse();
    assert_eq!(got, ["rollback", "rewind", "rewind", "rollup", "compress"]);

    // Each backup holds the event its operation then deleted.
    let expected = [
        "deleted by compress",
        "deleted by rollup",
        "deleted by previewed rewind",
        "deleted by rewind",
        "deleted by rollback",
    ];
    for (backup, title) in db.backups().unwrap().iter().zip(expected) {
        let copy = test_db().await;
        copy.restore_backup(&backup.path).await.unwrap();
        let titles: Vec<String> = events(&copy).await.into_iter().map(|e| e.1).collect();
        assert!(
            titles.iter().any(|t| t == title),
            "{}: {titles:?}",
            backup.file_name()
        );
    }
    assert!(
        !events(&db)
            .await
            .iter()
            .any(|e| e.1.starts_with("deleted by"))
    );
}

/// Showing what would be deleted takes no backup: a few dry runs would
/// otherwise push every useful backup out of the retention window.
#[tokio::test]
async fn previews_take_no_backup() {
    let db = test_db().await;
    let cli = EventOwner::new("cli");
    let sub = cli.clone().with_agent(Some("sub".into()));
    let checkpoint = db.mark_checkpoint(None, None, &cli).await.unwrap();
    add(&db, "cli", "after").await;
    db.mark_checkpoint(None, None, &sub).await.unwrap();
    db.insert_event(&event("cli", "sub work").with_agent("sub".into()))
        .await
        .unwrap();

    let rollback = db.preview_rollback(&cli, None).await.unwrap();
    assert_eq!(rollback.event_ids().len(), 1);
    let scope = RollupScope::Exact {
        tool: "cli",
        agent_id: "sub",
    };
    let rollup = db.preview_rollup(scope, None, &cli).await.unwrap();
    assert_eq!(rollup.event_ids().len(), 1);
    let rewind = db
        .preview_rewind(checkpoint, RewindScope::Branch(None))
        .await
        .unwrap();
    assert_eq!(rewind.event_ids().len(), 3);
    db.preview_compress(0).await.unwrap();
    assert!(db.backups().unwrap().is_empty());

    // Refusing a confirmation that no longer matches takes none either.
    add(&db, "cli", "meanwhile").await;
    assert!(db.rollback_previewed(&rollback).await.is_err());
    assert!(db.rewind_previewed(&rewind).await.is_err());
    assert!(db.backups().unwrap().is_empty());

    // Going ahead does.
    db.rollup_previewed(&rollup, "done", &cli).await.unwrap();
    assert_eq!(db.backups().unwrap().len(), 1);
}

/// A delete that removes nothing takes no backup, so it cannot push a
/// useful backup out of the retention window.
#[tokio::test]
async fn deletes_that_remove_nothing_take_no_backup() {
    let db = test_db().await;
    let cli = EventOwner::new("cli");
    let anchor = add(&db, "cli", "only event").await;
    db.mark_checkpoint(None, None, &cli).await.unwrap();

    assert!(!db.delete_event(9_999).await.unwrap());
    assert_eq!(
        db.rollback_to_checkpoint(&cli, None)
            .await
            .unwrap()
            .deleted_events,
        0
    );
    let checkpoint = db.get_last_event_id().await.unwrap().unwrap();
    db.rewind_to(checkpoint, RewindScope::Branch(None))
        .await
        .unwrap();
    assert_eq!(
        db.compress_events(14, "nothing")
            .await
            .unwrap()
            .compressed_events,
        0
    );
    // Refused rollups and rewinds delete nothing either.
    assert!(
        db.rollup_agent_memory(
            RollupScope::UniqueTool { agent_id: "nobody" },
            None,
            "s",
            &cli
        )
        .await
        .is_err()
    );
    assert!(
        db.rewind_to(anchor + 100, RewindScope::Branch(None))
            .await
            .is_err()
    );

    assert!(db.backups().unwrap().is_empty());
}

#[tokio::test]
async fn backup_keep_zero_turns_automatic_backups_off() {
    let mut db = test_db().await;
    db.config.backup_keep = 0;
    let id = add(&db, "cli", "event").await;
    assert!(db.delete_event(id).await.unwrap());
    assert!(db.backups().unwrap().is_empty());
    // Manual backups still work.
    db.backup().await.unwrap();
    assert_eq!(db.backups().unwrap().len(), 1);
}

/// If the backup cannot be written, nothing is deleted.
#[tokio::test]
async fn failed_backup_aborts_the_delete() {
    let db = test_db().await;
    let cli = EventOwner::new("cli");
    db.mark_checkpoint(None, None, &cli).await.unwrap();
    let id = add(&db, "cli", "must survive").await;
    // A file where the backup folder should be makes every backup fail.
    std::fs::write(db.backup_dir().unwrap(), "not a folder").unwrap();
    let before = events(&db).await;

    let err = db.delete_event(id).await.unwrap_err();
    assert!(
        format!("{err:#}").contains("nothing was deleted"),
        "{err:#}"
    );
    let err = db.rollback_to_checkpoint(&cli, None).await.unwrap_err();
    assert!(format!("{err:#}").contains("before rollback"), "{err:#}");
    assert!(
        db.rewind_to(before[0].0, RewindScope::Branch(None))
            .await
            .is_err()
    );
    assert_eq!(events(&db).await, before);
}

/// Deleting one event re-links its children to its parent instead of
/// leaving them pointing at a deleted event.
#[tokio::test]
async fn delete_event_relinks_children() {
    let db = test_db().await;
    let a = add(&db, "cli", "a").await;
    let b = add(&db, "cli", "b").await;
    let c = add(&db, "cli", "c").await;
    assert_eq!(events(&db).await[2].2, Some(b), "c is b's child");

    assert!(db.delete_event(b).await.unwrap());
    assert_eq!(
        events(&db).await,
        vec![(a, "a".into(), None), (c, "c".into(), Some(a))]
    );
}

/// Make `n` automatic backups by deleting `n` events, returning their paths
/// oldest first.
async fn fill_retention(db: &Db, n: usize) -> Vec<PathBuf> {
    for i in 0..n {
        let id = add(db, "cli", &format!("filler {i}")).await;
        db.delete_event(id).await.unwrap();
    }
    let mut paths: Vec<PathBuf> = db
        .backups()
        .unwrap()
        .into_iter()
        .filter(|b| b.kind == BackupKind::Automatic)
        .map(|b| b.path)
        .collect();
    paths.reverse();
    assert_eq!(paths.len(), n);
    paths
}

/// Review of #54, P1: with retention full, restoring the oldest backup must
/// not delete it, so it can be restored again.
#[tokio::test]
async fn restoring_the_oldest_backup_keeps_it() {
    let db = test_db().await;
    let backups = fill_retention(&db, 5).await;
    let oldest = &backups[0];

    db.restore_backup(oldest).await.unwrap();
    assert!(oldest.exists(), "the restored backup was pruned");
    // Restoring it again still works.
    db.restore_backup(oldest).await.unwrap();
    assert!(oldest.exists());
}

/// Review of #54, P1: a failed operation removes no backup, and leaves none
/// of its own behind.
#[tokio::test]
async fn a_failed_restore_removes_no_backup() {
    let db = test_db().await;
    add(&db, "cli", "current").await;
    let backups = fill_retention(&db, 5).await;
    let before = events(&db).await;

    // A NULL title passes the checks but violates NOT NULL on insert, so the
    // restore fails inside its transaction, after the safety backup.
    let bad = db.backup_dir().unwrap().join("bad.db");
    {
        let legacy = libsql::Builder::new_local(bad.to_str().unwrap())
            .build()
            .await
            .unwrap();
        legacy
            .connect()
            .unwrap()
            .execute_batch(
                "CREATE TABLE events (id INTEGER PRIMARY KEY, tool TEXT, type TEXT, \
                   title TEXT, timestamp TEXT);
                 INSERT INTO events VALUES (1, 'cli', 'note', NULL, '2026-01-01T00:00:00Z');",
            )
            .await
            .unwrap();
    }
    let err = db.restore_backup(&bad).await.unwrap_err();
    assert!(
        format!("{err:#}").contains("the current memory was not changed"),
        "{err:#}"
    );

    assert_eq!(events(&db).await, before);
    let mut after: Vec<PathBuf> = db
        .backups()
        .unwrap()
        .into_iter()
        .filter(|b| b.kind == BackupKind::Automatic)
        .map(|b| b.path)
        .collect();
    after.reverse();
    assert_eq!(after, backups, "no backup removed, none added");
}

/// Restoring into an empty database takes no safety backup: there is
/// nothing to lose.
#[tokio::test]
async fn restoring_into_an_empty_database_takes_no_safety_backup() {
    let source = test_db().await;
    add(&source, "cli", "event").await;
    let snapshot = source.backup().await.unwrap();
    let db = test_db().await;

    let outcome = db.restore_backup(&snapshot.path).await.unwrap();
    assert_eq!(outcome.restored_events, 1);
    assert!(outcome.safety_backup.is_none());
    assert!(db.backups().unwrap().is_empty());
}

/// Leftovers of an interrupted backup or restore are removed once they are
/// old enough that nothing can still be writing them.
#[tokio::test]
async fn abandoned_partial_and_scratch_files_are_swept() {
    let db = test_db().await;
    let dir = db.backup_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60);
    let make = |name: &str, modified: Option<std::time::SystemTime>| {
        let path = dir.join(name);
        let file = std::fs::File::create(&path).unwrap();
        if let Some(t) = modified {
            file.set_modified(t).unwrap();
        }
        path
    };
    let stale_partial = make("auto-20260101T000000000Z-delete.db.partial", Some(old));
    let stale_scratch = make(".restore-1-20260101T000000000Z.db", Some(old));
    let fresh_partial = make("auto-20991231T000000000Z-delete.db.partial", None);
    let unrelated = make("notes.txt", Some(old));

    db.backup().await.unwrap();
    assert!(!stale_partial.exists());
    assert!(!stale_scratch.exists());
    assert!(fresh_partial.exists(), "may belong to a backup in progress");
    assert!(unrelated.exists());
}

/// The restore takes a backup of the memory it replaces, so a restore can
/// itself be undone.
#[tokio::test]
async fn restore_can_be_undone_with_its_safety_backup() {
    let db = test_db().await;
    add(&db, "cli", "old").await;
    let snapshot = db.backup().await.unwrap();
    add(&db, "cli", "new").await;
    let latest = events(&db).await;

    let outcome = db.restore_backup(&snapshot.path).await.unwrap();
    assert_eq!(events(&db).await.len(), 1);
    let safety = outcome.safety_backup.expect("safety backup");
    assert_eq!(safety.reason.as_deref(), Some("restore"));

    db.restore_backup(&safety.path).await.unwrap();
    assert_eq!(events(&db).await, latest);
}

/// Restoring never writes to the backup file.
#[tokio::test]
async fn restore_leaves_the_backup_file_unchanged() {
    let db = test_db().await;
    add(&db, "cli", "event").await;
    let snapshot = db.backup().await.unwrap();
    let bytes = std::fs::read(&snapshot.path).unwrap();

    db.restore_backup(&snapshot.path).await.unwrap();
    db.inspect_backup(&snapshot.path).await.unwrap();

    assert_eq!(std::fs::read(&snapshot.path).unwrap(), bytes);
    let leftovers: Vec<String> = std::fs::read_dir(db.backup_dir().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with(".db"))
        .collect();
    assert!(leftovers.is_empty(), "scratch files left: {leftovers:?}");
}

/// Another connection (as from a running `traz mcp`) sees the restored
/// memory without reopening the database.
#[tokio::test]
async fn restore_is_visible_to_other_open_connections() {
    let db = test_db().await;
    add(&db, "cli", "keep").await;
    let snapshot = db.backup().await.unwrap();
    add(&db, "cli", "drop").await;

    let other = Db::open(db.path()).await.unwrap();
    assert_eq!(other.count_events().await.unwrap(), 2);
    db.restore_backup(&snapshot.path).await.unwrap();
    assert_eq!(other.count_events().await.unwrap(), 1);
    other
        .insert_event(&event("cli", "written after"))
        .await
        .unwrap();
    assert_eq!(db.count_events().await.unwrap(), 2);
}

#[tokio::test]
async fn invalid_backups_are_refused_and_change_nothing() {
    let db = test_db().await;
    add(&db, "cli", "event").await;
    let before = events(&db).await;
    let dir = db.backup_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();

    let garbage = dir.join("garbage.db");
    std::fs::write(&garbage, vec![7u8; 4096]).unwrap();
    let err = db.restore_backup(&garbage).await.unwrap_err();
    assert!(
        matches!(err.downcast_ref(), Some(BackupError::Invalid { .. })),
        "{err:#}"
    );

    // A valid SQLite file that is not a traz database.
    let other = dir.join("other.db");
    {
        let foreign = libsql::Builder::new_local(other.to_str().unwrap())
            .build()
            .await
            .unwrap();
        foreign
            .connect()
            .unwrap()
            .execute("CREATE TABLE t (x)", ())
            .await
            .unwrap();
    }
    let err = db.restore_backup(&other).await.unwrap_err();
    assert!(format!("{err:#}").contains("no events table"), "{err:#}");

    let missing = dir.join("missing.db");
    let err = db.restore_backup(&missing).await.unwrap_err();
    assert!(
        matches!(err.downcast_ref(), Some(BackupError::NotFound { .. })),
        "{err:#}"
    );

    assert_eq!(events(&db).await, before);
    // Refused restores take no safety backup.
    assert!(automatic(&db).is_empty());
}

/// A backup written by an older traz, before columns such as `agent_id`
/// and the embeddings table existed, still restores.
#[tokio::test]
async fn restores_a_backup_from_an_older_schema() {
    let db = test_db().await;
    add(&db, "cli", "current").await;

    let dir = db.backup_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let old = dir.join("from-v0.0.db");
    {
        let legacy = libsql::Builder::new_local(old.to_str().unwrap())
            .build()
            .await
            .unwrap();
        legacy
            .connect()
            .unwrap()
            .execute_batch(
                "CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, tool TEXT NOT NULL, \
                   type TEXT NOT NULL, title TEXT NOT NULL, summary TEXT, files TEXT, \
                   timestamp TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT 'x');
                 INSERT INTO events (id, tool, type, title, summary, timestamp) VALUES
                   (3, 'cli', 'note', 'legacy one', 'quokkafish', '2026-01-01T00:00:00Z'),
                   (8, 'git', 'commit', 'legacy two', NULL, '2026-01-02T00:00:00Z');",
            )
            .await
            .unwrap();
    }

    let summary = db.inspect_backup(&old).await.unwrap();
    assert_eq!(summary.events, 2);
    assert_eq!(
        summary.newest_event_at.as_deref(),
        Some("2026-01-02T00:00:00Z")
    );

    let outcome = db.restore_backup(&old).await.unwrap();
    assert_eq!(
        (outcome.restored_events, outcome.restored_embeddings),
        (2, 0)
    );
    let restored = db.get_event(3).await.unwrap().unwrap();
    assert_eq!(restored.title, "legacy one");
    assert_eq!(restored.agent_id, None);
    assert_eq!(search_ids(&db, "quokkafish").await, vec![3]);
    // New events continue after the highest ID ever used, so IDs are never
    // reused for different events.
    let next = add(&db, "cli", "after restore").await;
    assert!(next > 8);
}

/// Restoring from another project's live database includes the changes
/// still in its write-ahead log, which a plain file copy would lose.
#[tokio::test]
async fn restores_a_live_database_including_its_write_ahead_log() {
    let db = test_db().await;
    let other = test_db().await;
    for i in 0..3 {
        add(&other, "cli", &format!("other {i}")).await;
    }
    // `other` stays open, so its recent writes may only be in traz.db-wal.
    let outcome = db.restore_backup(other.path()).await.unwrap();
    assert_eq!(outcome.restored_events, 3);
    assert_eq!(events(&db).await, events(&other).await);
}

#[tokio::test]
async fn refuses_to_restore_the_database_onto_itself() {
    let db = test_db().await;
    add(&db, "cli", "event").await;
    let err = db.restore_backup(db.path()).await.unwrap_err();
    assert!(
        matches!(err.downcast_ref(), Some(BackupError::Invalid { .. })),
        "{err:#}"
    );
    assert_eq!(db.count_events().await.unwrap(), 1);
}

#[tokio::test]
async fn resolve_backup_accepts_a_name_or_a_path() {
    let db = test_db().await;
    let backup = db.backup().await.unwrap();
    assert_eq!(db.resolve_backup(&backup.file_name()).unwrap(), backup.path);
    assert_eq!(
        db.resolve_backup(backup.path.to_str().unwrap()).unwrap(),
        backup.path
    );
    let err = db.resolve_backup("nope.db").unwrap_err();
    assert!(
        matches!(err.downcast_ref(), Some(BackupError::NotFound { .. })),
        "{err:#}"
    );
    // Only a bare file name is looked up in the backup folder.
    assert!(db.resolve_backup("../traz.db").is_err());
}

#[tokio::test]
async fn backups_are_listed_newest_first() {
    let db = test_db().await;
    let first = db.backup().await.unwrap();
    let second = db.backup().await.unwrap();
    let listed: Vec<PathBuf> = db.backups().unwrap().into_iter().map(|b| b.path).collect();
    assert_eq!(listed, vec![second.path, first.path]);
}

#[tokio::test]
async fn in_memory_databases_have_no_backups() {
    let database = libsql::Builder::new_local(":memory:")
        .build()
        .await
        .unwrap();
    let db = Db {
        conn: database.connect().unwrap(),
        path: PathBuf::from(":memory:"),
        config: traz_core::TrazConfig {
            embeddings_enabled: false,
            ..traz_core::TrazConfig::resolve()
        },
        write_lock: tokio::sync::Mutex::new(()),
        pending_backup: std::sync::Mutex::new(None),
    };
    db.migrate().await.unwrap();
    assert_eq!(db.backup_dir(), None);
    assert!(db.backups().unwrap().is_empty());
    let id = db.insert_event(&event("cli", "x")).await.unwrap();
    assert!(db.delete_event(id).await.unwrap());
    let err = db.backup().await.unwrap_err();
    assert_eq!(err.downcast_ref(), Some(&BackupError::InMemory));
}
