//! Internal notes (see [`traz_core::note`]). They have their own table, so
//! nothing that shortens, rewinds or rolls back the timeline touches them.
//!
//! Deleting a note only marks it: for [`NOTE_TRASH_DAYS`] days it can be
//! brought back, and then the next change to any note removes it for good.
//! [`Db::purge_note`] does that at once.

use std::cmp::Reverse;
use std::fmt;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, SecondsFormat, SubsecRound, Utc};
use libsql::{Transaction, TransactionBehavior, params};
use traz_core::note::{Note, NoteState, NoteText, note_label};

use crate::database::Db;
use crate::queries::dag::finish;
use crate::queries::helpers::{MAX_FIELD_LEN, validate_field};

/// Days a deleted note can still be brought back.
pub const NOTE_TRASH_DAYS: i64 = 30;

const COLUMNS: &str = "id, uuid, title, text, author, updated_by, pinned, revision, \
                       created_at, updated_at, done_at, deleted_at";

pub(crate) const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS notes (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    uuid        TEXT    NOT NULL UNIQUE,
    title       TEXT    NOT NULL,
    text        TEXT    NOT NULL DEFAULT '',
    author      TEXT    NOT NULL,
    updated_by  TEXT    NOT NULL,
    pinned      INTEGER NOT NULL DEFAULT 0,
    revision    INTEGER NOT NULL DEFAULT 1,
    created_at  TEXT    NOT NULL,
    updated_at  TEXT    NOT NULL,
    done_at     TEXT,
    deleted_at  TEXT
);";

/// How long a deleted note can still be brought back: "12 days left".
pub fn note_time_left(note: &Note) -> String {
    let deleted = note.deleted_at.unwrap_or(note.updated_at);
    let days = NOTE_TRASH_DAYS - Utc::now().signed_duration_since(deleted).num_days();
    match days.clamp(0, NOTE_TRASH_DAYS) {
        0 => "last day".into(),
        1 => "1 day left".into(),
        days => format!("{days} days left"),
    }
}

/// What to change in a note; everything left out stays as it is. For a new
/// note, what it starts with.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoteChange<'a> {
    pub title: Option<&'a str>,
    pub text: Option<&'a str>,
    /// Goes below the text, on a line of its own.
    pub append: Option<&'a str>,
    pub done: Option<bool>,
    pub pinned: Option<bool>,
    /// Refuse the change if the note is not at this revision any more, so a
    /// change somebody else made meanwhile is not overwritten.
    pub revision: Option<i64>,
}

/// A note as it is stored now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedNote {
    pub note: Note,
    /// Whether the title or the text changed. Then the note has a new revision.
    pub edited: bool,
    /// The new text held a secret, which was replaced with `[REDACTED]`.
    pub hid_secret: bool,
}

/// How many notes there are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoteCounts {
    pub open: u64,
    pub done: u64,
    /// Recently deleted, so they can be brought back.
    pub deleted: u64,
}

/// Why a note was not changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteError {
    NotFound(i64),
    /// The note is among the recently deleted ones.
    Deleted(i64),
    /// Somebody changed the note since it was read.
    Changed {
        id: i64,
        by: String,
    },
}

impl fmt::Display for NoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "There is no internal note {}", note_label(*id)),
            Self::Deleted(id) => {
                let label = note_label(*id);
                write!(
                    f,
                    "Internal note {label} is deleted; `traz notes restore {label}` brings it back"
                )
            }
            Self::Changed { id, by } => write!(
                f,
                "Internal note {} was changed by {by} in the meantime",
                note_label(*id)
            ),
        }
    }
}

impl std::error::Error for NoteError {}

impl Db {
    /// Write a new note (`id` is `None`) or change one, as `by`.
    ///
    /// The result is cleaned and checked by [`NoteText`]. A change that leaves
    /// the note as it was writes nothing.
    pub async fn save_note(
        &self,
        id: Option<i64>,
        change: &NoteChange<'_>,
        by: &str,
    ) -> Result<SavedNote> {
        let by = traz_core::redact::strip_controls(by.trim()).into_owned();
        validate_field("author", &by, MAX_FIELD_LEN)?;
        self.change_notes("saving a note", async |tx| {
            let current = match id {
                Some(id) => Some(kept_note(tx, id).await?),
                None => None,
            };
            if let (Some(revision), Some(note)) = (change.revision, &current)
                && note.revision != revision
            {
                return Err(NoteError::Changed {
                    id: note.id,
                    by: note.updated_by.clone(),
                }
                .into());
            }

            let (title, text) = current
                .as_ref()
                .map_or(("", ""), |n| (n.title.as_str(), n.text.as_str()));
            let text = change.text.unwrap_or(text);
            let text = match change.append {
                Some(more) if text.trim().is_empty() => more.to_owned(),
                Some(more) => format!("{}\n{more}", text.trim_end()),
                None => text.to_owned(),
            };
            let new = NoteText::new(change.title.unwrap_or(title), &text)?;

            let now = Utc::now().trunc_subsecs(3);
            let done_at = |before: Option<DateTime<Utc>>| match change.done {
                Some(true) => before.or(Some(now)),
                Some(false) => None,
                None => before,
            };
            let (note, edited) = match current {
                None => {
                    let mut note = Note {
                        id: 0,
                        uuid: uuid::Uuid::new_v4().to_string(),
                        title: new.title().to_owned(),
                        text: new.text().to_owned(),
                        author: by.clone(),
                        updated_by: by.clone(),
                        pinned: change.pinned.unwrap_or(false),
                        revision: 1,
                        created_at: now,
                        updated_at: now,
                        done_at: done_at(None),
                        deleted_at: None,
                    };
                    note.id = insert(tx, &note).await?;
                    (note, true)
                }
                Some(before) => {
                    let mut note = before.clone();
                    note.pinned = change.pinned.unwrap_or(note.pinned);
                    note.done_at = done_at(note.done_at);
                    let edited =
                        (new.title(), new.text()) != (note.title.as_str(), note.text.as_str());
                    if edited {
                        note.title = new.title().to_owned();
                        note.text = new.text().to_owned();
                        note.updated_by = by.clone();
                        note.updated_at = now;
                        note.revision += 1;
                    }
                    if note != before {
                        update(tx, &note).await?;
                    }
                    (note, edited)
                }
            };
            Ok(SavedNote {
                note,
                edited,
                hid_secret: new.hid_secret(),
            })
        })
        .await
    }

    /// Every note, the recently deleted ones included: the open ones first
    /// (pinned, then the latest changed), then the done and the deleted ones,
    /// the latest first.
    pub async fn notes(&self) -> Result<Vec<Note>> {
        let mut rows = self
            .conn
            .query(
                &format!(
                    "SELECT {COLUMNS} FROM notes WHERE deleted_at IS NULL OR deleted_at >= ?1"
                ),
                [oldest_deleted()],
            )
            .await?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next().await? {
            notes.push(row_to_note(&row)?);
        }
        notes.sort_by_key(|n| {
            let (group, at) = match n.state() {
                NoteState::Open if n.pinned => (0, n.updated_at),
                NoteState::Open => (1, n.updated_at),
                NoteState::Done => (2, n.done_at.unwrap_or(n.updated_at)),
                NoteState::Deleted => (3, n.deleted_at.unwrap_or(n.updated_at)),
            };
            (group, Reverse((at, n.id)))
        });
        Ok(notes)
    }

    /// The note with this number, also when it is among the recently deleted.
    pub async fn get_note(&self, id: i64) -> Result<Option<Note>> {
        read_note(&self.conn, id).await
    }

    pub async fn count_notes(&self) -> Result<NoteCounts> {
        let mut rows = self
            .conn
            .query(
                "SELECT COALESCE(SUM(deleted_at IS NULL AND done_at IS NULL), 0),
                        COALESCE(SUM(deleted_at IS NULL AND done_at IS NOT NULL), 0),
                        COALESCE(SUM(deleted_at >= ?1), 0)
                 FROM notes",
                [oldest_deleted()],
            )
            .await?;
        let row = rows.next().await?.context("COUNT returned no row")?;
        let count = |column| anyhow::Ok(row.get::<i64>(column)?.max(0) as u64);
        Ok(NoteCounts {
            open: count(0)?,
            done: count(1)?,
            deleted: count(2)?,
        })
    }

    /// Move a note to the recently deleted ones. Deleting it again changes
    /// nothing.
    pub async fn delete_note(&self, id: i64) -> Result<Note> {
        self.set_deleted(id, true).await
    }

    /// Bring a deleted note back, as it was: open or done, and pinned or not.
    pub async fn restore_note(&self, id: i64) -> Result<Note> {
        self.set_deleted(id, false).await
    }

    async fn set_deleted(&self, id: i64, deleted: bool) -> Result<Note> {
        self.change_notes("deleting or restoring a note", async |tx| {
            let mut note = read_note(tx, id).await?.ok_or(NoteError::NotFound(id))?;
            if deleted != note.deleted_at.is_some() {
                note.deleted_at = deleted.then(|| Utc::now().trunc_subsecs(3));
                update(tx, &note).await?;
            }
            Ok(note)
        })
        .await
    }

    /// Delete a note for good. Returns whether there was one. Backups made
    /// earlier can still hold it.
    pub async fn purge_note(&self, id: i64) -> Result<bool> {
        self.change_notes("deleting a note for good", async |tx| {
            Ok(tx.execute("DELETE FROM notes WHERE id = ?1", [id]).await? > 0)
        })
        .await
    }

    /// Run a change to the notes in one transaction, after removing the notes
    /// that were deleted more than [`NOTE_TRASH_DAYS`] days ago.
    async fn change_notes<T>(
        &self,
        operation: &str,
        change: impl AsyncFnOnce(&Transaction) -> Result<T>,
    ) -> Result<T> {
        let _write_guard = self.write_lock.lock().await;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = async {
            remove_expired(&tx).await?;
            change(&tx).await
        }
        .await;
        finish(tx, result, operation).await
    }
}

/// What [`merge_notes`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MergedNotes {
    /// Notes added, or replaced with a newer version.
    pub restored: u64,
    /// Those that needed a new number, because another note has theirs.
    pub renumbered: u64,
}

/// Bring in the notes of the attached database `source`, for a restore.
///
/// Unlike events, which a restore replaces, notes are merged: nothing else
/// removes them in bulk, so a restore is about the events most of the time and
/// must not take back what somebody wrote since. Notes missing here are added,
/// a note here is replaced only if the one in `source` was changed later, and
/// no note is removed: one that was deleted there stays here.
///
/// `columns` are the (quoted) columns that both `notes` tables have.
pub(crate) async fn merge_notes(
    tx: &Transaction,
    source: &str,
    columns: &[String],
) -> Result<MergedNotes> {
    // A note that is out of reach counts as missing.
    remove_expired(tx).await?;

    let content: Vec<&str> = columns
        .iter()
        .map(String::as_str)
        .filter(|c| !matches!(*c, "\"id\"" | "\"uuid\""))
        .collect();
    let replaced_columns: Vec<String> = content
        .iter()
        .map(|c| match *c {
            // A new one, so that whoever has read the note notices the change.
            "\"revision\"" => format!("{c} = MAX(n.{c}, s.{c}) + 1"),
            "\"deleted_at\"" => format!("{c} = CASE WHEN s.{c} IS NOT NULL THEN n.{c} END"),
            _ => format!("{c} = s.{c}"),
        })
        .collect();
    let replaced = tx
        .execute(
            &format!(
                "UPDATE main.notes AS n SET {}
                 FROM {source}.notes AS s
                 WHERE s.uuid = n.uuid AND s.updated_at > n.updated_at",
                replaced_columns.join(", ")
            ),
            (),
        )
        .await?;

    let content = content.join(", ");

    let missing = format!(
        "FROM {source}.notes AS s
         WHERE s.uuid NOT IN (SELECT uuid FROM main.notes)
           AND (s.deleted_at IS NULL OR s.deleted_at >= ?1)"
    );
    let added = tx
        .execute(
            &format!(
                "INSERT INTO main.notes (id, uuid, {content})
                 SELECT id, uuid, {content} {missing}
                   AND s.id NOT IN (SELECT id FROM main.notes)"
            ),
            [oldest_deleted()],
        )
        .await?;
    let renumbered = tx
        .execute(
            &format!(
                "INSERT INTO main.notes (uuid, {content})
                 SELECT uuid, {content} {missing} ORDER BY s.id"
            ),
            [oldest_deleted()],
        )
        .await?;
    Ok(MergedNotes {
        restored: replaced + added + renumbered,
        renumbered,
    })
}

/// Notes deleted before this time cannot be brought back any more.
fn oldest_deleted() -> String {
    stamp(Utc::now() - Duration::days(NOTE_TRASH_DAYS))
}

/// Remove the notes that cannot be brought back any more.
async fn remove_expired(tx: &Transaction) -> Result<()> {
    tx.execute(
        "DELETE FROM main.notes WHERE deleted_at < ?1",
        [oldest_deleted()],
    )
    .await?;
    Ok(())
}

/// Times are stored in UTC to the millisecond, so they sort as text.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The note `id`, or why it cannot be changed.
async fn kept_note(conn: &libsql::Connection, id: i64) -> Result<Note> {
    let note = read_note(conn, id).await?.ok_or(NoteError::NotFound(id))?;
    if note.deleted_at.is_some() {
        return Err(NoteError::Deleted(id).into());
    }
    Ok(note)
}

async fn read_note(conn: &libsql::Connection, id: i64) -> Result<Option<Note>> {
    let mut rows = conn
        .query(
            &format!(
                "SELECT {COLUMNS} FROM notes
                 WHERE id = ?1 AND (deleted_at IS NULL OR deleted_at >= ?2)"
            ),
            params![id, oldest_deleted()],
        )
        .await?;
    match rows.next().await? {
        Some(row) => Ok(Some(row_to_note(&row)?)),
        None => Ok(None),
    }
}

async fn insert(tx: &Transaction, note: &Note) -> Result<i64> {
    tx.execute(
        "INSERT INTO notes (uuid, title, text, author, updated_by, pinned, revision,
                            created_at, updated_at, done_at, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            note.uuid.as_str(),
            note.title.as_str(),
            note.text.as_str(),
            note.author.as_str(),
            note.updated_by.as_str(),
            note.pinned,
            note.revision,
            stamp(note.created_at),
            stamp(note.updated_at),
            note.done_at.map(stamp),
            note.deleted_at.map(stamp),
        ],
    )
    .await?;
    Ok(tx.last_insert_rowid())
}

async fn update(tx: &Transaction, note: &Note) -> Result<()> {
    tx.execute(
        "UPDATE notes SET title = ?2, text = ?3, updated_by = ?4, pinned = ?5, revision = ?6,
                          updated_at = ?7, done_at = ?8, deleted_at = ?9
         WHERE id = ?1",
        params![
            note.id,
            note.title.as_str(),
            note.text.as_str(),
            note.updated_by.as_str(),
            note.pinned,
            note.revision,
            stamp(note.updated_at),
            note.done_at.map(stamp),
            note.deleted_at.map(stamp),
        ],
    )
    .await?;
    Ok(())
}

fn row_to_note(row: &libsql::Row) -> Result<Note> {
    // A time that cannot be read must not hide the note.
    let time = |text: String| {
        DateTime::parse_from_rfc3339(&text)
            .map(|t| t.with_timezone(&Utc))
            .unwrap_or(DateTime::UNIX_EPOCH)
    };
    let mut note = Note {
        id: row.get(0)?,
        uuid: row.get(1)?,
        title: row.get(2)?,
        text: row.get(3)?,
        author: row.get(4)?,
        updated_by: row.get(5)?,
        pinned: row.get::<i64>(6)? != 0,
        revision: row.get(7)?,
        created_at: time(row.get(8)?),
        updated_at: time(row.get(9)?),
        done_at: row.get::<Option<String>>(10)?.map(time),
        deleted_at: row.get::<Option<String>>(11)?.map(time),
    };
    note.sanitize();
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use traz_core::note::{MAX_NOTE_TEXT, NOTE_PERSON, NoteTextError};
    use traz_core::{Event, EventOwner};

    /// A database in its own folder. The folder comes first so that it is
    /// dropped last: Windows cannot delete an open file.
    struct TestDb {
        db: Db,
        dir: tempfile::TempDir,
    }

    impl std::ops::Deref for TestDb {
        type Target = Db;
        fn deref(&self) -> &Db {
            &self.db
        }
    }

    async fn test_db() -> TestDb {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        db.config.embeddings_enabled = false;
        db.config.backup_keep = traz_core::config::DEFAULT_BACKUP_KEEP;
        TestDb { db, dir }
    }

    async fn write(db: &Db, title: &str, text: &str) -> Note {
        let change = NoteChange {
            title: Some(title),
            text: Some(text),
            ..Default::default()
        };
        db.save_note(None, &change, NOTE_PERSON).await.unwrap().note
    }

    async fn change(db: &Db, id: i64, change: NoteChange<'_>, by: &str) -> Result<SavedNote> {
        db.save_note(Some(id), &change, by).await
    }

    fn done(done: bool) -> NoteChange<'static> {
        NoteChange {
            done: Some(done),
            ..Default::default()
        }
    }

    fn pinned(pinned: bool) -> NoteChange<'static> {
        NoteChange {
            pinned: Some(pinned),
            ..Default::default()
        }
    }

    async fn titles(db: &Db, state: NoteState) -> Vec<String> {
        db.notes()
            .await
            .unwrap()
            .into_iter()
            .filter(|n| n.state() == state)
            .map(|n| n.title)
            .collect()
    }

    fn why(err: anyhow::Error) -> NoteError {
        err.downcast::<NoteError>().unwrap()
    }

    /// Pretend that this column of the note was written `days` ago.
    async fn age(db: &Db, id: i64, column: &str, days: i64) {
        db.conn
            .execute(
                &format!("UPDATE notes SET {column} = ?1 WHERE id = ?2"),
                params![stamp(Utc::now() - Duration::days(days)), id],
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_note_is_stored_and_read_back_whole() {
        let db = test_db().await;
        let note = write(&db, "Smaller traz_show", "- no code\n- größer ✓").await;
        assert_eq!((note.id, note.revision), (1, 1));
        assert_eq!((&*note.author, &*note.updated_by), ("user", "user"));
        assert_eq!(db.get_note(1).await.unwrap(), Some(note.clone()));
        assert_eq!(db.notes().await.unwrap(), [note]);
        assert_eq!(db.get_note(2).await.unwrap(), None);
        // It is no event.
        assert_eq!(db.count_events().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_change_touches_only_what_it_names() {
        let db = test_db().await;
        let first = write(&db, "Idea", "one").await;

        let more = NoteChange {
            append: Some("two"),
            ..Default::default()
        };
        let note = change(&db, 1, more, "claude-code").await.unwrap().note;
        assert_eq!((&*note.title, &*note.text), ("Idea", "one\ntwo"));
        assert_eq!((&*note.author, &*note.updated_by), ("user", "claude-code"));
        assert_eq!(note.revision, 2);
        assert_eq!(note.created_at, first.created_at);

        // Done and pinned are not changes to the text.
        let note = change(&db, 1, done(true), "codex").await.unwrap().note;
        assert_eq!(note.state(), NoteState::Done);
        assert_eq!((note.revision, &*note.updated_by), (2, "claude-code"));
        let note = change(&db, 1, pinned(true), "codex").await.unwrap().note;
        assert!(note.pinned && note.done_at.is_some());
        let again = change(&db, 1, done(true), "codex").await.unwrap().note;
        assert_eq!(again.done_at, note.done_at, "it stays done since then");
        let note = change(&db, 1, done(false), "codex").await.unwrap().note;
        assert_eq!((note.state(), note.pinned), (NoteState::Open, true));

        // The same text again changes nothing.
        let same = NoteChange {
            text: Some("one\ntwo\n"),
            ..Default::default()
        };
        let same = change(&db, 1, same, "codex").await.unwrap();
        assert_eq!((same.note, same.edited), (note, false));
        // Without a title, the text's first line is the title.
        let untitled = NoteChange {
            title: Some(""),
            ..Default::default()
        };
        let saved = change(&db, 1, untitled, "user").await.unwrap();
        let note = saved.note;
        assert_eq!((&*note.title, &*note.text), ("one", "two"));
        assert!(saved.edited);
        assert_eq!(db.get_note(1).await.unwrap(), Some(note));
    }

    #[tokio::test]
    async fn notes_that_cannot_be_stored_change_nothing() {
        let db = test_db().await;
        let empty = db
            .save_note(None, &NoteChange::default(), "user")
            .await
            .unwrap_err();
        assert_eq!(empty.downcast_ref(), Some(&NoteTextError::Empty));

        write(&db, "Idea", &"x".repeat(MAX_NOTE_TEXT)).await;
        let more = NoteChange {
            append: Some("y"),
            ..Default::default()
        };
        let long = change(&db, 1, more, "user").await.unwrap_err();
        assert!(
            matches!(long.downcast_ref(), Some(NoteTextError::TooLong { .. })),
            "{long}"
        );
        let blank_author = db.save_note(Some(1), &pinned(true), " \u{7}").await;
        assert!(blank_author.is_err());
        let note = db.get_note(1).await.unwrap().unwrap();
        assert_eq!((note.revision, note.pinned), (1, false));
        assert_eq!(note.text.len(), MAX_NOTE_TEXT);
    }

    #[tokio::test]
    async fn an_edit_does_not_overwrite_somebody_elses() {
        let db = test_db().await;
        let mine = write(&db, "Idea", "one").await;
        let theirs = NoteChange {
            append: Some("from an agent"),
            ..Default::default()
        };
        change(&db, 1, theirs, "claude-code").await.unwrap();

        let edit = |revision| NoteChange {
            text: Some("one, edited"),
            revision: Some(revision),
            ..Default::default()
        };
        let err = change(&db, 1, edit(mine.revision), "user").await;
        assert_eq!(
            why(err.unwrap_err()),
            NoteError::Changed {
                id: 1,
                by: "claude-code".into()
            }
        );
        let note = db.get_note(1).await.unwrap().unwrap();
        assert_eq!(note.text, "one\nfrom an agent");
        // Ticking the note off is no change to the text, so it does not count.
        change(&db, 1, done(true), "codex").await.unwrap();
        let note = change(&db, 1, edit(note.revision), "user").await.unwrap();
        assert_eq!(note.note.text, "one, edited");
    }

    #[tokio::test]
    async fn open_notes_come_first_and_pinned_ones_lead() {
        let db = test_db().await;
        for (i, title) in ["old", "pinned", "new", "done", "deleted"]
            .iter()
            .enumerate()
        {
            let note = write(&db, title, "").await;
            age(&db, note.id, "updated_at", 10 - i as i64).await;
        }
        change(&db, 2, pinned(true), "user").await.unwrap();
        change(&db, 4, done(true), "user").await.unwrap();
        db.delete_note(5).await.unwrap();

        let all: Vec<String> = db
            .notes()
            .await
            .unwrap()
            .into_iter()
            .map(|n| n.title)
            .collect();
        assert_eq!(all, ["pinned", "new", "old", "done", "deleted"]);
        assert_eq!(
            db.count_notes().await.unwrap(),
            NoteCounts {
                open: 3,
                done: 1,
                deleted: 1
            }
        );
    }

    #[tokio::test]
    async fn a_deleted_note_can_be_brought_back_for_30_days() {
        let db = test_db().await;
        write(&db, "keep", "").await;
        write(&db, "oops", "text").await;
        change(&db, 2, done(true), "user").await.unwrap();

        let gone = db.delete_note(2).await.unwrap();
        assert_eq!(gone.state(), NoteState::Deleted);
        assert_eq!(db.delete_note(2).await.unwrap(), gone, "deleted once");
        let err = change(&db, 2, pinned(true), "user").await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Internal note n2 is deleted; `traz notes restore n2` brings it back"
        );
        let back = db.restore_note(2).await.unwrap();
        assert_eq!((back.state(), &*back.text), (NoteState::Done, "text"));
        assert_eq!(db.restore_note(2).await.unwrap(), back);

        // After 30 days it is out of reach at once, and the next change to any
        // note removes it.
        db.delete_note(2).await.unwrap();
        age(&db, 2, "deleted_at", NOTE_TRASH_DAYS + 1).await;
        assert_eq!(db.get_note(2).await.unwrap(), None);
        assert_eq!(titles(&db, NoteState::Deleted).await, [""; 0]);
        assert_eq!(db.count_notes().await.unwrap().deleted, 0);
        assert_eq!(
            why(db.restore_note(2).await.unwrap_err()),
            NoteError::NotFound(2)
        );
        change(&db, 1, pinned(true), "user").await.unwrap();
        let mut rows = db
            .conn
            .query("SELECT COUNT(*) FROM notes", ())
            .await
            .unwrap();
        let left: i64 = rows.next().await.unwrap().unwrap().get(0).unwrap();
        assert_eq!(left, 1);
    }

    #[tokio::test]
    async fn a_number_is_never_used_again() {
        let db = test_db().await;
        write(&db, "first", "").await;
        assert!(db.purge_note(1).await.unwrap());
        assert!(!db.purge_note(1).await.unwrap());
        assert_eq!(write(&db, "second", "").await.id, 2);
        assert_eq!(
            why(change(&db, 1, done(true), "user").await.unwrap_err()),
            NoteError::NotFound(1)
        );
    }

    #[tokio::test]
    async fn secrets_and_terminal_codes_are_not_stored() {
        let db = test_db().await;
        let key = format!("ghp_{}", "a1B2".repeat(9));
        let secret = NoteChange {
            text: Some(&key),
            title: Some("Key\u{1b}[2J"),
            ..Default::default()
        };
        let saved = db.save_note(None, &secret, "agent\u{7}").await.unwrap();
        assert!(saved.hid_secret);
        assert_eq!(saved.note.author, "agent");
        assert!(
            !db.save_note(Some(1), &done(true), "user")
                .await
                .unwrap()
                .hid_secret
        );
        let mut rows = db
            .conn
            .query("SELECT title, text FROM notes", ())
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "Key[2J");
        assert_eq!(row.get::<String>(1).unwrap(), "[REDACTED]");
        // What another program stored is cleaned when it is read.
        drop(rows);
        db.conn
            .execute("UPDATE notes SET text = ?1", [key.as_str()])
            .await
            .unwrap();
        assert_eq!(db.get_note(1).await.unwrap().unwrap().text, "[REDACTED]");
    }

    async fn add_event(db: &Db, title: &str) -> i64 {
        let event = Event::new("cli".into(), "note".into(), title.into(), None, None, None);
        db.insert_event(&event).await.unwrap()
    }

    /// The reason notes are not events: everything that removes events leaves
    /// them alone, and they do not turn up between the events.
    #[tokio::test]
    async fn nothing_that_shortens_the_timeline_touches_notes() {
        let db = test_db().await;
        let owner = EventOwner::new("cli");
        let first = add_event(&db, "first").await;
        write(&db, "Ranking idea", "search").await;
        db.mark_checkpoint(None, None, &owner).await.unwrap();
        add_event(&db, "later").await;

        db.rollback_to_checkpoint(&owner, None).await.unwrap();
        db.rewind_to(first, crate::RewindScope::AllBranches)
            .await
            .unwrap();
        db.compress_events(0, "all of it").await.unwrap();
        db.delete_event(first).await.unwrap();
        assert_eq!(titles(&db, NoteState::Open).await, ["Ranking idea"]);

        let found = db
            .search_events("ranking", &crate::SearchFilters::default(), 10)
            .await
            .unwrap();
        assert!(found.is_empty(), "{found:?}");
        let context = db
            .get_context_optimized(
                None,
                10,
                traz_core::OutputFormat::Markdown,
                None,
                false,
                None,
            )
            .await
            .unwrap();
        assert!(!context.contains("Ranking idea"), "{context}");
    }

    #[tokio::test]
    async fn a_restore_brings_notes_back_and_never_removes_or_reverts_one() {
        let db = test_db().await;
        add_event(&db, "event").await;
        for title in ["same", "lost", "edited", "binned"] {
            write(&db, title, "old").await;
        }
        let backup = db.backup().await.unwrap();

        // Since the backup: one note lost for good, one edited, one deleted,
        // one new.
        db.purge_note(2).await.unwrap();
        age(&db, 3, "updated_at", 1).await;
        let edit = NoteChange {
            text: Some("new"),
            ..Default::default()
        };
        change(&db, 3, edit, "user").await.unwrap();
        db.delete_note(4).await.unwrap();
        write(&db, "written since", "").await;
        add_event(&db, "event since").await;

        assert_eq!(db.inspect_backup(&backup.path).await.unwrap().notes, 4);
        let outcome = db.restore_backup(&backup.path).await.unwrap();
        assert_eq!(outcome.restored_events, 1);
        assert_eq!((outcome.restored_notes, outcome.renumbered_notes), (1, 0));

        let mut open = titles(&db, NoteState::Open).await;
        open.sort();
        assert_eq!(open, ["edited", "lost", "same", "written since"]);
        assert_eq!(titles(&db, NoteState::Deleted).await, ["binned"]);
        assert_eq!(db.get_note(2).await.unwrap().unwrap().title, "lost");
        assert_eq!(db.get_note(3).await.unwrap().unwrap().text, "new");

        // Doing it again changes nothing.
        let outcome = db.restore_backup(&backup.path).await.unwrap();
        assert_eq!(outcome.restored_notes, 0);
    }

    #[tokio::test]
    async fn a_restore_takes_the_later_version_and_keeps_numbers_apart() {
        let db = test_db().await;
        write(&db, "shared", "newer").await;
        write(&db, "second", "").await;
        let backup = db.backup().await.unwrap();

        // An older copy of the same project, where n2 is another note.
        let other = test_db().await;
        write(&other, "shared", "older").await;
        write(&other, "mine", "").await;
        let uuid = db.get_note(1).await.unwrap().unwrap().uuid;
        other
            .conn
            .execute("UPDATE notes SET uuid = ?1 WHERE id = 1", [uuid])
            .await
            .unwrap();
        age(&other, 1, "updated_at", 5).await;

        let outcome = other.restore_backup(&backup.path).await.unwrap();
        assert_eq!((outcome.restored_notes, outcome.renumbered_notes), (2, 1));
        let read = async |id| other.get_note(id).await.unwrap().unwrap();
        assert_eq!(read(1).await.text, "newer");
        assert_eq!(read(2).await.title, "mine", "it keeps its number");
        assert_eq!(read(3).await.title, "second");
        assert_eq!(write(&other, "next", "").await.id, 4);

        // Both versions had revision 1. Whoever read the replaced one must not
        // write over the new one.
        let blind = NoteChange {
            text: Some("edited"),
            revision: Some(1),
            ..Default::default()
        };
        let err = change(&other, 1, blind, "codex").await.unwrap_err();
        assert!(matches!(why(err), NoteError::Changed { id: 1, .. }));
    }

    /// What was deleted in the restored database, a while ago or just now,
    /// stays here, with the later text.
    #[tokio::test]
    async fn a_restore_does_not_delete_what_was_deleted_elsewhere() {
        let db = test_db().await;
        for title in ["long ago", "just now", "alive"] {
            write(&db, title, "old").await;
        }
        let copy = db.backup().await.unwrap();
        for id in 1..=3 {
            age(&db, id, "updated_at", 60).await;
        }

        let other = test_db().await;
        other.restore_backup(&copy.path).await.unwrap();
        for id in 1..=3 {
            let edit = NoteChange {
                text: Some("later"),
                ..Default::default()
            };
            change(&other, id, edit, "user").await.unwrap();
        }
        other.delete_note(2).await.unwrap();
        other.delete_note(1).await.unwrap();
        age(&other, 1, "deleted_at", NOTE_TRASH_DAYS + 10).await;
        // Deleted here, but written on there.
        db.delete_note(3).await.unwrap();

        let from = other.dir.path().join("traz.db");
        assert_eq!(db.restore_backup(&from).await.unwrap().restored_notes, 3);
        for id in 1..=3 {
            let note = db.get_note(id).await.unwrap().unwrap();
            assert_eq!((note.state(), &*note.text), (NoteState::Open, "later"));
        }
    }

    /// Deleted too long ago to be brought back, a note is as good as gone,
    /// whether or not something has removed it yet.
    #[tokio::test]
    async fn a_restore_brings_back_a_note_deleted_long_ago() {
        let db = test_db().await;
        write(&db, "needed again", "").await;
        let backup = db.backup().await.unwrap();
        db.delete_note(1).await.unwrap();
        age(&db, 1, "deleted_at", NOTE_TRASH_DAYS + 1).await;
        let outcome = db.restore_backup(&backup.path).await.unwrap();
        assert_eq!((outcome.restored_notes, outcome.renumbered_notes), (1, 0));
        assert_eq!(titles(&db, NoteState::Open).await, ["needed again"]);
    }

    /// Notes alone are worth a backup, too: a restore can replace them.
    #[tokio::test]
    async fn notes_without_events_are_backed_up_before_a_restore() {
        let db = test_db().await;
        write(&db, "a", "").await;
        let backup = db.backup().await.unwrap();
        let outcome = db.restore_backup(&backup.path).await.unwrap();
        let safety = outcome.safety_backup.unwrap();
        assert_eq!(db.inspect_backup(&safety.path).await.unwrap().notes, 1);
        // An empty memory has nothing to lose.
        let empty = test_db().await;
        let outcome = empty.restore_backup(&backup.path).await.unwrap();
        assert!(outcome.safety_backup.is_none());
    }

    /// Backups made before notes existed, and databases of v0.1.1.
    #[tokio::test]
    async fn a_database_without_notes_can_be_opened_and_restored() {
        let db = test_db().await;
        add_event(&db, "event").await;
        db.conn.execute("DROP TABLE notes", ()).await.unwrap();
        let backup = db.backup().await.unwrap();

        let reopened = Db::open(&db.dir.path().join("traz.db")).await.unwrap();
        assert_eq!(reopened.count_notes().await.unwrap(), NoteCounts::default());
        write(&reopened, "kept", "").await;
        assert_eq!(db.inspect_backup(&backup.path).await.unwrap().notes, 0);
        let outcome = reopened.restore_backup(&backup.path).await.unwrap();
        assert_eq!(outcome.restored_notes, 0);
        assert_eq!(titles(&reopened, NoteState::Open).await, ["kept"]);
        drop(reopened);
    }

    #[tokio::test]
    async fn another_program_sees_a_new_note() {
        let db = test_db().await;
        let viewer = Db::open(&db.dir.path().join("traz.db")).await.unwrap();
        let before = viewer.data_version().await.unwrap();
        write(&db, "hello", "").await;
        assert_ne!(viewer.data_version().await.unwrap(), before);
        assert_eq!(viewer.count_notes().await.unwrap().open, 1);
        drop(viewer);
    }
}
