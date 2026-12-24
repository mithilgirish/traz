//! Database backups: automatic snapshots before every delete, manual
//! snapshots, and restoring from either.
//!
//! # Where backups live
//!
//! In a `backups/` folder next to the database: `.traz/backups/` for a
//! project, or the global data directory's `traz/backups/`. File names
//! encode the kind, time (UTC, to the millisecond) and, for automatic
//! backups, the operation that triggered them:
//!
//! ```text
//! auto-20261220T101530123Z-rollback.db
//! manual-20261220T101530123Z.db
//! ```
//!
//! Only files that match this pattern are ever listed or removed, so other
//! files in the folder are left alone.
//!
//! # Consistency
//!
//! A destructive operation calls [`Db::backup_before_delete`] inside its
//! `IMMEDIATE` transaction, after deciding what it will delete. The snapshot
//! is written by `VACUUM INTO` on a *second* connection: holding the write
//! lock means no process can commit in between, and a separate connection
//! only sees committed data. So the backup is exactly the state the
//! operation started from, even when another traz process (such as a running
//! `traz mcp`) shares the database. `VACUUM` cannot run inside a transaction,
//! which is why the operation's own connection is not used.
//!
//! The snapshot is written under a `.partial` name, synced, then renamed, so
//! an interrupted backup never looks like a complete one.
//!
//! # Retention
//!
//! After each automatic backup only the newest `backup_keep` automatic
//! backups are kept (default 5; `0` turns automatic backups off). Manual
//! backups are never removed automatically.
//!
//! # Restoring
//!
//! [`Db::restore_backup`] replaces the contents of the live database instead
//! of swapping the file, so processes that have it open keep working and see
//! the restored memory. The backup is copied to a scratch file first (the
//! backup itself is never opened for writing), checked, attached, and copied
//! in within one `IMMEDIATE` transaction that starts with a safety backup of
//! the current memory. Backups from older traz versions, whose tables may
//! lack newer columns, restore with those columns left at their defaults.
//!
//! Only events are replaced. Internal notes are merged, so that a restore,
//! usually done to undo a delete in the timeline, never removes a note or
//! takes back a later change to one: see
//! [`crate::queries::notes::merge_notes`]. So are saved prompts.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDateTime, Utc};
use traz_core::redact::REDACTED;

use crate::database::Db;
use crate::queries::dag::{count, finish};
use crate::queries::helpers::Merged;
use crate::queries::notes::merge_notes;
use crate::queries::prompts::merge_prompts;

const BACKUP_DIR: &str = "backups";
const AUTO_PREFIX: &str = "auto-";
const MANUAL_PREFIX: &str = "manual-";
const DAILY_PREFIX: &str = "daily-";
const EXTENSION: &str = ".db";
const PARTIAL_SUFFIX: &str = ".partial";
const STAGING_PREFIX: &str = ".restore-";
/// `20261220T101530123Z`: sorts in time order as text.
const STAMP_FORMAT: &str = "%Y%m%dT%H%M%S%3fZ";
const STAMP_LEN: usize = 19;
/// Schema name the backup is attached under while restoring.
const SOURCE: &str = "traz_restore_src";
/// Columns a backup's `events` table must have to be restorable.
const REQUIRED_EVENT_COLUMNS: [&str; 5] = ["id", "tool", "type", "title", "timestamp"];

/// Why a backup was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    /// Something was about to be deleted.
    Automatic,
    /// Somebody asked for it.
    Manual,
    /// It is a safety copy; see [`Db::save_safety_copy`].
    Daily,
}

/// A backup file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    pub kind: BackupKind,
    /// For automatic backups, the operation that was about to delete
    /// (`rollback`, `rewind`, `compress`, `rollup`, `delete` or `restore`).
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub size_bytes: u64,
    /// Disambiguates backups taken in the same millisecond.
    sequence: u32,
}

impl Backup {
    /// The file name, e.g. `auto-20261220T101530123Z-rollback.db`.
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Parse a backup file name. Returns `None` for any other file.
    fn parse(path: &Path) -> Option<(BackupKind, DateTime<Utc>, Option<String>, u32)> {
        let name = path.file_name()?.to_str()?;
        let stem = name.strip_suffix(EXTENSION)?;
        let (kind, rest) = if let Some(rest) = stem.strip_prefix(AUTO_PREFIX) {
            (BackupKind::Automatic, rest)
        } else if let Some(rest) = stem.strip_prefix(DAILY_PREFIX) {
            (BackupKind::Daily, rest)
        } else {
            (BackupKind::Manual, stem.strip_prefix(MANUAL_PREFIX)?)
        };
        let stamp = rest.get(..STAMP_LEN)?;
        let created_at = NaiveDateTime::parse_from_str(stamp, STAMP_FORMAT)
            .ok()?
            .and_utc();

        let mut reason = None;
        let mut sequence = 0;
        let tail = &rest[STAMP_LEN..];
        if !tail.is_empty() {
            for part in tail.strip_prefix('-')?.split('-') {
                if let Ok(n) = part.parse::<u32>() {
                    sequence = n;
                } else if reason.is_none()
                    && kind == BackupKind::Automatic
                    && !part.is_empty()
                    && part.bytes().all(|b| b.is_ascii_lowercase())
                {
                    reason = Some(part.to_owned());
                } else {
                    return None;
                }
            }
        }
        Some((kind, created_at, reason, sequence))
    }

    fn from_path(path: PathBuf) -> Option<Self> {
        let (kind, created_at, reason, sequence) = Self::parse(&path)?;
        let size_bytes = std::fs::metadata(&path).ok()?.len();
        Some(Self {
            path,
            kind,
            reason,
            created_at,
            size_bytes,
            sequence,
        })
    }
}

/// What a backup contains, for a confirmation prompt before restoring it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupSummary {
    pub events: u64,
    /// Timestamp of the newest event, if any.
    pub newest_event_at: Option<String>,
    /// Internal notes, without the deleted ones.
    pub notes: u64,
    pub prompts: u64,
}

impl BackupSummary {
    /// How many things there are to bring back.
    pub fn total(&self) -> u64 {
        self.events + self.notes + self.prompts
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

/// Result of [`Db::restore_backup`].
#[derive(Debug, Clone)]
pub struct RestoreOutcome {
    pub restored_events: u64,
    pub restored_embeddings: u64,
    /// Internal notes added from the backup, or replaced with its version
    /// because that was the later one.
    pub restored_notes: u64,
    /// How many of these got a new number, because another note has theirs.
    pub renumbered_notes: u64,
    /// Saved prompts added from the backup, or replaced with its version because
    /// more had come of them there.
    pub restored_prompts: u64,
    /// How many of these got a new number, because another prompt has theirs.
    pub renumbered_prompts: u64,
    /// Events that were in the database before the restore.
    pub replaced_events: u64,
    /// The backup of the memory as it was just before the restore, unless
    /// automatic backups are turned off.
    pub safety_backup: Option<Backup>,
    /// How many things in the backup held secrets. They came without them.
    pub cleaned: usize,
    /// The events without a secret that they had, now or before an earlier
    /// `traz scrub`, and so without the vector for semantic search that was made
    /// from it. See [`Db::embed_events`].
    pub without_vectors: Vec<i64>,
}

/// Why a backup could not be made, found or restored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupError {
    /// The database is in memory, so there is no file to back up.
    InMemory,
    NotFound {
        path: PathBuf,
    },
    /// The file is not a usable traz database.
    Invalid {
        path: PathBuf,
        reason: String,
    },
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InMemory => write!(f, "This database is in memory, so it has no backups"),
            Self::NotFound { path } => write!(
                f,
                "No backup at {}. Run `traz backup --list` to see the available backups",
                path.display()
            ),
            Self::Invalid { path, reason } => write!(
                f,
                "{} is not a usable traz backup ({reason}); nothing was changed",
                path.display()
            ),
        }
    }
}

impl std::error::Error for BackupError {}

impl Db {
    /// The folder backups are written to, or `None` for an in-memory database.
    pub fn backup_dir(&self) -> Option<PathBuf> {
        if is_in_memory(&self.path) {
            return None;
        }
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Some(parent.join(BACKUP_DIR))
    }

    /// Take a manual backup now. Manual backups are kept until deleted by
    /// hand.
    pub async fn backup(&self) -> Result<Backup> {
        let dir = self.backup_dir().ok_or(BackupError::InMemory)?;
        self.write_snapshot(&dir, BackupKind::Manual, None).await
    }

    /// Every backup, newest first. An absent folder means no backups.
    pub fn backups(&self) -> Result<Vec<Backup>> {
        let Some(dir) = self.backup_dir() else {
            return Ok(Vec::new());
        };
        list_backups(&dir)
    }

    /// Take an automatic backup before `operation` deletes events, then
    /// apply retention. Returns `None` when automatic backups are off or the
    /// database is in memory.
    ///
    /// Call it inside the operation's `IMMEDIATE` transaction, after deciding
    /// that something will be deleted and before committing; see the module
    /// docs. An error must abort the operation: deleting without the backup
    /// the user relies on is worse than not deleting.
    pub(crate) async fn backup_before_delete(&self, operation: &str) -> Result<Option<Backup>> {
        let keep = self.config.backup_keep;
        let Some(dir) = self.backup_dir().filter(|_| keep > 0) else {
            return Ok(None);
        };
        let backup = self
            .write_snapshot(&dir, BackupKind::Automatic, Some(operation))
            .await
            .with_context(|| {
                format!(
                    "Could not back up the database before {operation}; nothing was deleted. \
                     Check free disk space and permissions for {}, or set backup_keep = 0 \
                     in config.toml to turn automatic backups off",
                    dir.display()
                )
            })?;
        *self
            .pending_backup
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(backup.path.clone());
        Ok(Some(backup))
    }

    /// Commit (or roll back) a destructive operation's transaction, then
    /// apply retention.
    ///
    /// Retention runs only after a successful commit: pruning inside the
    /// transaction would delete an old backup even when the operation then
    /// fails, and a restore could delete the very backup it restores from.
    /// `protect` (the restore's source) is never pruned.
    pub(crate) async fn finish_delete<T>(
        &self,
        tx: libsql::Transaction,
        result: Result<T>,
        operation: &str,
        protect: Option<&Path>,
    ) -> Result<T> {
        let pending = self
            .pending_backup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let value = match finish(tx, result, operation).await {
            Ok(value) => value,
            Err(err) => {
                // Nothing changed, so the backup duplicates the current state
                // and would only push a useful one out of retention.
                if let Some(path) = pending
                    && let Err(e) = std::fs::remove_file(&path)
                {
                    tracing::warn!("Could not remove unused backup {}: {e}", path.display());
                }
                return Err(err);
            }
        };
        let keep = self.config.backup_keep;
        if let Some(dir) = self.backup_dir().filter(|_| keep > 0)
            // Retention failing leaves an extra file; it is not worth
            // reporting the committed operation as failed.
            && let Err(e) = prune(&dir, keep, protect)
        {
            tracing::warn!("Could not remove old backups in {}: {e:#}", dir.display());
        }
        Ok(value)
    }

    /// Find a backup given as a path, or as a file name in the backup folder
    /// or among the safety copies.
    pub fn resolve_backup(&self, name_or_path: &str) -> Result<PathBuf> {
        let given = PathBuf::from(name_or_path);
        if given.is_file() {
            return Ok(given);
        }
        for dir in [self.backup_dir(), self.safety_dir()].into_iter().flatten() {
            let in_dir = dir.join(&given);
            if given.components().count() == 1 && in_dir.is_file() {
                return Ok(in_dir);
            }
        }
        Err(BackupError::NotFound { path: given }.into())
    }

    /// How many events a backup holds, checking that it is a usable traz
    /// database. Changes nothing.
    pub async fn inspect_backup(&self, source: &Path) -> Result<BackupSummary> {
        let _write_guard = self.write_lock.lock().await;
        let staged = self.stage(source)?;
        self.attach(&staged.path, source).await?;
        let result = async {
            check_source(&self.conn, SOURCE, source).await?;
            let mut rows = self
                .conn
                .query(
                    &format!("SELECT COUNT(*), MAX(timestamp) FROM {SOURCE}.events"),
                    (),
                )
                .await?;
            let row = rows.next().await?.context("COUNT returned no row")?;
            let count = async |table: &str, condition: &str| {
                // Backups from before there was such a table do not have it.
                if !table_exists(&self.conn, SOURCE, table).await? {
                    return anyhow::Ok(0);
                }
                let sql = format!("SELECT COUNT(*) FROM {SOURCE}.{table} WHERE {condition}");
                let mut rows = self.conn.query(&sql, ()).await?;
                let row = rows.next().await?.context("COUNT returned no row")?;
                Ok(row.get::<i64>(0)?.max(0) as u64)
            };
            let notes = count("notes", "deleted_at IS NULL").await?;
            let prompts = count("prompts", "TRUE").await?;
            Ok(BackupSummary {
                events: row.get::<i64>(0)?.max(0) as u64,
                newest_event_at: row.get::<Option<String>>(1)?,
                notes,
                prompts,
            })
        }
        .await;
        self.detach().await;
        result
    }

    /// Replace the timeline with that of the backup at `source`, and bring in
    /// the internal notes and saved prompts that are missing here or were changed
    /// later there.
    ///
    /// The current memory is backed up first (unless automatic backups are
    /// off), and everything happens in one transaction: if anything fails,
    /// the database is unchanged. The backup file itself is not modified.
    /// Secrets in it are left out, so that it does not bring back what
    /// `traz scrub` removed here.
    pub async fn restore_backup(&self, source: &Path) -> Result<RestoreOutcome> {
        let _write_guard = self.write_lock.lock().await;
        let staged = self.stage(source)?;
        // If that fails, the check below says why. Should it find nothing wrong,
        // the memory is worth more than this: the secrets are hidden when they
        // are shown, and `traz doctor` tells about them.
        let cleaned = crate::scrub::clean_scratch(&staged.path)
            .await
            .inspect_err(|e| tracing::warn!("Could not remove secrets from the backup: {e:#}"))
            .unwrap_or_default();
        // ATTACH is not allowed inside a transaction, so it comes first.
        self.attach(&staged.path, source).await?;
        let result = async {
            check_source(&self.conn, SOURCE, source).await?;
            let tx = self
                .conn
                .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
                .await?;
            let result = self.restore_in_tx(&tx).await;
            self.finish_delete(tx, result, "restore", Some(source))
                .await
        }
        .await;
        self.detach().await;
        let result = result.map(|outcome| RestoreOutcome { cleaned, ..outcome });
        result.with_context(|| {
            format!(
                "Restoring {} failed; the current memory was not changed",
                source.display()
            )
        })
    }

    async fn restore_in_tx(&self, tx: &libsql::Transaction) -> Result<RestoreOutcome> {
        let replaced_events = count(tx, "SELECT COUNT(*) FROM main.events", ()).await?;
        // An empty database has nothing to lose, so it is not backed up.
        let notes = count(tx, "SELECT COUNT(*) FROM main.notes", ()).await?;
        let prompts = count(tx, "SELECT COUNT(*) FROM main.prompts", ()).await?;
        let safety_backup = if replaced_events > 0 || notes > 0 || prompts > 0 {
            self.backup_before_delete("restore").await?
        } else {
            None
        };

        let event_columns = shared_columns(tx, "events").await?;
        let embedding_columns = if table_exists(tx, SOURCE, "event_embeddings").await? {
            shared_columns(tx, "event_embeddings").await?
        } else {
            Vec::new()
        };

        tx.execute("DELETE FROM main.event_embeddings", ()).await?;
        tx.execute("DELETE FROM main.events", ()).await?;

        let cols = event_columns.join(", ");
        let restored_events = tx
            .execute(
                &format!(
                    "INSERT INTO main.events ({cols}) SELECT {cols} FROM {SOURCE}.events ORDER BY id"
                ),
                (),
            )
            .await?;

        let restored_embeddings = if embedding_columns.is_empty() {
            0
        } else {
            let cols = embedding_columns.join(", ");
            // Embeddings of events missing from the backup would violate the
            // foreign key, so only those of restored events are copied.
            tx.execute(
                &format!(
                    "INSERT INTO main.event_embeddings ({cols}) SELECT {cols} \
                     FROM {SOURCE}.event_embeddings \
                     WHERE event_id IN (SELECT id FROM main.events)"
                ),
                (),
            )
            .await?
        };

        let lost = "SELECT id FROM main.events \
                    WHERE (instr(title, ?1) > 0 OR instr(summary, ?1) > 0) \
                      AND id NOT IN (SELECT event_id FROM main.event_embeddings) ORDER BY id";
        let mut rows = tx.query(lost, [REDACTED]).await?;
        let mut without_vectors = Vec::new();
        while let Some(row) = rows.next().await? {
            without_vectors.push(row.get(0)?);
        }
        drop(rows);

        // A backup from before the `is_checkpoint` column (v0.1.0) marks
        // checkpoints by type only.
        if !event_columns.iter().any(|c| c == "is_checkpoint") {
            crate::database::mark_legacy_checkpoints(tx, "main.events").await?;
        }

        // The insert trigger already indexed every row; rebuilding makes the
        // index match the restored rows exactly, whatever state it was in.
        tx.execute("INSERT INTO events_fts(events_fts) VALUES('rebuild')", ())
            .await?;

        // Backups from before there were notes have no such table.
        let notes = if table_exists(tx, SOURCE, "notes").await? {
            let columns = shared_columns(tx, "notes").await?;
            merge_notes(tx, SOURCE, &columns).await?
        } else {
            Merged::default()
        };
        let prompts = if table_exists(tx, SOURCE, "prompts").await? {
            let columns = shared_columns(tx, "prompts").await?;
            merge_prompts(tx, SOURCE, &columns).await?
        } else {
            Merged::default()
        };

        Ok(RestoreOutcome {
            restored_events,
            restored_embeddings,
            restored_notes: notes.restored,
            renumbered_notes: notes.renumbered,
            restored_prompts: prompts.restored,
            renumbered_prompts: prompts.renumbered,
            replaced_events,
            safety_backup,
            cleaned: 0,
            without_vectors,
        })
    }

    /// Copy `source` to a scratch file next to the backups.
    fn stage(&self, source: &Path) -> Result<Staged> {
        let dir = self.backup_dir().ok_or(BackupError::InMemory)?;
        if !source.is_file() {
            return Err(BackupError::NotFound {
                path: source.to_path_buf(),
            }
            .into());
        }
        if same_file(source, &self.path) {
            return Err(BackupError::Invalid {
                path: source.to_path_buf(),
                reason: "it is the database being restored into".into(),
            }
            .into());
        }
        create_private_dir(&dir)?;
        Staged::copy_of(source, &dir)
    }

    /// Attach the scratch copy at `staged` of the backup at `source`.
    async fn attach(&self, staged: &Path, source: &Path) -> Result<()> {
        self.conn
            .execute(
                &format!("ATTACH DATABASE ?1 AS {SOURCE}"),
                [path_str(staged)?],
            )
            .await
            .map_err(|e| BackupError::Invalid {
                path: source.to_path_buf(),
                reason: e.to_string(),
            })?;
        Ok(())
    }

    async fn detach(&self) {
        if let Err(e) = self
            .conn
            .execute(&format!("DETACH DATABASE {SOURCE}"), ())
            .await
        {
            tracing::warn!("Failed to detach the backup after restoring: {e}");
        }
    }

    /// Write a consistent snapshot of the committed database into `dir`.
    pub(crate) async fn write_snapshot(
        &self,
        dir: &Path,
        kind: BackupKind,
        reason: Option<&str>,
    ) -> Result<Backup> {
        create_private_dir(dir)?;
        remove_unfinished(dir);
        let (final_path, partial_path) = unique_paths(dir, kind, reason)?;

        // A second connection: VACUUM cannot run inside the caller's
        // transaction, and this one only sees committed data.
        let database = libsql::Builder::new_local(path_str(&self.path)?)
            .build()
            .await
            .context("Failed to open the database for backup")?;
        let conn = database
            .connect()
            .context("Failed to connect to the database for backup")?;
        let mut rows = conn.query("PRAGMA busy_timeout = 5000;", ()).await?;
        while rows.next().await?.is_some() {}
        drop(rows);

        let vacuum = conn
            .execute("VACUUM INTO ?1", [path_str(&partial_path)?])
            .await;
        drop(conn);
        drop(database);
        if let Err(e) = vacuum {
            let _ = std::fs::remove_file(&partial_path);
            return Err(anyhow::Error::new(e).context("VACUUM INTO failed"));
        }

        if let Err(e) = put_in_place(&partial_path, &final_path) {
            let _ = std::fs::remove_file(&partial_path);
            return Err(e.context("Failed to finish writing the backup"));
        }

        Backup::from_path(final_path.clone())
            .with_context(|| format!("Backup {} vanished after writing", final_path.display()))
    }
}

/// Give the complete file `partial` its name in the same folder. If another file
/// has that name, `partial` replaces it.
pub(crate) fn put_in_place(partial: &Path, path: &Path) -> Result<()> {
    // Windows only flushes through a handle opened for writing.
    std::fs::OpenOptions::new()
        .write(true)
        .open(partial)?
        .sync_all()?;
    std::fs::rename(partial, path)?;
    set_private_file(path);
    sync_dir(path.parent().unwrap_or(Path::new(".")));
    Ok(())
}

/// A scratch file next to the backups, removed when dropped.
pub(crate) struct Staged {
    pub(crate) path: PathBuf,
}

impl Staged {
    /// A copy of the backup `source` in `dir`, so that reading it never writes to
    /// the backup itself (opening a WAL database creates files beside it).
    ///
    /// traz's own backups are single files. A source that is another live
    /// database in WAL mode may hold its latest changes in a `-wal` file
    /// beside it, so that is copied too and SQLite applies it when the copy
    /// is opened; without it those changes would be silently missing.
    pub(crate) fn copy_of(source: &Path, dir: &Path) -> Result<Self> {
        let staged = Self {
            path: dir.join(format!(
                "{STAGING_PREFIX}{}-{}{EXTENSION}",
                std::process::id(),
                Utc::now().format(STAMP_FORMAT)
            )),
        };
        std::fs::copy(source, &staged.path)
            .with_context(|| format!("Failed to read the backup {}", source.display()))?;
        let wal = sidecar(source, "-wal");
        if wal.is_file() {
            std::fs::copy(&wal, sidecar(&staged.path, "-wal"))
                .with_context(|| format!("Failed to read {}", wal.display()))?;
        }
        Ok(staged)
    }

    /// The name for the new version of `backup` until it is complete.
    pub(crate) fn next_version_of(backup: &Path) -> Self {
        Self {
            path: sidecar(backup, PARTIAL_SUFFIX),
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let path = sidecar(&self.path, suffix);
            if path.exists()
                && let Err(e) = std::fs::remove_file(&path)
            {
                tracing::warn!("Failed to remove {}: {e}", path.display());
            }
        }
    }
}

/// Fail unless the backup, open as `schema`, passes SQLite's integrity check and
/// has an `events` table with the columns every traz version wrote. `source` is
/// where it is from.
pub(crate) async fn check_source(
    conn: &libsql::Connection,
    schema: &str,
    source: &Path,
) -> Result<()> {
    let invalid = |reason: String| BackupError::Invalid {
        path: source.to_path_buf(),
        reason,
    };
    let check = async {
        let mut rows = conn
            .query(&format!("PRAGMA {schema}.quick_check"), ())
            .await?;
        let first: Option<String> = match rows.next().await? {
            Some(row) => row.get::<Option<String>>(0)?,
            None => None,
        };
        anyhow::Ok(first)
    }
    .await;
    match check {
        Ok(Some(result)) if result == "ok" => {}
        Ok(other) => {
            return Err(invalid(format!(
                "integrity check failed: {}",
                other.unwrap_or_else(|| "no result".into())
            ))
            .into());
        }
        // Not a database at all ("file is not a database").
        Err(e) => return Err(invalid(e.to_string()).into()),
    }

    let columns = table_columns(conn, schema, "events").await?;
    if columns.is_empty() {
        return Err(invalid("it has no events table".into()).into());
    }
    let missing: Vec<&str> = REQUIRED_EVENT_COLUMNS
        .into_iter()
        .filter(|c| !columns.iter().any(|have| have == c))
        .collect();
    if !missing.is_empty() {
        return Err(invalid(format!("its events table lacks {}", missing.join(", "))).into());
    }
    Ok(())
}

/// Columns of `table` present in both the live database and the backup, in
/// the live table's order and quoted for SQL.
async fn shared_columns(conn: &libsql::Connection, table: &str) -> Result<Vec<String>> {
    let live = table_columns(conn, "main", table).await?;
    let source = table_columns(conn, SOURCE, table).await?;
    Ok(live
        .into_iter()
        .filter(|c| source.contains(c))
        .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
        .collect())
}

pub(crate) async fn table_columns(
    conn: &libsql::Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<String>> {
    let mut rows = conn
        .query(&format!("PRAGMA {schema}.table_info({table})"), ())
        .await?;
    let mut columns = Vec::new();
    while let Some(row) = rows.next().await? {
        columns.push(row.get::<String>(1)?);
    }
    Ok(columns)
}

pub(crate) async fn table_exists(
    conn: &libsql::Connection,
    schema: &str,
    table: &str,
) -> Result<bool> {
    Ok(!table_columns(conn, schema, table).await?.is_empty())
}

/// Backups in `dir`, newest first.
pub(crate) fn list_backups(dir: &Path) -> Result<Vec<Backup>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(anyhow::Error::new(e)
                .context(format!("Failed to list backups in {}", dir.display())));
        }
    };
    let mut backups: Vec<Backup> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| Backup::from_path(entry.path()))
        .collect();
    backups.sort_by(|a, b| {
        (b.created_at, b.sequence, b.file_name()).cmp(&(a.created_at, a.sequence, a.file_name()))
    });
    Ok(backups)
}

/// Keep the newest `keep` automatic backups and remove the rest. `protect`
/// is never removed and does not count towards `keep`.
fn prune(dir: &Path, keep: usize, protect: Option<&Path>) -> Result<()> {
    let protect = protect.and_then(|p| std::fs::canonicalize(p).ok());
    let automatic: Vec<Backup> = list_backups(dir)?
        .into_iter()
        .filter(|b| b.kind == BackupKind::Automatic)
        .filter(|b| protect.is_none() || std::fs::canonicalize(&b.path).ok() != protect)
        .collect();
    for old in automatic.into_iter().skip(keep) {
        std::fs::remove_file(&old.path)
            .with_context(|| format!("Failed to remove {}", old.path.display()))?;
    }
    Ok(())
}

/// How old a leftover `.partial` or restore scratch file must be before it
/// is treated as abandoned by an interrupted backup or restore.
const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Remove `.partial` and restore scratch files that an interrupted backup or
/// restore left behind. Recent ones may belong to one still running, so they
/// stay. These are returned.
pub(crate) fn remove_unfinished(dir: &Path) -> Vec<PathBuf> {
    let mut stay = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return stay;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let leftover = name.ends_with(PARTIAL_SUFFIX) || name.starts_with(STAGING_PREFIX);
        if !leftover || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let abandoned = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_AFTER);
        if !abandoned {
            stay.push(entry.path());
        } else if let Err(e) = std::fs::remove_file(entry.path()) {
            tracing::warn!("Could not remove leftover {}: {e}", entry.path().display());
            stay.push(entry.path());
        }
    }
    stay
}

/// Make a rename in `dir` durable on Unix, where it lives in the directory
/// entry. Windows offers no directory sync; NTFS journals the rename.
fn sync_dir(_dir: &Path) {
    #[cfg(unix)]
    if let Err(e) = std::fs::File::open(_dir).and_then(|d| d.sync_all()) {
        tracing::warn!("Could not sync {}: {e}", _dir.display());
    }
}

/// A file name for a new backup that is not taken, plus its `.partial` name.
fn unique_paths(dir: &Path, kind: BackupKind, reason: Option<&str>) -> Result<(PathBuf, PathBuf)> {
    let prefix = match kind {
        BackupKind::Automatic => AUTO_PREFIX,
        BackupKind::Manual => MANUAL_PREFIX,
        BackupKind::Daily => DAILY_PREFIX,
    };
    let stamp = Utc::now().format(STAMP_FORMAT).to_string();
    let reason = match (kind, reason) {
        (BackupKind::Automatic, Some(r)) => {
            debug_assert!(
                r.bytes().all(|b| b.is_ascii_lowercase()),
                "bad reason {r:?}"
            );
            format!("-{r}")
        }
        _ => String::new(),
    };
    // The sequence number is unique per kind and millisecond, whatever the
    // reason, so (time, sequence) orders backups exactly; see `list_backups`.
    let taken: Vec<u32> = std::fs::read_dir(dir)
        .with_context(|| format!("Failed to list backups in {}", dir.display()))?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let name = name.strip_suffix(PARTIAL_SUFFIX).unwrap_or(&name);
            if !name.starts_with(&format!("{prefix}{stamp}")) {
                return None;
            }
            Backup::parse(Path::new(name)).map(|(_, _, _, sequence)| sequence)
        })
        .collect();
    for sequence in (0..1000u32).filter(|n| !taken.contains(n)) {
        let suffix = if sequence == 0 {
            String::new()
        } else {
            format!("-{sequence}")
        };
        let name = format!("{prefix}{stamp}{reason}{suffix}{EXTENSION}");
        let final_path = dir.join(&name);
        let partial_path = dir.join(format!("{name}{PARTIAL_SUFFIX}"));
        if !final_path.exists() && !partial_path.exists() {
            return Ok((final_path, partial_path));
        }
    }
    anyhow::bail!(
        "Too many backups named {prefix}{stamp}{reason} in {}",
        dir.display()
    )
}

/// `path` with `suffix` appended to its file name (`traz.db` -> `traz.db-wal`).
pub(crate) fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn is_in_memory(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s == ":memory:" || s.starts_with("file::memory:")
}

pub(crate) fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("Path is not valid UTF-8: {}", path.display()))
}

/// Create `dir`, readable only by the owner on Unix: backups hold the same
/// data as the database.
pub(crate) fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("Failed to create the backup folder {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn set_private_file(_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o600));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(name: &str) -> Option<(BackupKind, DateTime<Utc>, Option<String>, u32)> {
        Backup::parse(Path::new(name))
    }

    #[test]
    fn parses_backup_names() {
        let (kind, at, reason, seq) = parse("auto-20261220T101530123Z-rollback.db").unwrap();
        assert_eq!(kind, BackupKind::Automatic);
        assert_eq!(at.to_rfc3339(), "2026-12-20T10:15:30.123+00:00");
        assert_eq!(reason.as_deref(), Some("rollback"));
        assert_eq!(seq, 0);

        assert_eq!(
            parse("auto-20261220T101530123Z-rewind-2.db").map(|p| (p.2, p.3)),
            Some((Some("rewind".into()), 2))
        );
        assert_eq!(
            parse("manual-20261220T101530123Z.db").map(|p| (p.0, p.2)),
            Some((BackupKind::Manual, None))
        );
        assert_eq!(
            parse("manual-20261220T101530123Z-3.db").map(|p| p.3),
            Some(3)
        );
    }

    #[test]
    fn ignores_files_that_are_not_backups() {
        for name in [
            "traz.db",
            "auto-20261220T101530123Z-rollback.db.partial",
            ".restore-1-20261220T101530123Z.db",
            "auto-2026.db",
            "auto-20261320T101530123Z.db",
            "auto-20261220T101530123Z-Rollback.db",
            "manual-20261220T101530123Z-rollback.db",
            "auto-20261220T101530123Zjunk.db",
            "notes.txt",
        ] {
            assert_eq!(parse(name), None, "{name}");
        }
    }
}
