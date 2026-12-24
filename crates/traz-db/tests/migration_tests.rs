//! Upgrading from traz v0.1.0 keeps every memory (#36).
//!
//! `fixtures/v0.1.0.sql` is a database written by the released v0.1.0
//! binary (see its header). Each test loads it into a fresh file, opens it
//! with the current code, and checks what a user upgrading would see.

use std::path::{Path, PathBuf};

use libsql::Value;
use tempfile::TempDir;
use traz_core::Event;
use traz_db::{Db, SearchFilters};

const V0_1_0: &str = include_str!("fixtures/v0.1.0.sql");

/// Every column v0.1.0 had, in its order.
const V0_1_0_COLUMNS: &str = "id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, timestamp, created_at";

/// A v0.1.0 database at `dir/name`, written without the current code.
async fn v0_1_0_database(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let db = libsql::Builder::new_local(path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    // The dump lists tables alphabetically, so embeddings come before the
    // events they reference; libsql checks foreign keys by default.
    conn.execute("PRAGMA foreign_keys = OFF", ()).await.unwrap();
    conn.execute_batch(V0_1_0).await.unwrap();
    path
}

/// The rows `sql` returns from the database at `path`, read directly.
async fn rows(path: &Path, sql: &str) -> Vec<Vec<Value>> {
    let db = libsql::Builder::new_local(path.to_str().unwrap())
        .build()
        .await
        .unwrap();
    let conn = db.connect().unwrap();
    let mut rows = conn.query(sql, ()).await.unwrap();
    let mut out = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        out.push(
            (0..row.column_count())
                .map(|i| row.get_value(i).unwrap())
                .collect(),
        );
    }
    out
}

/// Open with the current code. Embeddings are turned off so the tests do
/// not depend on the model being downloaded (and do not use the config of
/// whatever project the tests run in).
async fn open(path: &Path) -> Db {
    let mut db = Db::open(path).await.unwrap();
    db.config.embeddings_enabled = false;
    db
}

async fn search(db: &Db, query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = db
        .search_events(query, &SearchFilters::default(), 50)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|e| e.id)
        .collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn upgrading_a_v0_1_0_database_keeps_every_memory() {
    let dir = TempDir::new().unwrap();
    let path = v0_1_0_database(dir.path(), "traz.db").await;
    let events_before = rows(
        &path,
        &format!("SELECT {V0_1_0_COLUMNS} FROM events ORDER BY id"),
    )
    .await;
    let embeddings_before = rows(
        &path,
        "SELECT id, event_id, vector, model_version, created_at FROM event_embeddings ORDER BY id",
    )
    .await;
    assert_eq!(events_before.len(), 5, "the fixture holds 5 events");
    assert_eq!(embeddings_before.len(), 5, "and 5 embeddings");

    let db = open(&path).await;

    // Every event reads back through the current code, field by field.
    let events = db.get_all_events().await.unwrap();
    assert_eq!(events.len(), 5);
    let fix = db.get_event(1).await.unwrap().unwrap();
    assert_eq!(fix.uuid, "2416253f-5904-475e-b520-8a023851fc54");
    assert_eq!(fix.tool, "claude");
    assert_eq!(fix.event_type, "bug_fix");
    assert_eq!(fix.title, "Fix token refresh race");
    assert_eq!(
        fix.files.as_deref(),
        Some(&["src/auth.rs".to_string(), "tests/auth.rs".to_string()][..])
    );
    assert_eq!(
        fix.tags.as_deref(),
        Some(&["auth".to_string(), "concurrency".to_string()][..])
    );
    assert_eq!(fix.metadata, Some(serde_json::json!({ "pr": 12 })));
    assert_eq!(fix.session_id.as_deref(), Some("sess-1"));
    assert_eq!(
        fix.timestamp.to_rfc3339(),
        "2026-12-20T11:12:03.310228200+00:00"
    );
    assert_eq!(fix.branch_name, None, "v0.1.0 recorded no branch");
    assert_eq!(fix.agent_id, None);
    assert_eq!(fix.parent_event_id, None);
    assert_eq!(fix.supersedes, None);
    let menu = db.get_event(2).await.unwrap().unwrap();
    assert_eq!(menu.title, "Menü für Café: naïve UTF-8 titles — 日本語");

    // A v0.1.0 checkpoint (type `checkpoint`) is still a checkpoint.
    let checkpoint = db.get_event(4).await.unwrap().unwrap();
    assert_eq!(checkpoint.event_type, "checkpoint");
    assert_eq!(checkpoint.is_checkpoint, Some(true));
    for id in [1, 2, 3, 5] {
        let event = db.get_event(id).await.unwrap().unwrap();
        assert_ne!(event.is_checkpoint, Some(true), "event {id}");
    }

    // The search index is built for the old events: title, summary, files,
    // tags, and accented text.
    assert_eq!(search(&db, "refresh").await, vec![1]);
    assert_eq!(search(&db, "mutex").await, vec![1]);
    // Event 1 has "concurrency" only as a tag; event 3 says "concurrent"
    // (the index stems words).
    assert_eq!(search(&db, "concurrency").await, vec![1, 3]);
    assert_eq!(search(&db, "token").await, vec![1, 5]);
    assert_eq!(search(&db, "Café").await, vec![2]);
    assert_eq!(search(&db, "WAL").await, vec![3]);
    drop(db);

    // Nothing v0.1.0 stored was changed: same columns, same bytes.
    assert_eq!(
        rows(
            &path,
            &format!("SELECT {V0_1_0_COLUMNS} FROM events ORDER BY id")
        )
        .await,
        events_before
    );
    assert_eq!(
        rows(
            &path,
            "SELECT id, event_id, vector, model_version, created_at FROM event_embeddings ORDER BY id",
        )
        .await,
        embeddings_before,
        "embeddings are intact"
    );
}

#[tokio::test]
async fn an_upgraded_database_keeps_working() {
    let dir = TempDir::new().unwrap();
    let path = v0_1_0_database(dir.path(), "traz.db").await;
    let db = open(&path).await;

    // New events continue the old numbering and are searchable.
    let id = db
        .insert_event(&Event::new(
            "codex".into(),
            "feature".into(),
            "Rotate session keys".into(),
            Some("After the upgrade.".into()),
            Some(vec!["src/keys.rs".into()]),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(id, 6, "ids continue after v0.1.0's last event");
    assert_eq!(search(&db, "rotate").await, vec![6]);

    // Deleting an old event removes it from search and drops its embedding.
    assert!(db.delete_event(1).await.unwrap());
    assert_eq!(search(&db, "refresh").await, Vec::<i64>::new());
    assert_eq!(db.count_events().await.unwrap(), 5);
    drop(db);
    assert_eq!(
        rows(
            &path,
            "SELECT event_id FROM event_embeddings ORDER BY event_id"
        )
        .await,
        [2, 3, 4, 5].map(|id| vec![Value::Integer(id)]).to_vec(),
        "the deleted event's embedding is gone, the others stay"
    );
}

#[tokio::test]
async fn upgrading_twice_changes_nothing_more() {
    let dir = TempDir::new().unwrap();
    let path = v0_1_0_database(dir.path(), "traz.db").await;
    let snapshot = |path: PathBuf| async move {
        (
            rows(
                &path,
                "SELECT type, name, sql FROM sqlite_master ORDER BY type, name",
            )
            .await,
            rows(&path, "SELECT * FROM events ORDER BY id").await,
            rows(&path, "SELECT * FROM event_embeddings ORDER BY id").await,
            // One index entry per event; a second build would add more.
            rows(&path, "SELECT COUNT(*) FROM events_fts_docsize").await,
        )
    };

    drop(open(&path).await);
    let first = snapshot(path.clone()).await;
    assert_eq!(first.3, vec![vec![Value::Integer(5)]]);

    let db = open(&path).await;
    assert_eq!(
        search(&db, "refresh").await,
        vec![1],
        "found once, not twice"
    );
    drop(db);
    assert_eq!(snapshot(path.clone()).await, first);
}

#[tokio::test]
async fn restoring_a_v0_1_0_backup_brings_back_every_memory() {
    let dir = TempDir::new().unwrap();
    let backup = v0_1_0_database(dir.path(), "old-backup.db").await;
    let backup_bytes = std::fs::read(&backup).unwrap();

    let db = open(&dir.path().join("current").join("traz.db")).await;
    db.insert_event(&Event::new(
        "cli".into(),
        "decision".into(),
        "Replaced by the restore".into(),
        None,
        None,
        None,
    ))
    .await
    .unwrap();

    let outcome = db.restore_backup(&backup).await.unwrap();
    assert_eq!(outcome.restored_events, 5);
    assert_eq!(outcome.restored_embeddings, 5);
    assert_eq!(outcome.replaced_events, 1);

    let checkpoint = db.get_event(4).await.unwrap().unwrap();
    assert_eq!(checkpoint.is_checkpoint, Some(true), "still a checkpoint");
    assert_eq!(
        db.get_event(1).await.unwrap().unwrap().title,
        "Fix token refresh race"
    );
    assert_eq!(search(&db, "refresh").await, vec![1]);
    assert_eq!(search(&db, "Replaced").await, Vec::<i64>::new());
    drop(db);
    assert_eq!(
        std::fs::read(&backup).unwrap(),
        backup_bytes,
        "the backup file is not changed"
    );
}
