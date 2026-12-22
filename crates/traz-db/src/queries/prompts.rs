//! Saved prompts (see [`traz_core::prompt`]). They have their own table, so
//! nothing that shortens, rewinds or rolls back the timeline touches them, and
//! none of them turns up in a search or in the context of an agent.
//!
//! Deleting one removes it at once. It can still be in an earlier backup.

use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use libsql::{Transaction, TransactionBehavior, params};
use traz_core::prompt::{Prompt, says_more, short_reply};
use traz_core::redact::sanitize_text;

use crate::database::Db;
use crate::queries::dag::{finish, text};
use crate::queries::helpers::{MAX_FIELD_LEN, MAX_FILES_COUNT, MAX_SUMMARY_LEN, validate_field};

/// The column `events` holds the UUIDs of events. They become IDs here, without
/// the events that are not there any more: a restore could give an ID on its own
/// to another event.
const COLUMNS: &str = "id, uuid, tool, session_id, branch_name, commit_hash, text, reply, files,
    (SELECT json_group_array(id) FROM (
        SELECT id FROM events WHERE uuid IN (
            SELECT value FROM json_each(
                CASE WHEN json_valid(prompts.events) THEN prompts.events ELSE '[]' END))
        ORDER BY id)),
    asked_at, answered_at";

pub(crate) const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS prompts (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    uuid        TEXT    NOT NULL UNIQUE,
    tool        TEXT    NOT NULL,
    session_id  TEXT,
    branch_name TEXT,
    commit_hash TEXT,
    text        TEXT    NOT NULL,
    reply       TEXT,
    files       TEXT    NOT NULL DEFAULT '[]',
    events      TEXT    NOT NULL DEFAULT '[]',
    asked_at    TEXT    NOT NULL,
    answered_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_prompts_session ON prompts(session_id);";

/// A prompt that was just given.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewPrompt<'a> {
    pub tool: &'a str,
    pub session_id: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub commit: Option<&'a str>,
    pub text: &'a str,
}

/// What came of a turn, which can be one prompt or several.
#[derive(Debug, Clone, Copy, Default)]
pub struct PromptAnswer<'a> {
    /// The agent's last message. Its start is kept.
    pub reply: Option<&'a str>,
    pub files: &'a [String],
    /// The UUID of the event that holds the changes.
    pub event: Option<&'a str>,
}

impl Db {
    /// Save a prompt and return its number.
    pub async fn save_prompt(&self, new: &NewPrompt<'_>) -> Result<i64> {
        let prompt = sanitize_text(new.text.trim());
        validate_field("tool", new.tool, MAX_FIELD_LEN)?;
        validate_field("prompt", &prompt, MAX_SUMMARY_LEN)?;
        self.change_prompts("saving a prompt", async |tx| {
            tx.execute(
                "INSERT INTO prompts (uuid, tool, session_id, branch_name, commit_hash, text,
                                      asked_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    uuid::Uuid::new_v4().to_string(),
                    new.tool,
                    text(new.session_id),
                    text(new.branch),
                    text(new.commit),
                    prompt.as_ref(),
                    stamp(Utc::now()),
                ],
            )
            .await?;
            Ok(tx.last_insert_rowid())
        })
        .await
    }

    /// Add what came of a turn to its prompts `ids`, the oldest first. The reply
    /// goes to the last one: it answers that, whatever came before. Called again,
    /// files and events add up, and the reply that says more stays (see
    /// [`says_more`]).
    pub async fn answer_prompts(&self, ids: &[i64], answer: &PromptAnswer<'_>) -> Result<()> {
        let reply = answer.reply.map(str::trim).filter(|r| !r.is_empty());
        // Hide secrets before cutting: half of one would not be recognised.
        let reply = reply.map(|reply| short_reply(&sanitize_text(reply)));
        self.change_prompts("answering a prompt", async |tx| {
            for id in ids {
                let Some(mut prompt) = read_prompt(tx, *id).await? else {
                    continue;
                };
                for file in answer.files {
                    if !prompt.files.contains(file) && prompt.files.len() < MAX_FILES_COUNT {
                        prompt.files.push(file.clone());
                    }
                }
                if Some(id) == ids.last()
                    && let Some(reply) = &reply
                    && prompt
                        .reply
                        .as_ref()
                        .is_none_or(|old| says_more(reply, old))
                {
                    prompt.reply = Some(reply.clone());
                }
                tx.execute(
                    "UPDATE prompts SET reply = ?2, files = ?3, answered_at = ?4,
                         events = CASE
                             WHEN ?5 IS NULL OR instr(events, ?5) THEN events
                             ELSE json_insert(events, '$[#]', ?5)
                         END
                     WHERE id = ?1",
                    params![
                        prompt.id,
                        text(prompt.reply.as_deref()),
                        serde_json::to_string(&prompt.files)?,
                        stamp(Utc::now()),
                        text(answer.event),
                    ],
                )
                .await?;
            }
            Ok(())
        })
        .await
    }

    /// The latest prompt of the chat `session_id`.
    pub async fn last_prompt_of(&self, session_id: &str) -> Result<Option<i64>> {
        let sql = "SELECT MAX(id) FROM prompts WHERE session_id = ?1";
        let mut rows = self.conn.query(sql, [session_id]).await?;
        let row = rows.next().await?.context("MAX returned no row")?;
        Ok(row.get(0)?)
    }

    /// The latest `limit` prompts that match `query` (see [`Prompt::matches`]),
    /// the newest first.
    pub async fn prompts(&self, query: &str, limit: usize) -> Result<Vec<Prompt>> {
        let sql = format!("SELECT {COLUMNS} FROM prompts ORDER BY id DESC");
        let mut rows = self.conn.query(&sql, ()).await?;
        let mut found = Vec::new();
        // One row at a time, so a long history is not read as a whole.
        while found.len() < limit
            && let Some(row) = rows.next().await?
        {
            let prompt = row_to_prompt(&row)?;
            if prompt.matches(query) {
                found.push(prompt);
            }
        }
        Ok(found)
    }

    pub async fn get_prompt(&self, id: i64) -> Result<Option<Prompt>> {
        read_prompt(&self.conn, id).await
    }

    /// The prompts just before and just after `prompt` in the same chat.
    pub async fn prompts_around(&self, prompt: &Prompt) -> Result<[Option<Prompt>; 2]> {
        let mut around = [None, None];
        let Some(session) = &prompt.session_id else {
            return Ok(around);
        };
        for (place, which) in around
            .iter_mut()
            .zip(["id < ?2 ORDER BY id DESC", "id > ?2 ORDER BY id ASC"])
        {
            let sql =
                format!("SELECT {COLUMNS} FROM prompts WHERE session_id = ?1 AND {which} LIMIT 1");
            let mut rows = self
                .conn
                .query(&sql, params![session.as_str(), prompt.id])
                .await?;
            if let Some(row) = rows.next().await? {
                *place = Some(row_to_prompt(&row)?);
            }
        }
        Ok(around)
    }

    pub async fn count_prompts(&self) -> Result<u64> {
        let mut rows = self.conn.query("SELECT COUNT(*) FROM prompts", ()).await?;
        let row = rows.next().await?.context("COUNT returned no row")?;
        Ok(row.get::<i64>(0)?.max(0) as u64)
    }

    /// Delete the prompts `ids`, or all of them. Returns how many there were.
    pub async fn delete_prompts(&self, ids: Option<&[i64]>) -> Result<u64> {
        self.change_prompts("deleting prompts", async |tx| {
            let Some(ids) = ids else {
                return Ok(tx.execute("DELETE FROM prompts", ()).await?);
            };
            let mut deleted = 0;
            for id in ids {
                let sql = "DELETE FROM prompts WHERE id = ?1";
                deleted += tx.execute(sql, [*id]).await?;
            }
            Ok(deleted)
        })
        .await
    }

    async fn change_prompts<T>(
        &self,
        operation: &str,
        change: impl AsyncFnOnce(&Transaction) -> Result<T>,
    ) -> Result<T> {
        let _write_guard = self.write_lock.lock().await;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = change(&tx).await;
        finish(tx, result, operation).await
    }
}

/// Times are stored in UTC to the millisecond.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

async fn read_prompt(conn: &libsql::Connection, id: i64) -> Result<Option<Prompt>> {
    let sql = format!("SELECT {COLUMNS} FROM prompts WHERE id = ?1");
    let mut rows = conn.query(&sql, [id]).await?;
    match rows.next().await? {
        Some(row) => Ok(Some(row_to_prompt(&row)?)),
        None => Ok(None),
    }
}

fn row_to_prompt(row: &libsql::Row) -> Result<Prompt> {
    // What cannot be read must not hide the prompt.
    let time = |text: String| {
        DateTime::parse_from_rfc3339(&text)
            .map(|t| t.with_timezone(&Utc))
            .unwrap_or(DateTime::UNIX_EPOCH)
    };
    let mut prompt = Prompt {
        id: row.get(0)?,
        uuid: row.get(1)?,
        tool: row.get(2)?,
        session_id: row.get(3)?,
        branch: row.get(4)?,
        commit: row.get(5)?,
        text: row.get(6)?,
        reply: row.get(7)?,
        files: serde_json::from_str(&row.get::<String>(8)?).unwrap_or_default(),
        events: serde_json::from_str(&row.get::<String>(9)?).unwrap_or_default(),
        asked_at: time(row.get(10)?),
        answered_at: row.get::<Option<String>>(11)?.map(time),
    };
    prompt.sanitize();
    Ok(prompt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use traz_core::prompt::MAX_REPLY;
    use traz_core::{Event, EventOwner};

    /// A database in its own folder. The folder comes last so that it is
    /// dropped last: Windows cannot delete an open file.
    async fn test_db() -> (Db, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        db.config.embeddings_enabled = false;
        (db, dir)
    }

    async fn ask(db: &Db, session: &str, text: &str) -> i64 {
        let prompt = NewPrompt {
            tool: "claude-code",
            session_id: Some(session),
            text,
            ..Default::default()
        };
        db.save_prompt(&prompt).await.unwrap()
    }

    /// Record an event. Returns its ID and UUID.
    async fn record(db: &Db, title: &str) -> (i64, String) {
        let [tool, kind, title] = ["cli", "note", title].map(String::from);
        let event = Event::new(tool, kind, title, None, None, None);
        (db.insert_event(&event).await.unwrap(), event.uuid)
    }

    #[tokio::test]
    async fn a_prompt_is_saved_with_where_it_was_given() {
        let (db, _dir) = test_db().await;
        let id = db
            .save_prompt(&NewPrompt {
                tool: "claude-code",
                session_id: Some("chat"),
                branch: Some("main"),
                commit: Some("3f9a2c1"),
                text: "  why is it slow?\n",
            })
            .await
            .unwrap();
        let prompt = db.get_prompt(id).await.unwrap().unwrap();
        assert_eq!((prompt.id, prompt.label().as_str()), (1, "p1"));
        assert_eq!(prompt.text, "why is it slow?");
        assert_eq!(prompt.branch.as_deref(), Some("main"));
        assert_eq!(prompt.commit.as_deref(), Some("3f9a2c1"));
        assert_eq!((prompt.reply, prompt.answered_at), (None, None));
        assert!((Utc::now() - prompt.asked_at).num_seconds() < 5);
        assert_eq!(db.count_prompts().await.unwrap(), 1);
        assert_eq!(db.get_prompt(9).await.unwrap(), None);

        for text in ["", " \n"] {
            let empty = NewPrompt {
                tool: "claude-code",
                text,
                ..Default::default()
            };
            assert!(db.save_prompt(&empty).await.is_err());
        }
    }

    #[tokio::test]
    async fn the_last_prompt_of_a_turn_gets_the_reply() {
        let (db, _dir) = test_db().await;
        let first = ask(&db, "chat", "fix it").await;
        let second = ask(&db, "chat", "and add a test").await;
        let files = ["a.rs".to_owned(), "b.rs".to_owned()];
        let (fix, fix_uuid) = record(&db, "the fix").await;
        let (more, more_uuid) = record(&db, "more").await;
        let answer = PromptAnswer {
            reply: Some(" Fixed. Tests run. "),
            files: &files[..1],
            event: Some(&fix_uuid),
        };
        db.answer_prompts(&[first, second], &answer).await.unwrap();
        let get = async |id| db.get_prompt(id).await.unwrap().unwrap();
        let prompt = get(first).await;
        assert_eq!((prompt.reply, prompt.events), (None, vec![fix]));
        assert_eq!(prompt.files, ["a.rs"]);
        let reply = get(second).await.reply;
        assert_eq!(reply.as_deref(), Some("Fixed. Tests run."));

        // The agent went on by itself, and says more.
        assert_eq!(db.last_prompt_of("chat").await.unwrap(), Some(second));
        let answer = PromptAnswer {
            reply: Some("Fixed, and all tests pass."),
            files: &files,
            event: Some(&more_uuid),
        };
        for _ in 0..2 {
            db.answer_prompts(&[second], &answer).await.unwrap();
        }
        let prompt = get(second).await;
        let reply = prompt.reply.as_deref();
        assert_eq!(reply, Some("Fixed, and all tests pass."));
        assert_eq!(prompt.files, files);
        assert_eq!(prompt.events, [fix, more], "each once");
        // Less does not take it away, and an unknown number is no problem.
        for reply in [None, Some(" "), Some("Nothing new.")] {
            let answer = PromptAnswer {
                reply,
                ..Default::default()
            };
            db.answer_prompts(&[99, second], &answer).await.unwrap();
            assert_eq!(get(second).await.reply, prompt.reply);
        }
        assert_eq!(db.last_prompt_of("other").await.unwrap(), None);
    }

    #[tokio::test]
    async fn secrets_are_hidden_before_the_reply_is_cut() {
        let (db, _dir) = test_db().await;
        let key = format!("ghp_{}", "a1B2".repeat(9));
        let id = ask(&db, "chat", &format!("use {key} please")).await;
        // The cut goes right through the key.
        let reply = format!("{} {key}", "x".repeat(MAX_REPLY - 10));
        let answer = PromptAnswer {
            reply: Some(&reply),
            ..Default::default()
        };
        db.answer_prompts(&[id], &answer).await.unwrap();
        let sql = "SELECT text || reply FROM prompts";
        let mut rows = db.conn.query(sql, ()).await.unwrap();
        let stored: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
        assert!(stored.starts_with("use [REDACTED] please"), "{stored}");
        assert!(!stored.contains("ghp_"), "{stored}");
    }

    #[tokio::test]
    async fn prompts_are_found_listed_and_deleted() {
        let (db, _dir) = test_db().await;
        for (chat, text) in [
            ("a", "Redis cache"),
            ("b", "something else"),
            ("a", "is REDIS up?"),
            ("a", "thanks"),
        ] {
            ask(&db, chat, text).await;
        }
        let ids = async |query: &str, limit| {
            let prompts = db.prompts(query, limit).await.unwrap();
            prompts.iter().map(|p| p.id).collect::<Vec<_>>()
        };
        assert_eq!(ids("", 3).await, [4, 3, 2]);
        assert_eq!(ids("redis", 10).await, [3, 1]);
        assert_eq!(ids("redis", 1).await, [3]);
        assert!(ids("mongo", 10).await.is_empty());

        let around = async |id| {
            let prompt = db.get_prompt(id).await.unwrap().unwrap();
            let around = db.prompts_around(&prompt).await.unwrap();
            around.map(|p| p.map(|p| p.id))
        };
        assert_eq!(around(3).await, [Some(1), Some(4)]);
        assert_eq!(around(2).await, [None, None]);

        assert_eq!(db.delete_prompts(Some(&[4, 2, 9])).await.unwrap(), 2);
        assert_eq!(ids("", 10).await, [3, 1]);
        assert_eq!(db.delete_prompts(None).await.unwrap(), 2);
        assert_eq!(db.count_prompts().await.unwrap(), 0);
        // A number is never used again, so an old "p4" cannot mean a new prompt.
        assert_eq!(ask(&db, "a", "new").await, 5);
    }

    #[tokio::test]
    async fn a_prompt_never_points_to_another_event() {
        let (db, _dir) = test_db().await;
        let id = ask(&db, "chat", "fix it").await;
        let backup = db.backup().await.unwrap();
        let (event, uuid) = record(&db, "the fix").await;
        let answer = PromptAnswer {
            event: Some(&uuid),
            ..Default::default()
        };
        db.answer_prompts(&[id], &answer).await.unwrap();
        let events = async || db.get_prompt(id).await.unwrap().unwrap().events;
        assert_eq!(events().await, [event]);
        let with_fix = db.backup().await.unwrap();

        // Back to before the fix, and another event gets the same ID.
        db.restore_backup(&backup.path).await.unwrap();
        assert!(events().await.is_empty());
        let sql = "UPDATE events SET id = ?1 WHERE id = ?2";
        let (other, _) = record(&db, "something else").await;
        db.conn.execute(sql, [event, other]).await.unwrap();
        assert!(events().await.is_empty());

        db.restore_backup(&with_fix.path).await.unwrap();
        assert_eq!(events().await, [event]);
    }

    #[tokio::test]
    async fn prompts_stay_out_of_the_timeline_and_come_back_with_a_restore() {
        let (db, _dir) = test_db().await;
        let id = ask(&db, "chat", "find the flamingo").await;
        record(&db, "an event").await;
        let filters = crate::SearchFilters::default();
        let found = db.hybrid_search("flamingo", &filters, 10).await.unwrap();
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(db.count_events().await.unwrap(), 1);

        let backup = db.backup().await.unwrap();
        let owner = EventOwner::new("cli");
        db.mark_checkpoint(None, None, &owner).await.unwrap();
        db.rollback_to_checkpoint(&owner, None).await.unwrap();
        assert_eq!(db.count_prompts().await.unwrap(), 1);

        // One was deleted, and its number went to nobody. Another was added.
        db.delete_prompts(None).await.unwrap();
        ask(&db, "chat", "later").await;
        let summary = db.inspect_backup(&backup.path).await.unwrap();
        assert_eq!(summary.prompts, 1);
        let restored = db.restore_backup(&backup.path).await.unwrap();
        assert_eq!(restored.restored_prompts, 1);
        let texts: Vec<_> = db.prompts("", 10).await.unwrap();
        let texts: Vec<_> = texts.iter().map(|p| (p.id, p.text.as_str())).collect();
        assert_eq!(texts, [(id + 1, "later"), (id, "find the flamingo")]);
        // Doing it again adds nothing.
        let restored = db.restore_backup(&backup.path).await.unwrap();
        assert_eq!(restored.restored_prompts, 0);
    }
}
