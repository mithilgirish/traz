use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Database abstraction over a local libSQL store.
///
/// All event persistence flows through this struct.
pub struct Db {
    pub(crate) conn: libsql::Connection,
    pub(crate) path: PathBuf,
    pub config: traz_core::TrazConfig,
    /// Serializes multi-statement write transactions. All callers share one
    /// libSQL connection, so two concurrent `BEGIN`s (e.g. parallel REST
    /// requests) would otherwise fail with "transaction within a transaction".
    pub(crate) write_lock: tokio::sync::Mutex<()>,
    /// The automatic backup taken by the destructive operation in progress,
    /// removed again if that operation does not commit. Only touched while
    /// `write_lock` is held.
    pub(crate) pending_backup: std::sync::Mutex<Option<PathBuf>>,
}

/// A connection setting applied every time the database is opened.
struct Pragma {
    name: &'static str,
    value: &'static str,
    /// What `PRAGMA <name>;` reports once the setting has taken effect.
    expected: &'static str,
}

/// How long a connection waits for others that write, as `busy_timeout` below.
pub(crate) const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(5000);

const CONNECTION_PRAGMAS: [Pragma; 4] = [
    Pragma {
        name: "journal_mode",
        value: "WAL",
        expected: "wal",
    },
    Pragma {
        name: "synchronous",
        value: "NORMAL",
        expected: "1",
    },
    Pragma {
        name: "foreign_keys",
        value: "ON",
        expected: "1",
    },
    Pragma {
        name: "busy_timeout",
        value: "5000",
        expected: "5000",
    },
];

/// Apply `pragma`, then read it back and fail only if the value is wrong.
///
/// Some pragmas (`journal_mode`, `busy_timeout`) answer the assignment with a
/// row and others answer with nothing, so the assignment goes through `query`,
/// which accepts both. `execute` treats a returned row as an error even though
/// SQLite has already applied the setting, which used to cause a false warning
/// on every open (#49). Reading the value back afterwards is what decides
/// whether the setting took effect.
async fn apply_pragma(conn: &libsql::Connection, pragma: &Pragma) -> Result<()> {
    let Pragma {
        name,
        value,
        expected,
    } = pragma;
    let mut rows = conn
        .query(&format!("PRAGMA {name} = {value};"), ())
        .await
        .with_context(|| format!("Failed to set PRAGMA {name} = {value}"))?;
    while rows.next().await?.is_some() {}

    let actual = read_pragma(conn, name)
        .await
        .with_context(|| format!("Failed to read back PRAGMA {name}"))?;
    if !actual.eq_ignore_ascii_case(expected) {
        anyhow::bail!("PRAGMA {name} = {value} did not take effect: it is '{actual}'");
    }
    Ok(())
}

/// The current value of a pragma, as text.
async fn read_pragma(conn: &libsql::Connection, name: &str) -> Result<String> {
    let mut rows = conn.query(&format!("PRAGMA {name};"), ()).await?;
    let row = rows
        .next()
        .await?
        .with_context(|| format!("PRAGMA {name} returned no row"))?;
    Ok(match row.get_value(0)? {
        libsql::Value::Integer(n) => n.to_string(),
        libsql::Value::Text(s) => s,
        other => format!("{other:?}"),
    })
}

impl Db {
    /// Open (or create) the database at `db_path` and run migrations.
    pub async fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).context("Failed to create database directory")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(metadata) = std::fs::metadata(parent) {
                    let mut perms = metadata.permissions();
                    perms.set_mode(0o700);
                    let _ = std::fs::set_permissions(parent, perms);
                }
            }
        }

        let db_path_str = db_path
            .to_str()
            .context("Database path is not valid UTF-8")?;
        let db = libsql::Builder::new_local(db_path_str)
            .build()
            .await
            .context("Failed to build local libSQL database")?;
        let conn = db
            .connect()
            .context("Failed to connect to local libSQL database")?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(metadata) = std::fs::metadata(db_path) {
                let mut perms = metadata.permissions();
                perms.set_mode(0o600);
                let _ = std::fs::set_permissions(db_path, perms);
            }
        }

        // Tune SQLite/libSQL for single-user, local-first workloads. A setting
        // that cannot be applied is not fatal (e.g. WAL on a read-only file
        // system), but it is reported.
        for pragma in &CONNECTION_PRAGMAS {
            if let Err(e) = apply_pragma(&conn, pragma).await {
                tracing::warn!("{e:#}");
            }
        }

        let config = traz_core::TrazConfig::resolve();
        // Before anything is written or read. Also without any: they can have been
        // taken out of the file since this process opened a memory.
        traz_core::redact::set_own_patterns(&config.secret_patterns);
        let db_instance = Self {
            conn,
            path: db_path.to_path_buf(),
            config,
            write_lock: tokio::sync::Mutex::new(()),
            pending_backup: std::sync::Mutex::new(None),
        };
        db_instance
            .migrate()
            .await
            .context("Failed to run database migrations")?;

        Ok(db_instance)
    }

    /// Returns the filesystem path of the database file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Check if the compiled SQLite version has FTS5 support enabled.
    pub async fn check_fts5_support(&self) -> bool {
        self.conn
            .execute_batch(
                "CREATE VIRTUAL TABLE temp.temp_fts USING fts5(dummy);
             DROP TABLE temp.temp_fts;",
            )
            .await
            .is_ok()
    }

    pub async fn migrate(&self) -> Result<()> {
        // Step 1: Create table if completely new
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS events (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                uuid        TEXT,
                tool        TEXT    NOT NULL,
                type        TEXT    NOT NULL,
                title       TEXT    NOT NULL,
                summary     TEXT,
                files       TEXT,
                metadata    TEXT,
                tags        TEXT,
                session_id  TEXT,
                diff        TEXT,
                branch_name TEXT,
                parent_event_id INTEGER,
                is_checkpoint BOOLEAN DEFAULT FALSE,
                agent_id    TEXT,
                timestamp   TEXT    NOT NULL,
                created_at  TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
                supersedes  TEXT
            );",
            )
            .await?;

        // Step 2: Add columns that may be missing from older schemas
        self.add_column_if_missing("uuid", "TEXT").await?;
        self.add_column_if_missing("metadata", "TEXT").await?;
        self.add_column_if_missing("tags", "TEXT").await?;
        self.add_column_if_missing("session_id", "TEXT").await?;
        self.add_column_if_missing("diff", "TEXT").await?;
        self.add_column_if_missing("branch_name", "TEXT").await?;
        self.add_column_if_missing("parent_event_id", "INTEGER")
            .await?;
        if self
            .add_column_if_missing("is_checkpoint", "BOOLEAN DEFAULT FALSE")
            .await?
        {
            // Before this column, a checkpoint was an event of type
            // `checkpoint` (v0.1.0). Without this they would stop being
            // checkpoints on upgrade.
            mark_legacy_checkpoints(&self.conn, "events").await?;
        }
        self.add_column_if_missing("agent_id", "TEXT").await?;
        self.add_column_if_missing("supersedes", "TEXT").await?;

        // Step 3: Create indexes (safe now that all columns exist)
        self.conn
            .execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_events_tool         ON events(tool);
                 CREATE INDEX IF NOT EXISTS idx_events_type         ON events(type);
                 CREATE INDEX IF NOT EXISTS idx_events_timestamp    ON events(timestamp);
                 CREATE INDEX IF NOT EXISTS idx_events_branch_name  ON events(branch_name);
                 CREATE INDEX IF NOT EXISTS idx_events_is_checkpoint ON events(is_checkpoint);
                 CREATE INDEX IF NOT EXISTS idx_events_parent_event_id ON events(parent_event_id);
                 CREATE INDEX IF NOT EXISTS idx_events_agent_id     ON events(agent_id);
                 CREATE INDEX IF NOT EXISTS idx_events_uuid         ON events(uuid);
                 CREATE INDEX IF NOT EXISTS idx_events_supersedes   ON events(supersedes)
                     WHERE supersedes IS NOT NULL;",
            )
            .await?;

        // Step 4: Create event_embeddings table
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS event_embeddings (
                id INTEGER PRIMARY KEY,
                event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
                vector BLOB NOT NULL,
                model_version TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_embeddings_event_id ON event_embeddings(event_id);",
            )
            .await?;

        // Step 5: Create FTS5 virtual table and triggers for event search
        // Check if the FTS table already exists to avoid expensive initialization on every startup.
        let mut fts_exists = false;
        if let Ok(mut rows) = self
            .conn
            .query(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='events_fts'",
                (),
            )
            .await
        {
            fts_exists = matches!(rows.next().await, Ok(Some(_)));
        }

        if !fts_exists {
            self.conn
                .execute_batch(
                    "CREATE VIRTUAL TABLE events_fts USING fts5(
                        title,
                        summary,
                        type,
                        tool,
                        files,
                        tags,
                        content='events',
                        content_rowid='id',
                        tokenize='porter unicode61'
                     );

                     CREATE TRIGGER events_ai AFTER INSERT ON events BEGIN
                         INSERT INTO events_fts(rowid, title, summary, type, tool, files, tags)
                         VALUES (new.id, new.title, new.summary, new.type, new.tool, new.files, new.tags);
                     END;

                     CREATE TRIGGER events_ad AFTER DELETE ON events BEGIN
                         INSERT INTO events_fts(events_fts, rowid, title, summary, type, tool, files, tags)
                         VALUES ('delete', old.id, old.title, old.summary, old.type, old.tool, old.files, old.tags);
                     END;

                     CREATE TRIGGER events_au AFTER UPDATE ON events BEGIN
                         INSERT INTO events_fts(events_fts, rowid, title, summary, type, tool, files, tags)
                         VALUES ('delete', old.id, old.title, old.summary, old.type, old.tool, old.files, old.tags);
                         INSERT INTO events_fts(rowid, title, summary, type, tool, files, tags)
                         VALUES (new.id, new.title, new.summary, new.type, new.tool, new.files, new.tags);
                     END;

                     -- Rebuild the entire FTS index from the external content table.
                     -- This runs once upon table creation.
                     INSERT INTO events_fts(events_fts) VALUES('rebuild');"
                )
                .await?;
        }

        // Step 6: Create the tables of internal notes and saved prompts
        self.conn
            .execute_batch(crate::queries::notes::CREATE_TABLE)
            .await?;
        self.conn
            .execute_batch(crate::queries::prompts::CREATE_TABLE)
            .await?;

        // Step 7: Note the format. Without that the memory works as well, say in a file
        // that this user may only read.
        if let Err(e) = self.note_format().await {
            tracing::warn!("Could not note the format of the memory: {e:#}");
        }

        Ok(())
    }

    /// Add column `col` to `events` unless it is there; returns whether it
    /// was added.
    async fn add_column_if_missing(&self, col: &str, def: &str) -> Result<bool> {
        Ok(!self.has_column(col).await? && self.add_column(col, def).await?)
    }

    async fn has_column(&self, col: &str) -> Result<bool> {
        let mut rows = self.conn.query("PRAGMA table_info(events);", ()).await?;
        let mut exists = false;
        while let Some(row) = rows.next().await? {
            let name: String = row.get(1)?;
            if name == col {
                exists = true;
            }
        }
        Ok(exists)
    }

    /// Add column `col` to `events`; returns false if another program did it
    /// first. After an update, several AI tools can start at the same moment
    /// and all find that the column is missing.
    async fn add_column(&self, col: &str, def: &str) -> Result<bool> {
        let sql = format!("ALTER TABLE events ADD COLUMN {} {};", col, def);
        let Err(e) = self.conn.execute(&sql, ()).await else {
            return Ok(true);
        };
        if self.has_column(col).await.unwrap_or(false) {
            return Ok(false);
        }
        Err(e.into())
    }
}

/// Mark the events of type `checkpoint` in `table` as checkpoints, for
/// memory written before the `is_checkpoint` column existed.
pub(crate) async fn mark_legacy_checkpoints(conn: &libsql::Connection, table: &str) -> Result<()> {
    conn.execute(
        &format!(
            "UPDATE {table} SET is_checkpoint = 1 \
             WHERE type = 'checkpoint' AND COALESCE(is_checkpoint, 0) = 0"
        ),
        (),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn get_temp_db_path() -> (PathBuf, PathBuf) {
        let ts = uuid::Uuid::new_v4().to_string();
        let temp_dir = std::env::temp_dir().join(format!("traz_database_test_{}", ts));
        fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("traz.db");
        (db_path, temp_dir)
    }

    #[tokio::test]
    async fn test_db_open_and_migrations() {
        let (db_path, temp_dir) = get_temp_db_path();

        // 1. Open the DB (which runs migrations)
        let db = Db::open(&db_path).await.expect("Failed to open database");
        assert_eq!(db.path(), db_path);

        // Verify the database file exists
        assert!(db_path.exists());

        // On Unix, check that the file and parent directory have the correct permissions (0o600 and 0o700)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_meta = fs::metadata(&db_path).unwrap();
            let parent_meta = fs::metadata(&temp_dir).unwrap();
            assert_eq!(file_meta.permissions().mode() & 0o777, 0o600);
            assert_eq!(parent_meta.permissions().mode() & 0o777, 0o700);
        }

        // Verify tables are created by running simple query
        {
            let mut rows = db.conn
                .query(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('events', 'event_embeddings')",
                    (),
                )
                .await
                .unwrap();
            let row = rows.next().await.unwrap().unwrap();
            let table_count: i64 = row.get(0).unwrap();
            assert_eq!(table_count, 2);
        }

        // 2. Test FTS5 support call
        let _has_fts5 = db.check_fts5_support().await;

        // 3. Clean up
        drop(db);
        fs::remove_dir_all(temp_dir).unwrap();
    }

    #[tokio::test]
    async fn a_column_that_another_program_just_added_is_no_error() {
        let (db_path, temp_dir) = get_temp_db_path();
        let first = Db::open(&db_path).await.unwrap();
        let second = Db::open(&db_path).await.unwrap();
        for db in [&first, &second] {
            assert!(!db.has_column("late").await.unwrap());
        }

        assert!(first.add_column("late", "TEXT").await.unwrap());
        assert!(!second.add_column("late", "TEXT").await.unwrap());
        assert!(second.has_column("late").await.unwrap());
        // Any other problem is still one.
        assert!(second.add_column("bad", "TEXT (").await.is_err());

        drop((first, second));
        fs::remove_dir_all(temp_dir).unwrap();
    }

    #[tokio::test]
    async fn test_db_migrate_idempotent() {
        let (db_path, temp_dir) = get_temp_db_path();

        let db = Db::open(&db_path).await.unwrap();

        // Running migrate again shouldn't fail or corrupt data
        let res = db.migrate().await;
        assert!(res.is_ok());

        // Test add_column_if_missing logic
        {
            // Try to add an existing column - should not fail
            db.add_column_if_missing("title", "TEXT").await.unwrap();

            // Add a new column that's not there
            db.add_column_if_missing("some_new_test_field", "TEXT")
                .await
                .unwrap();

            // Verify new column exists
            let stmt = db.conn.prepare("SELECT COUNT(*) FROM pragma_table_info('events') WHERE name='some_new_test_field'").await.unwrap();
            let mut rows = stmt.query(()).await.unwrap();
            let row = rows.next().await.unwrap().unwrap();
            let count: i64 = row.get(0).unwrap();
            assert!(count > 0);
        }

        drop(db);
        fs::remove_dir_all(temp_dir).unwrap();
    }

    /// #49: every pragma set on open must actually be in effect, and setting
    /// one that answers with a row (busy_timeout) must not count as a failure.
    #[tokio::test]
    async fn test_open_applies_every_connection_pragma() {
        let (db_path, temp_dir) = get_temp_db_path();
        let db = Db::open(&db_path).await.unwrap();

        for (name, expected) in [
            ("busy_timeout", "5000"),
            ("foreign_keys", "1"),
            ("synchronous", "1"),
            ("journal_mode", "wal"),
        ] {
            assert_eq!(
                read_pragma(&db.conn, name).await.unwrap(),
                expected,
                "{name}"
            );
        }
        for pragma in &CONNECTION_PRAGMAS {
            apply_pragma(&db.conn, pragma)
                .await
                .unwrap_or_else(|e| panic!("{} reported a failure: {e:#}", pragma.name));
        }

        drop(db);
        fs::remove_dir_all(temp_dir).unwrap();
    }

    /// A setting SQLite silently refuses is still reported: an in-memory
    /// database cannot use WAL and stays in "memory" mode.
    #[tokio::test]
    async fn test_apply_pragma_reports_a_setting_that_did_not_take_effect() {
        let db = libsql::Builder::new_local(":memory:")
            .build()
            .await
            .unwrap();
        let conn = db.connect().unwrap();

        let err = apply_pragma(&conn, &CONNECTION_PRAGMAS[0])
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "PRAGMA journal_mode = WAL did not take effect: it is 'memory'"
        );
    }
}
