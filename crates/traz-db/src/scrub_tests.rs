//! `traz scrub` against real database files. The secrets are written straight into
//! the database, as traz stored them before it knew them.

use std::path::Path;
use std::time::Duration;

use libsql::Value;
use traz_core::redact::{ExactTexts, REDACTED};
use traz_core::{Event, EventOwner};

use crate::{Db, Item, NewPrompt, NoteChange, SearchFilters};

// Put together here, so that nothing that looks for secrets in this repository
// finds them.
const KEY: &str = concat!("AK", "IAIOSFODNN7EXAMPLE");
const TOKEN: &str = concat!("gh", "p_aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789");
const PASSWORD: &str = "hunter2hunter2";
/// Nothing says that this one is a secret.
const NAME: &str = "Bluewhale Seven";

/// The memory of a project in a folder of its own.
struct Memory {
    db: Db,
    folder: tempfile::TempDir,
}

impl std::ops::Deref for Memory {
    type Target = Db;
    fn deref(&self) -> &Db {
        &self.db
    }
}

impl Memory {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("shop").join(".traz").join("traz.db");
        let mut db = Db::open(&path).await.unwrap();
        db.config.embeddings_enabled = false;
        db.config.backup_keep = 5;
        db.config.safety_copies = 3;
        db.config.safety_dir = Some(folder.path().join("data"));
        Self { db, folder }
    }

    async fn sql(&self, sql: &str, values: Vec<Value>) {
        self.conn.execute(sql, values).await.unwrap();
    }

    /// An event as an old traz stored it.
    async fn old_event(&self, title: &str, column: &str, text: &str) -> i64 {
        let event = Event::new("cli".into(), "note".into(), title.into(), None, None, None);
        let id = self.insert_event(&event).await.unwrap();
        self.put("events", id, column, text).await;
        id
    }

    async fn put(&self, table: &str, id: i64, column: &str, text: &str) {
        let sql = format!("UPDATE {table} SET {column} = ?2 WHERE id = ?1");
        self.sql(&sql, vec![id.into(), text.into()]).await;
    }

    async fn note(&self, title: &str, text: &str) -> i64 {
        let change = NoteChange {
            title: Some(title),
            text: Some(text),
            ..NoteChange::default()
        };
        let saved = self.save_note(None, &change, "user").await;
        saved.unwrap().note.id
    }

    async fn prompt(&self, text: &str) -> i64 {
        let new = NewPrompt {
            tool: "claude-code",
            text,
            ..NewPrompt::default()
        };
        self.save_prompt(&new).await.unwrap().id
    }

    /// The only text that `sql` finds.
    async fn text(&self, sql: &str) -> String {
        self.texts(sql).await.remove(0)
    }

    async fn texts(&self, sql: &str) -> Vec<String> {
        texts(&self.conn, sql).await
    }

    /// The files in which `secret` is, whatever its case: the search index has all
    /// words in lower case.
    fn files_with(&self, secret: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut folders = vec![self.folder.path().to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if contains(&path, secret) {
                    found.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
            }
        }
        found.sort();
        found
    }

    /// Backups and safety copies, with how much was found in each.
    async fn clean_copies(&self, exact: &ExactTexts) -> Vec<Result<usize, String>> {
        let cleaned = self.scrub_copies(exact).await.unwrap();
        assert!(cleaned.unfinished.is_empty(), "{cleaned:?}");
        let copies = cleaned.copies.into_iter();
        copies.map(|copy| copy.result).collect()
    }
}

async fn texts(conn: &libsql::Connection, sql: &str) -> Vec<String> {
    let mut rows = conn.query(sql, ()).await.unwrap();
    let mut texts = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        let row: Vec<String> = (0..row.column_count())
            .map(|n| match row.get_value(n).unwrap() {
                Value::Text(text) => text,
                other => format!("{other:?}"),
            })
            .collect();
        texts.push(row.join("|"));
    }
    texts
}

/// Whether the middle of `secret` is in `file`. The search index leaves out the first
/// letters of a word if the one before it starts with the same, and its ending.
fn contains(file: &Path, secret: &str) -> bool {
    let bytes = std::fs::read(file).unwrap().to_ascii_lowercase();
    let secret = secret[secret.len() / 3..secret.len() - 2].to_ascii_lowercase();
    bytes
        .windows(secret.len())
        .any(|part| part == secret.as_bytes())
}

fn none() -> ExactTexts {
    ExactTexts::default()
}

#[tokio::test]
async fn secrets_leave_every_file() {
    let memory = Memory::new().await;
    // Large enough to have pages of its own, which nothing writes to later.
    let patch = format!("{}+with {KEY}\n", "+some words\n".repeat(3_000));
    let deleted = memory.old_event("Try the key", "diff", &patch).await;
    memory
        .old_event("Ship it", "title", &format!("Ship it with {KEY}"))
        .await;
    let diff = format!("--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+let t = \"{TOKEN}\";\n");
    memory.old_event("Use a token", "diff", &diff).await;
    let metadata = format!(r#"{{"env":{{"DB_PASSWORD":"{PASSWORD}"}},"prompts":["use {KEY}"]}}"#);
    memory.old_event("Start it", "metadata", &metadata).await;
    let note = memory.note("Server", "text").await;
    memory
        .put("notes", note, "text", &format!("password: {PASSWORD}"))
        .await;
    let trash = memory.note("Old server", "text").await;
    memory.delete_note(trash).await.unwrap();
    memory
        .put("notes", trash, "text", &format!("token {TOKEN}"))
        .await;
    let prompt = memory.prompt("text").await;
    memory
        .put("prompts", prompt, "text", &format!("deploy with {TOKEN}"))
        .await;
    memory
        .put("prompts", prompt, "reply", &format!("I used {KEY}"))
        .await;

    memory.backup().await.unwrap();
    memory.save_safety_copy().await.unwrap().unwrap();
    // Nothing shows this event any more, but the files still have it.
    assert!(memory.delete_event(deleted).await.unwrap());
    // Another program has the memory open, as `traz mcp` does all day.
    let other = Db::open(memory.path()).await.unwrap();
    for secret in [KEY, TOKEN, PASSWORD] {
        let files = memory.files_with(secret);
        assert!(files.iter().any(|f| f.starts_with("traz.db")), "{files:?}");
        for copy in ["manual-", "daily-", "auto-"] {
            assert!(files.iter().any(|f| f.starts_with(copy)), "{files:?}");
        }
    }

    let found = memory.find_secrets(&none()).await.unwrap();
    let items: Vec<String> = found.iter().map(|f| f.item.to_string()).collect();
    assert_eq!(items, ["#2", "#3", "#4", "n1", "n2", "p1"]);
    let copies = memory.find_secrets_in_copies(&none()).await.unwrap();
    let copies: Vec<_> = copies.into_iter().map(|copy| copy.result).collect();
    // The deleted event is in all of them.
    assert_eq!(copies, [Ok(7), Ok(7), Ok(7)]);

    let scrubbed = memory.scrub(&none()).await.unwrap();
    assert_eq!(scrubbed.cleaned, found);
    assert_eq!(scrubbed.left_in_file, None);
    assert_eq!(memory.clean_copies(&none()).await, copies);
    for secret in [KEY, TOKEN, PASSWORD] {
        assert_eq!(memory.files_with(secret), [""; 0], "{secret}");
    }

    // The next time, there is nothing to do.
    let scrubbed = memory.scrub(&none()).await.unwrap();
    assert_eq!(scrubbed.cleaned, []);
    assert_eq!(memory.clean_copies(&none()).await, [Ok(0), Ok(0), Ok(0)]);
    // The other program goes on.
    assert_eq!(other.count_events().await.unwrap(), 3);
    memory.old_event("After it", "tool", "cli").await;
    assert_eq!(other.count_events().await.unwrap(), 4);
}

#[tokio::test]
async fn nothing_changes_for_those_who_read_the_memory() {
    let memory = Memory::new().await;
    for n in 0..5 {
        let mut event = Event::new(
            "claude-code".into(),
            "task".into(),
            format!("Wörk {n}"),
            Some(format!("summary {n}\x1b[2J")),
            Some(vec![format!("src/{n}.rs")]),
            None,
        );
        event.tags = Some(vec!["auth".into()]);
        event.metadata = Some(serde_json::json!({ "n": n, "prompts": ["ä\"b"] }));
        event.branch_name = Some("main".into());
        memory.insert_event(&event).await.unwrap();
    }
    // Text in which nothing is a secret stays byte for byte, whatever else is wrong
    // with it. So does the text beside a secret.
    memory
        .put("events", 1, "summary", "red \x1b[31m text")
        .await;
    memory
        .put("events", 2, "summary", &format!("key {KEY} \x1b[31m"))
        .await;
    memory
        .put("events", 3, "metadata", r#"{ "b":1, "a":2 }"#)
        .await;
    memory
        .put("events", 4, "metadata", &format!(r#"{{ "key":"{KEY}" }}"#))
        .await;
    let note = memory.note("Server", "text").await;
    memory
        .put(
            "notes",
            note,
            "text",
            &format!("password: {PASSWORD}\n\nmore"),
        )
        .await;
    let prompt = memory.prompt("text").await;
    memory
        .put("prompts", prompt, "text", &format!("use {TOKEN}\nnow"))
        .await;

    const OTHERS: [&str; 5] = [
        "SELECT id, uuid, tool, type, title, files, tags, branch_name, parent_event_id, \
         is_checkpoint, timestamp, created_at FROM events ORDER BY id",
        "SELECT * FROM events WHERE id IN (1, 3, 5) ORDER BY id",
        "SELECT id, uuid, title, author, updated_by, pinned, revision, created_at, updated_at \
         FROM notes",
        "SELECT id, uuid, tool, files, events, asked_at FROM prompts",
        "SELECT name, seq FROM sqlite_sequence ORDER BY name",
    ];
    let shown = async || {
        let mut shown = Vec::new();
        for event in memory.get_all_events().await.unwrap() {
            shown.push(serde_json::to_string(&event).unwrap());
        }
        let note = memory.get_note(note).await.unwrap().unwrap();
        shown.push(format!("{note:?}"));
        let prompt = memory.get_prompt(prompt).await.unwrap().unwrap();
        shown.push(format!("{prompt:?}"));
        shown
    };
    let stored = async || {
        let mut stored = Vec::new();
        for sql in OTHERS {
            stored.extend(memory.texts(sql).await);
        }
        stored
    };
    let before = (shown().await, stored().await);
    let schema = "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name";
    let schema_before = memory.texts(schema).await;

    let scrubbed = memory.scrub(&none()).await.unwrap();
    let items: Vec<_> = scrubbed.cleaned.iter().map(|found| found.item).collect();
    assert_eq!(
        items,
        [
            Item::Event(2),
            Item::Event(4),
            Item::Note(note),
            Item::Prompt(prompt)
        ]
    );
    assert_eq!((shown().await, stored().await), before);
    assert_eq!(memory.texts(schema).await, schema_before);
    assert_eq!(
        memory.text("SELECT summary FROM events WHERE id = 2").await,
        format!("key {REDACTED} [31m")
    );

    // The search still finds everything, and what comes later.
    let search = async |words: &str| {
        let everywhere = SearchFilters::default();
        let found = memory.search_events(words, &everywhere, 9).await;
        found.unwrap().len()
    };
    assert_eq!(search("wörk").await, 5);
    assert_eq!(search("key").await, 1);
    memory.old_event("Later", "title", "Later").await;
    assert_eq!(search("later").await, 1);
    memory.delete_event(6).await.unwrap();
    assert_eq!(search("later").await, 0);
}

#[tokio::test]
async fn a_finding_says_what_and_where_but_not_the_secret() {
    let memory = Memory::new().await;
    let title = format!("Log in\nas {TOKEN}\x1b[2J");
    let id = memory.old_event("a", "title", &title).await;
    memory
        .put(
            "events",
            id,
            "summary",
            &format!("password={PASSWORD} {KEY}"),
        )
        .await;
    let metadata = format!(r#"{{"prompts":["{KEY}"]}}"#);
    memory.put("events", id, "metadata", &metadata).await;
    let prompt = memory.prompt("a").await;
    memory
        .put("prompts", prompt, "text", "\n# Deploy\x1b[2J it\n\nnow")
        .await;
    memory
        .put("prompts", prompt, "reply", &format!("Used {KEY}"))
        .await;

    let found = memory.find_secrets(&none()).await.unwrap();
    assert_eq!(found[0].item, Item::Event(id));
    assert_eq!(found[0].title, format!("Log in as {REDACTED}[2J"));
    assert_eq!(found[0].places, ["title", "summary", "details"]);
    let secrets: Vec<_> = found[0].secrets.iter().copied().collect();
    assert_eq!(secrets, ["AWS key", "GitHub token", "password"]);
    assert_eq!(found[1].title, "Deploy[2J it");
    assert_eq!(found[1].places, ["reply"]);
    assert_eq!(found.len(), 2);
}

#[tokio::test]
async fn texts_of_the_user_are_removed_from_every_column() {
    let memory = Memory::new().await;
    let mut event = Event::new(
        format!("tool {NAME}"),
        format!("type {NAME}"),
        format!("title {NAME}"),
        Some(format!("summary {NAME}")),
        Some(vec![format!("src/{NAME}.rs"), "a.rs".into()]),
        None,
    )
    .with_tags(vec![NAME.into()])
    .with_diff(format!("+// {NAME}\n"))
    .with_session(NAME.into())
    .with_metadata(serde_json::json!({ NAME: 1 }))
    .with_branch(Some(format!("feat/{NAME}")));
    event.agent_id = Some(NAME.into());
    memory.insert_event(&event).await.unwrap();
    let uuid = event.uuid;
    let note = memory.note("Whale", &format!("It is {NAME}.")).await;
    let other = memory.note("Other", "Nothing.").await;
    memory.put("notes", note, "author", NAME).await;
    memory.put("notes", note, "updated_by", NAME).await;
    let prompt = memory.prompt(&format!("Who is {NAME}?")).await;
    for column in ["reply", "tool", "session_id", "branch_name"] {
        memory.put("prompts", prompt, column, NAME).await;
    }
    let files = format!("[\"{NAME}.md\"]");
    memory.put("prompts", prompt, "files", &files).await;
    memory.backup().await.unwrap();

    assert_eq!(memory.find_secrets(&none()).await.unwrap(), []);
    let exact = ExactTexts::from_lines(NAME).unwrap();
    let found = memory.find_secrets(&exact).await.unwrap();
    assert_eq!(found.len(), 3);
    assert_eq!(found[0].title, format!("title {REDACTED}"));
    assert_eq!(found[0].places.len(), 11);
    assert_eq!(found[1].places, ["text", "author"]);

    let revision = async |id| memory.get_note(id).await.unwrap().unwrap().revision;
    let before = (revision(note).await, revision(other).await);
    memory.scrub(&exact).await.unwrap();
    assert_eq!(memory.clean_copies(&exact).await, [Ok(3)]);
    assert_eq!(memory.files_with(NAME), [""; 0]);
    // An editor that still shows the old text cannot save it.
    assert_eq!(
        (revision(note).await, revision(other).await),
        (before.0 + 1, before.1)
    );

    let event = memory.get_event(1).await.unwrap().unwrap();
    assert_eq!(event.uuid, uuid);
    assert_eq!(
        event.files.unwrap(),
        [&format!("src/{REDACTED}.rs"), "a.rs"]
    );
    assert_eq!(event.metadata, Some(serde_json::json!({ REDACTED: 1 })));
    assert_eq!(event.branch_name.unwrap(), format!("feat/{REDACTED}"));
}

#[tokio::test]
async fn vectors_go_with_the_text_that_they_were_made_from() {
    let memory = Memory::new().await;
    let secret = format!("with {KEY}");
    let title = memory.old_event("a", "title", &secret).await;
    let summary = memory.old_event("b", "summary", &secret).await;
    let diff = memory.old_event("c", "diff", &secret).await;
    let clean = memory.old_event("d", "summary", "nothing").await;
    let no_vector = memory.old_event("e", "title", &secret).await;
    for id in [title, summary, diff, clean] {
        let sql = "INSERT INTO event_embeddings (event_id, vector, model_version, created_at) \
                   VALUES (?1, x'00', 'test', '')";
        memory.sql(sql, vec![id.into()]).await;
    }

    let scrubbed = memory.scrub(&none()).await.unwrap();
    assert_eq!(scrubbed.without_vectors, [title, summary]);
    let left = memory
        .texts("SELECT event_id FROM event_embeddings ORDER BY event_id")
        .await;
    assert_eq!(
        left,
        [format!("Integer({diff})"), format!("Integer({clean})")]
    );
    let found: Vec<_> = scrubbed.cleaned.iter().map(|found| found.item).collect();
    assert!(found.contains(&Item::Event(no_vector)));
}

#[tokio::test]
async fn every_row_of_a_big_memory_is_cleaned() {
    let memory = Memory::new().await;
    let rows = 2 * 200 + 3;
    let sql = format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows}) \
         INSERT INTO events (uuid, tool, type, title, timestamp) \
         SELECT 'u' || i, 'cli', 'note', 'use {KEY}', '2026-12-20T00:00:00Z' FROM n"
    );
    memory.sql(&sql, Vec::new()).await;
    let scrubbed = memory.scrub(&none()).await.unwrap();
    assert_eq!(scrubbed.cleaned.len(), rows);
    assert_eq!(memory.files_with(KEY), [""; 0]);
}

#[tokio::test]
async fn a_broken_search_index_and_wrong_json_do_not_stop_it() {
    let memory = Memory::new().await;
    let id = memory
        .old_event("a", "summary", &format!("with {KEY}"))
        .await;
    memory
        .put("events", id, "metadata", &format!("not json: {TOKEN}"))
        .await;
    // Now the index does not know the event, and a change to it fails.
    memory
        .sql(
            "INSERT INTO events_fts(events_fts) VALUES('delete-all')",
            Vec::new(),
        )
        .await;
    let change = "UPDATE events SET title = 'b' WHERE id = 1";
    assert!(memory.conn.execute(change, ()).await.is_err());

    assert_eq!(memory.scrub(&none()).await.unwrap().cleaned.len(), 1);
    assert_eq!(
        memory.text("SELECT metadata FROM events").await,
        format!("not json: {REDACTED}")
    );
    // The index works again.
    memory.sql(change, Vec::new()).await;
    let found = "SELECT rowid FROM events_fts WHERE events_fts MATCH 'b'";
    assert_eq!(memory.texts(found).await, ["Integer(1)"]);
}

#[tokio::test]
async fn it_says_when_another_program_keeps_the_old_text_in_the_file() {
    let memory = Memory::new().await;
    memory.old_event("a", "title", &format!("with {KEY}")).await;
    // Do not wait for it in a test.
    let mut rows = memory
        .conn
        .query("PRAGMA busy_timeout = 20", ())
        .await
        .unwrap();
    while rows.next().await.unwrap().is_some() {}
    drop(rows);
    let database = libsql::Builder::new_local(memory.path()).build().await;
    let reader = database.unwrap().connect().unwrap();
    reader.execute("BEGIN", ()).await.unwrap();
    texts(&reader, "SELECT title FROM events").await;

    let scrubbed = memory.scrub(&none()).await.unwrap();
    assert_eq!(scrubbed.cleaned.len(), 1);
    assert!(scrubbed.left_in_file.unwrap().contains("another program"));
    assert!(!memory.files_with(KEY).is_empty());

    // Once that has stopped, it works, although nothing is found any more.
    reader.execute("ROLLBACK", ()).await.unwrap();
    let scrubbed = memory.scrub(&none()).await.unwrap();
    assert_eq!(
        (scrubbed.cleaned, scrubbed.left_in_file),
        (Vec::new(), None)
    );
    assert_eq!(memory.files_with(KEY), [""; 0]);
}

/// A database written by traz v0.1.0, with a secret in it.
async fn v0_1_0_backup(path: &Path) {
    let database = libsql::Builder::new_local(path).build().await.unwrap();
    let conn = database.connect().unwrap();
    conn.execute("PRAGMA foreign_keys = OFF", ()).await.unwrap();
    let fixture = include_str!("../tests/fixtures/v0.1.0.sql");
    conn.execute_batch(fixture).await.unwrap();
    let secret = format!("Use {KEY}");
    conn.execute("UPDATE events SET summary = ?1 WHERE id = 3", [secret])
        .await
        .unwrap();
}

#[tokio::test]
async fn a_backup_from_an_older_traz_is_cleaned_and_still_restores() {
    let memory = Memory::new().await;
    let dir = memory.backup_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let backup = dir.join("manual-20261220T111500000Z.db");
    v0_1_0_backup(&backup).await;

    assert_eq!(memory.clean_copies(&none()).await, [Ok(1)]);
    assert_eq!(memory.files_with(KEY), [""; 0]);
    // It keeps its form, for the traz that wrote it.
    let database = libsql::Builder::new_local(&backup).build().await.unwrap();
    let conn = database.connect().unwrap();
    let tables = "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name";
    assert_eq!(
        texts(&conn, tables).await,
        ["event_embeddings", "events", "sqlite_sequence"]
    );
    drop((conn, database));

    let outcome = memory.restore_backup(&backup).await.unwrap();
    assert_eq!((outcome.restored_events, outcome.cleaned), (5, 0));
    assert_eq!(outcome.without_vectors, [3]);
    // The vector of the changed event is gone, the others came back.
    assert_eq!(outcome.restored_embeddings, 4);
    let event = memory.get_event(3).await.unwrap().unwrap();
    assert_eq!(event.summary.unwrap(), format!("Use {REDACTED}"));
}

#[tokio::test]
async fn restoring_does_not_bring_secrets_back() {
    let memory = Memory::new().await;
    memory.old_event("a", "title", &format!("with {KEY}")).await;
    let note = memory.note("Server", "text").await;
    memory
        .put("notes", note, "text", &format!("password: {PASSWORD}"))
        .await;
    let sql = "INSERT INTO event_embeddings (event_id, vector, model_version, created_at) \
               VALUES (1, x'00', 'test', '')";
    memory.sql(sql, Vec::new()).await;
    // A copy that traz does not know.
    let copy = memory.backup().await.unwrap().path;
    let elsewhere = memory.folder.path().join("elsewhere.db");
    std::fs::rename(copy, &elsewhere).unwrap();
    memory.scrub(&none()).await.unwrap();
    memory.sql("DELETE FROM notes", Vec::new()).await;
    assert_eq!(memory.files_with(KEY), ["elsewhere.db"]);

    let before = std::fs::read(&elsewhere).unwrap();
    let outcome = memory.restore_backup(&elsewhere).await.unwrap();
    assert_eq!((outcome.restored_events, outcome.restored_notes), (1, 1));
    assert_eq!(outcome.cleaned, 2);
    // Its vector was made from the old title, so the caller has to make it anew.
    assert_eq!(outcome.without_vectors, [1]);
    for secret in [KEY, PASSWORD] {
        assert_eq!(memory.files_with(secret), ["elsewhere.db"], "{secret}");
    }
    assert_eq!(std::fs::read(&elsewhere).unwrap(), before);
    assert_eq!(
        memory.get_event(1).await.unwrap().unwrap().title,
        format!("with {REDACTED}")
    );
}

#[tokio::test]
async fn a_copy_that_cannot_be_cleaned_stays_as_it_is() {
    let memory = Memory::new().await;
    memory.old_event("a", "title", &format!("with {KEY}")).await;
    let good = memory.backup().await.unwrap();
    let dir = memory.backup_dir().unwrap();
    let broken = dir.join("manual-20261219T000000000Z.db");
    std::fs::write(&broken, format!("not a database, but {KEY}")).unwrap();
    let cut = dir.join("manual-20261218T000000000Z.db");
    let bytes = std::fs::read(&good.path).unwrap();
    std::fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
    let open = dir.join("manual-20261217T000000000Z.db");
    std::fs::copy(&good.path, &open).unwrap();
    std::fs::write(dir.join("manual-20261217T000000000Z.db-wal"), "").unwrap();
    let files = [&broken, &cut, &open];
    let before = files.map(|file| std::fs::read(file).unwrap());

    memory.scrub(&none()).await.unwrap();
    let results = memory.clean_copies(&none()).await;
    assert_eq!(results[0], Ok(1));
    let why: Vec<_> = results.into_iter().filter_map(Result::err).collect();
    assert_eq!(why.len(), 3);
    for (file, (why, reason)) in files.iter().zip(why.iter().zip([
        "so it was left as it is.",
        "so it was left as it is.",
        "Another program has ",
    ])) {
        assert!(why.contains(reason), "{why}");
        assert!(why.contains(file.to_str().unwrap()), "{why}");
    }

    assert_eq!(files.map(|file| std::fs::read(file).unwrap()), before);
    assert!(!contains(&good.path, KEY));
    // Nothing else stays behind.
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 5);
}

#[tokio::test]
async fn copies_are_written_anew_only_once() {
    let memory = Memory::new().await;
    let owner = EventOwner::new("cli");
    memory.mark_checkpoint(None, None, &owner).await.unwrap();
    for n in 0..50 {
        let id = memory
            .old_event(&format!("event {n}"), "summary", "some words")
            .await;
        if n % 3 == 0 {
            memory.delete_event(id).await.unwrap();
        }
    }
    // The words of the last one are still in the index of the copy.
    let last = memory.old_event("Mackerel", "summary", "x").await;
    memory.delete_event(last).await.unwrap();
    let copy = memory.backup().await.unwrap().path;
    assert!(contains(&copy, "Mackerel"));

    let mut versions = vec![std::fs::read(&copy).unwrap()];
    for _ in 0..3 {
        assert_eq!(memory.clean_copies(&none()).await.last(), Some(&Ok(0)));
        versions.push(std::fs::read(&copy).unwrap());
    }
    assert_ne!(versions[0], versions[1]);
    assert_eq!(versions[1], versions[2]);
    assert_eq!(versions[2], versions[3]);
    assert!(!contains(&copy, "Mackerel"));
}

#[tokio::test]
async fn unfinished_and_old_copies_are_not_forgotten() {
    let mut memory = Memory::new().await;
    memory.old_event("a", "title", &format!("with {KEY}")).await;
    memory.save_safety_copy().await.unwrap().unwrap();
    let data = memory.safety_dir().unwrap();
    // Turned off later.
    memory.db.config.safety_copies = 0;
    assert_eq!(memory.safety_dir(), None);
    memory.scrub(&none()).await.unwrap();
    assert_eq!(memory.clean_copies(&none()).await, [Ok(1)]);
    assert_eq!(memory.files_with(KEY), [""; 0]);

    // What an interrupted traz left there.
    let dir = memory.backup_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let new = dir.join("manual-20261219T000000000Z.db.partial");
    let old = data.join(".restore-12-20261219T000000000Z.db");
    for file in [&new, &old] {
        std::fs::write(file, KEY).unwrap();
    }
    for (file, minutes) in [(&new, 10), (&old, 120)] {
        let time = std::time::SystemTime::now() - Duration::from_secs(minutes * 60);
        let file = std::fs::OpenOptions::new().write(true).open(file).unwrap();
        file.set_modified(time).unwrap();
    }
    let cleaned = memory.scrub_copies(&none()).await.unwrap();
    assert_eq!(cleaned.unfinished, [new]);
    assert_eq!(cleaned.copies.len(), 1);
    assert!(!old.exists());
}

#[tokio::test]
async fn a_copy_that_another_traz_is_writing_is_waited_for() {
    let memory = Memory::new().await;
    memory.old_event("a", "title", &format!("with {KEY}")).await;
    // As `write_snapshot` does it, but slowly.
    let copy = memory.backup().await.unwrap().path;
    let partial = copy.with_extension("db.partial");
    std::fs::rename(&copy, &partial).unwrap();
    let other = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::rename(&partial, &copy).unwrap();
    });

    memory.scrub(&none()).await.unwrap();
    assert_eq!(memory.clean_copies(&none()).await, [Ok(1)]);
    other.await.unwrap();
    assert_eq!(memory.files_with(KEY), [""; 0]);
}
