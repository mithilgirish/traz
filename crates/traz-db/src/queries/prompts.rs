//! Saved prompts (see [`traz_core::prompt`]). They have their own table, so
//! nothing that shortens, rewinds or rolls back the timeline touches them, and
//! none of them turns up in a search or in the context of an agent.
//!
//! Deleting one removes it at once. It can still be in an earlier backup.

use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use libsql::{Transaction, TransactionBehavior, params};
use traz_core::prompt::{Prompt, short_reply, with_reply};
use traz_core::redact::sanitize_text;

use crate::database::Db;
use crate::queries::dag::{finish, text};
use crate::queries::helpers::{
    MAX_FIELD_LEN, MAX_FILES_COUNT, MAX_SUMMARY_LEN, Merged, add_missing_rows, validate_field,
};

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
CREATE INDEX IF NOT EXISTS idx_prompts_asked_at ON prompts(asked_at);
CREATE INDEX IF NOT EXISTS idx_prompts_chat ON prompts(session_id, asked_at);";

/// A prompt that was just given.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewPrompt<'a> {
    pub tool: &'a str,
    pub session_id: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub commit: Option<&'a str>,
    pub text: &'a str,
}

/// What came of a prompt until the agent stopped.
#[derive(Debug, Clone, Copy, Default)]
pub struct PromptAnswer<'a> {
    /// The agent's last message. Its start is kept.
    pub reply: Option<&'a str>,
    pub files: &'a [String],
    /// The UUID of the event that holds the changes.
    pub event: Option<&'a str>,
}

impl Db {
    /// Save a prompt and return it, now with its number.
    pub async fn save_prompt(&self, new: &NewPrompt<'_>) -> Result<Prompt> {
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
            let saved = read_prompt(tx, "id", tx.last_insert_rowid()).await?;
            saved.context("the saved prompt is not there")
        })
        .await
    }

    /// Add what came of the prompt `uuid`. Called again, files and events add up,
    /// and so do the replies, up to a point (see [`with_reply`]). Nothing happens
    /// if there is nothing to add, or if the prompt was deleted.
    pub async fn answer_prompt(&self, uuid: &str, answer: &PromptAnswer<'_>) -> Result<()> {
        let reply = answer.reply.map(str::trim).filter(|r| !r.is_empty());
        if reply.is_none() && answer.files.is_empty() && answer.event.is_none() {
            return Ok(());
        }
        // Hide secrets before cutting: half of one would not be recognised.
        let reply = reply.map(|reply| short_reply(&sanitize_text(reply)));
        self.change_prompts("answering a prompt", async |tx| {
            let Some(mut prompt) = read_prompt(tx, "uuid", uuid).await? else {
                return Ok(());
            };
            for file in answer.files {
                if !prompt.files.contains(file) && prompt.files.len() < MAX_FILES_COUNT {
                    prompt.files.push(file.clone());
                }
            }
            if let Some(reply) = &reply {
                prompt.reply = Some(with_reply(prompt.reply.as_deref(), reply));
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
            Ok(())
        })
        .await
    }

    /// The latest `limit` prompts that match `query` (see [`Prompt::matches`]),
    /// the newest first. That goes by the time and not by the number: a restore
    /// can give an old prompt a new number.
    pub async fn prompts(&self, query: &str, limit: usize) -> Result<Vec<Prompt>> {
        let sql = format!("SELECT {COLUMNS} FROM prompts ORDER BY asked_at DESC, id DESC");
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
        read_prompt(&self.conn, "id", id).await
    }

    /// The prompts just before and just after `prompt` in the same chat.
    pub async fn prompts_around(&self, prompt: &Prompt) -> Result<[Option<Prompt>; 2]> {
        let mut around = [None, None];
        let Some(session) = &prompt.session_id else {
            return Ok(around);
        };
        for (place, (side, order)) in around.iter_mut().zip([("<", "DESC"), (">", "ASC")]) {
            let sql = format!(
                "SELECT {COLUMNS} FROM prompts
                 WHERE session_id = ?1
                   AND (asked_at, id) {side} (SELECT asked_at, id FROM prompts WHERE id = ?2)
                 ORDER BY asked_at {order}, id {order} LIMIT 1"
            );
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

    /// The events that can hold the text of the prompts `ids`, or of any prompt,
    /// or a reply to them: the ones that came of them, and those of the turns in
    /// which they were given. A turn is one event, even if the user stopped it and
    /// then only asked something.
    pub async fn events_with_prompts(&self, ids: Option<&[i64]>) -> Result<Vec<i64>> {
        let ids = ids.map(serde_json::to_string).transpose()?;
        let chosen = "(?1 IS NULL OR p.id IN (SELECT value FROM json_each(?1)))";
        let sql = format!(
            "SELECT id FROM events
             WHERE uuid IN (
                 SELECT event.value FROM prompts AS p, json_each(
                     CASE WHEN json_valid(p.events) THEN p.events ELSE '[]' END) AS event
                 WHERE {chosen})
             OR EXISTS (
                 SELECT 1 FROM json_each(
                     CASE WHEN json_valid(metadata) THEN metadata ELSE '[]' END, '$.prompts') AS given
                 JOIN prompts AS p ON p.session_id = events.session_id AND p.text = given.value
                 WHERE {chosen})
             ORDER BY id"
        );
        let mut rows = self.conn.query(&sql, params![text(ids.as_deref())]).await?;
        let mut events = Vec::new();
        while let Some(row) = rows.next().await? {
            events.push(row.get(0)?);
        }
        Ok(events)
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

/// Bring in the prompts of the attached database `source`, for a restore. The
/// ones that are missing here are added. One that is here is replaced if more
/// came of it there: a copy can be from the middle of a turn.
///
/// `columns` are the (quoted) columns that both `prompts` tables have.
pub(crate) async fn merge_prompts(
    tx: &Transaction,
    source: &str,
    columns: &[String],
) -> Result<Merged> {
    let replaced: Vec<String> = columns
        .iter()
        .filter(|c| !matches!(c.as_str(), "\"id\"" | "\"uuid\""))
        .map(|c| format!("{c} = s.{c}"))
        .collect();
    let replaced = format!(
        "UPDATE main.prompts AS p SET {} FROM {source}.prompts AS s
         WHERE s.uuid = p.uuid AND s.answered_at > COALESCE(p.answered_at, '')",
        replaced.join(", ")
    );
    let replaced = tx.execute(&replaced, ()).await?;
    let (added, renumbered) = add_missing_rows(tx, source, "prompts", columns, "TRUE").await?;
    Ok(Merged {
        restored: replaced + added + renumbered,
        renumbered,
    })
}

/// Times are stored in UTC to the millisecond, so they sort as text.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The prompt whose `key`, a column that is unique, is `value`.
async fn read_prompt(
    conn: &libsql::Connection,
    key: &str,
    value: impl Into<libsql::Value>,
) -> Result<Option<Prompt>> {
    let sql = format!("SELECT {COLUMNS} FROM prompts WHERE {key} = ?1");
    let mut rows = conn.query(&sql, [value.into()]).await?;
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

    async fn ask(db: &Db, session: &str, text: &str) -> Prompt {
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
        let prompt = db
            .save_prompt(&NewPrompt {
                tool: "claude-code",
                session_id: Some("chat"),
                branch: Some("main"),
                commit: Some("3f9a2c1"),
                text: "  why is it slow?\n",
            })
            .await
            .unwrap();
        assert_eq!(db.get_prompt(1).await.unwrap().as_ref(), Some(&prompt));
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
    async fn what_comes_of_a_prompt_adds_up() {
        let (db, _dir) = test_db().await;
        let Prompt { id, uuid, .. } = ask(&db, "chat", "fix it").await;
        let files = ["a.rs".to_owned(), "b.rs".to_owned()];
        let (fix, fix_uuid) = record(&db, "the fix").await;
        let (more, more_uuid) = record(&db, "more").await;
        let get = async || db.get_prompt(id).await.unwrap().unwrap();
        for nothing in [None, Some(" \n")] {
            let answer = PromptAnswer {
                reply: nothing,
                ..Default::default()
            };
            db.answer_prompt(&uuid, &answer).await.unwrap();
            assert_eq!(get().await.answered_at, None);
        }

        let answer = PromptAnswer {
            reply: Some(" Fixed. The tests run in the background. "),
            files: &files[..1],
            event: Some(&fix_uuid),
        };
        db.answer_prompt(&uuid, &answer).await.unwrap();
        let prompt = get().await;
        let first = "Fixed. The tests run in the background.";
        assert_eq!(prompt.reply.as_deref(), Some(first));
        assert_eq!(
            (prompt.files, prompt.events),
            (vec!["a.rs".into()], [fix].into())
        );
        assert!(prompt.answered_at.is_some());

        // The agent goes on by itself. Hearing it twice changes nothing.
        let answer = PromptAnswer {
            reply: Some("They pass."),
            files: &files,
            event: Some(&more_uuid),
        };
        for _ in 0..2 {
            db.answer_prompt(&uuid, &answer).await.unwrap();
        }
        let prompt = get().await;
        let both = format!("{first}\n\n[later]\nThey pass.");
        assert_eq!(prompt.reply, Some(both));
        assert_eq!(prompt.files, files);
        assert_eq!(prompt.events, [fix, more], "each once");
        // It may be deleted by now.
        db.answer_prompt("gone", &answer).await.unwrap();
        assert_eq!(db.count_prompts().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn secrets_are_hidden_before_the_reply_is_cut() {
        let (db, _dir) = test_db().await;
        let key = format!("ghp_{}", "a1B2".repeat(9));
        let prompt = ask(&db, "chat", &format!("use {key} please")).await;
        // The cut goes right through the key.
        let reply = format!("{} {key}", "x".repeat(MAX_REPLY - 10));
        let answer = PromptAnswer {
            reply: Some(&reply),
            ..Default::default()
        };
        db.answer_prompt(&prompt.uuid, &answer).await.unwrap();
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
        assert_eq!(ask(&db, "a", "new").await.id, 5);
    }

    #[tokio::test]
    async fn the_events_that_hold_a_prompt_are_found() {
        let (db, _dir) = test_db().await;
        let task = format!("use ghp_{} here", "a1B2".repeat(9));
        let task = task.as_str();
        let question = "what does the lexer return?";
        let work = ask(&db, "chat", task).await;
        let asked = ask(&db, "chat", question).await;
        let elsewhere = ask(&db, "another chat", question).await;
        let (_, broken) = record(&db, "not from a prompt").await;
        // Both were given before Claude stopped. Only the first led to a change.
        let [tool, kind, title] = ["claude-code", "task", task].map(String::from);
        let event = Event::new(tool, kind, title, None, None, None)
            .with_session("chat".into())
            .with_metadata(serde_json::json!({ "prompts": [task, question] }));
        let turn = db.insert_event(&event).await.unwrap();
        let (fix, fix_uuid) = record(&db, "the fix").await;
        for (prompt, event) in [(&work, &event.uuid), (&elsewhere, &fix_uuid)] {
            let answer = PromptAnswer {
                event: Some(event),
                ..Default::default()
            };
            db.answer_prompt(&prompt.uuid, &answer).await.unwrap();
        }
        // What cannot be read is no reason to refuse to delete a prompt.
        let sql = "UPDATE events SET metadata = '{', session_id = 'chat' WHERE uuid = ?1";
        db.conn.execute(sql, [broken]).await.unwrap();
        for (ids, events) in [
            (Some(vec![work.id]), vec![turn]),
            (Some(vec![asked.id]), vec![turn]),
            (Some(vec![elsewhere.id]), vec![fix]),
            (Some(vec![asked.id, elsewhere.id]), vec![turn, fix]),
            (Some(vec![]), vec![]),
            (None, vec![turn, fix]),
        ] {
            let found = db.events_with_prompts(ids.as_deref()).await.unwrap();
            assert_eq!(found, events, "{ids:?}");
        }
    }

    #[tokio::test]
    async fn a_prompt_never_points_to_another_event() {
        let (db, _dir) = test_db().await;
        let prompt = ask(&db, "chat", "fix it").await;
        let backup = db.backup().await.unwrap();
        let (event, uuid) = record(&db, "the fix").await;
        let answer = PromptAnswer {
            event: Some(&uuid),
            ..Default::default()
        };
        db.answer_prompt(&prompt.uuid, &answer).await.unwrap();
        let events = async || db.get_prompt(prompt.id).await.unwrap().unwrap().events;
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
        let id = ask(&db, "chat", "find the flamingo").await.id;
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
        let brought_in = (restored.restored_prompts, restored.renumbered_prompts);
        assert_eq!(brought_in, (1, 0));
        let texts: Vec<_> = db.prompts("", 10).await.unwrap();
        let texts: Vec<_> = texts.iter().map(|p| (p.id, p.text.as_str())).collect();
        assert_eq!(texts, [(id + 1, "later"), (id, "find the flamingo")]);
        // Doing it again adds nothing.
        let restored = db.restore_backup(&backup.path).await.unwrap();
        assert_eq!(restored.restored_prompts, 0);
    }

    #[tokio::test]
    async fn an_old_prompt_with_a_new_number_stays_in_its_place() {
        let (old, _old_dir) = test_db().await;
        let first = ask(&old, "chat", "first").await.id;
        // Nobody asks two things in the same millisecond.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        ask(&old, "chat", "second").await;
        let copy = old.backup().await.unwrap();
        // The memory was lost, and the chat went on in a new one.
        let (db, _dir) = test_db().await;
        assert_eq!(ask(&db, "chat", "third").await.id, first);

        let restored = db.restore_backup(&copy.path).await.unwrap();
        let brought_in = (restored.restored_prompts, restored.renumbered_prompts);
        assert_eq!(brought_in, (2, 1));
        assert!(
            restored.safety_backup.is_some(),
            "a prompt is worth a backup"
        );
        let prompts = db.prompts("", 10).await.unwrap();
        let ids: Vec<_> = prompts.iter().map(|p| (p.id, p.text.as_str())).collect();
        assert_eq!(ids, [(1, "third"), (2, "second"), (3, "first")]);
        let latest = db.prompts("", 1).await.unwrap();
        assert_eq!(latest[0].text, "third");
        for (prompt, expected) in prompts.iter().zip([
            [Some("second"), None],
            [Some("first"), Some("third")],
            [None, Some("second")],
        ]) {
            let around = db.prompts_around(prompt).await.unwrap();
            let around = around.map(|p| p.map(|p| p.text));
            assert_eq!(around, expected.map(|text| text.map(str::to_owned)));
        }
    }

    #[tokio::test]
    async fn a_restore_completes_a_prompt_but_takes_nothing_from_it() {
        let (db, _dir) = test_db().await;
        let Prompt { id, uuid, .. } = ask(&db, "chat", "fix it").await;
        let without = db.backup().await.unwrap();
        let (fix, fix_uuid) = record(&db, "the fix").await;
        let answer = PromptAnswer {
            reply: Some("Fixed."),
            files: &["a.rs".to_owned()],
            event: Some(&fix_uuid),
        };
        db.answer_prompt(&uuid, &answer).await.unwrap();
        let answered = db.get_prompt(id).await.unwrap().unwrap();
        let with = db.backup().await.unwrap();

        let restored = db.restore_backup(&without.path).await.unwrap();
        assert_eq!(restored.restored_prompts, 0);
        let prompt = db.get_prompt(id).await.unwrap().unwrap();
        assert_eq!(prompt.reply.as_deref(), Some("Fixed."));

        // The memory was lost, and first the older copy comes back.
        let (db, _dir) = test_db().await;
        for (copy, reply) in [(&without, None), (&with, Some("Fixed."))] {
            let restored = db.restore_backup(&copy.path).await.unwrap();
            let brought_in = (restored.restored_prompts, restored.renumbered_prompts);
            assert_eq!(brought_in, (1, 0));
            let prompt = db.get_prompt(id).await.unwrap().unwrap();
            assert_eq!(prompt.reply.as_deref(), reply);
        }
        let prompt = db.get_prompt(id).await.unwrap().unwrap();
        assert_eq!(prompt.events, [fix]);
        assert_eq!(prompt, answered);
    }
}
