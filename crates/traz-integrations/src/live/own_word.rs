//! What a coding agent writes down itself about what it does (see [`OwnWord`]).
//!
//! These are the files of others, and only for themselves. So whatever is not
//! there, or not as expected, is not known, and then the hooks alone count.

use std::fs;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use libsql::{Connection, OpenFlags, params};
use serde_json::Value;
use traz_core::{Doing, LiveAgent, OwnWord};

use super::{line_of, text};
use crate::setup::Tool;

/// What the program of `agent` says about its chat, which was last `written` to
/// then.
pub(super) async fn own_word(agent: &LiveAgent, written: Option<DateTime<Utc>>) -> Option<OwnWord> {
    let chat = Path::new(agent.transcript.as_deref()?);
    match Tool::from_id(&agent.agent)? {
        Tool::ClaudeCode => of_claude(agent, chat),
        Tool::Antigravity => of_antigravity(agent, chat, written).await,
        _ => None,
    }
}

/// Claude Code has a file for each of its programs that run, by their number:
/// `sessions/4711.json`, next to the `projects` with the chats.
fn of_claude(agent: &LiveAgent, chat: &Path) -> Option<OwnWord> {
    let folder = chat.ancestors().nth(3)?.join("sessions");
    let file = folder.join(format!("{}.json", agent.process.as_ref()?.pid));
    let own: Value = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
    if own["sessionId"].as_str() != Some(&agent.session) {
        return None;
    }
    let doing = match text(&own, &["status"])? {
        "busy" => Doing::Works,
        "waiting" => Doing::Waits {
            what: Some(match text(&own, &["waitingFor"])? {
                // The user looks at a menu, whatever the agent does.
                "dialog open" => return None,
                "permission prompt" => "Claude needs your permission".to_owned(),
                "input needed" => "Claude has a question".to_owned(),
                other => line_of(&format!("Claude waits: {other}"))?,
            }),
        },
        "idle" => Doing::Rests {
            in_background: false,
        },
        // Nothing but a command in the background.
        "shell" => Doing::Rests {
            in_background: true,
        },
        _ => return None,
    };
    let since = DateTime::from_timestamp_millis(own["statusUpdatedAt"].as_i64()?)?;
    Some(OwnWord {
        doing,
        since: Some(since),
    })
}

/// How long Antigravity's list is waited for, if it is being written.
const PATIENCE: Duration = Duration::from_millis(200);

/// Antigravity has a list of all chats, in a folder above them.
async fn of_antigravity(
    agent: &LiveAgent,
    chat: &Path,
    written: Option<DateTime<Utc>>,
) -> Option<OwnWord> {
    /// How many folders above the chat it is at most.
    const HIGHEST: usize = 6;
    let folders = chat.ancestors().skip(1).take(HIGHEST);
    let list = folders
        .map(|folder| folder.join("conversation_summaries.db"))
        .find(|file| file.is_file())?;
    let list = open(&list).await?;

    // Its subagents have chats of their own.
    let sql = "SELECT conversation_id = ?1,
                      status IN ('CASCADE_RUN_STATUS_RUNNING', 'CASCADE_RUN_STATUS_BUSY'),
                      not_fully_idle, has_waiting_steps, last_modified_time
               FROM conversation_summaries
               WHERE (conversation_id = ?1 OR parent_conversation_id = ?1)
                 AND status <> '' AND killed = 0";
    let session = params![agent.session.as_str()];
    let mut rows = list.query(sql, session).await.ok()?;
    let (mut own, mut others) = (None, Chat::default());
    while let Some(row) = rows.next().await.ok()? {
        let says = |column| row.get::<i64>(column).map(|says| says != 0).ok();
        let chat = Chat {
            runs: says(1)?,
            is_busy: says(2)?,
            waits: says(3)?,
        };
        if says(0)? {
            own = Some((chat, row.get::<String>(4).ok()?));
        } else {
            others.runs |= chat.runs || chat.is_busy;
            others.waits |= chat.waits;
        }
    }
    let (own, changed_at) = own?;
    if !own.is_busy {
        // A subagent that was killed can stand there as running for ever.
        others = Chat::default();
    }
    let (doing, since) = if own.waits || others.waits {
        (Doing::Waits { what: None }, written)
    } else if own.runs || others.runs {
        (Doing::Works, None)
    } else {
        // The end of the turn is the last change.
        let end = DateTime::parse_from_str(&changed_at, "%Y-%m-%d %H:%M:%S%.f%:z").ok()?;
        let in_background = own.is_busy;
        (Doing::Rests { in_background }, Some(end.to_utc()))
    };
    Some(OwnWord { doing, since })
}

/// Open the database of another program to read it, which leaves no trace.
async fn open(file: &Path) -> Option<Connection> {
    let mut address = file.to_str()?.to_owned();
    if !Path::new(&format!("{address}-wal")).exists() {
        // No program has it open. SQLite would make two files beside it and leave
        // them there, unless it knows that nobody writes to it.
        let path = address.replace('%', "%25").replace('?', "%3f");
        let path = path.replace('#', "%23");
        let root = if cfg!(windows) { "/" } else { "" };
        address = format!("file://{root}{path}?immutable=1");
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
    let database = libsql::Builder::new_local(address).flags(flags).build();
    let connection = database.await.ok()?.connect().ok()?;
    connection.busy_timeout(PATIENCE).ok()?;
    Some(connection)
}

/// What Antigravity's list says about a chat.
#[derive(Default)]
struct Chat {
    /// Whether it is in the middle of a turn.
    runs: bool,
    /// Whether it does anything, if only in the background.
    is_busy: bool,
    /// Whether it needs the user.
    waits: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use traz_core::{LiveNews, LiveProcess, LiveReport};

    fn agent(name: &str, chat: &Path) -> LiveAgent {
        LiveAgent::new(&LiveReport {
            process: Some(LiveProcess {
                pid: 4711,
                started: "1".into(),
            }),
            transcript: Some(chat.display().to_string()),
            ..LiveReport::new(name, "s1", LiveNews::Opened)
        })
    }

    fn noon() -> DateTime<Utc> {
        "2026-12-24T12:00:00Z".parse().unwrap()
    }

    #[tokio::test]
    async fn claude_code_has_a_file_for_each_program() {
        let home = tempfile::tempdir().unwrap();
        let chat = home.path().join("projects").join("-work").join("s1.jsonl");
        let folder = home.path().join("sessions");
        fs::create_dir_all(&folder).unwrap();
        let claude = agent("claude", &chat);
        assert_eq!(own_word(&claude, None).await, None, "there is none");

        let waits = |what: &str| {
            let what = Some(what.to_owned());
            Some(Doing::Waits { what })
        };
        let rests = |in_background| Some(Doing::Rests { in_background });
        for (more, doing) in [
            (json!({ "status": "busy" }), Some(Doing::Works)),
            (json!({ "status": "idle" }), rests(false)),
            (json!({ "status": "shell" }), rests(true)),
            (
                json!({ "status": "waiting", "waitingFor": "permission prompt" }),
                waits("Claude needs your permission"),
            ),
            (
                json!({ "status": "waiting", "waitingFor": "input needed" }),
                waits("Claude has a question"),
            ),
            (
                json!({ "status": "waiting", "waitingFor": "a sign\nfrom above" }),
                waits("Claude waits: a sign"),
            ),
            (
                json!({ "status": "waiting", "waitingFor": "dialog open" }),
                None,
            ),
            (json!({ "status": "waiting" }), None),
            (json!({ "status": "dreams" }), None),
            (json!({}), None),
            (json!({ "status": "busy", "sessionId": "s2" }), None),
            (json!({ "status": "busy", "statusUpdatedAt": "now" }), None),
        ] {
            // As Claude Code 2.1.358 writes it.
            let mut own = json!({
                "pid": 4711,
                "sessionId": "s1",
                "cwd": "/work",
                "kind": "interactive",
                "entrypoint": "cli",
                "statusUpdatedAt": noon().timestamp_millis(),
            });
            for (name, value) in more.as_object().unwrap() {
                own[name] = value.clone();
            }
            fs::write(folder.join("4711.json"), own.to_string()).unwrap();
            let since = Some(noon());
            let word = doing.map(|doing| OwnWord { doing, since });
            assert_eq!(own_word(&claude, None).await, word, "{more}");
        }
        // It is just being written.
        fs::write(folder.join("4711.json"), r#"{"pid":4711,"ses"#).unwrap();
        assert_eq!(own_word(&claude, None).await, None);
    }

    const RUNS: &str = "CASCADE_RUN_STATUS_RUNNING";
    const IDLE: &str = "CASCADE_RUN_STATUS_IDLE";

    /// A chat in Antigravity's list: its id and that of its main chat, the status,
    /// and whether it is busy, waits, and was killed.
    type Row = (&'static str, &'static str, &'static str, i64, i64, i64);

    /// A list like that of Antigravity CLI 1.6.4 in this folder, which is open.
    async fn list(folder: &Path, chats: &[Row]) -> Connection {
        let file = folder.join("conversation_summaries.db");
        let list = libsql::Builder::new_local(file).build().await.unwrap();
        let list = list.connect().unwrap();
        list.execute_batch(
            "PRAGMA journal_mode = WAL;
             DROP TABLE IF EXISTS conversation_summaries;
             CREATE TABLE conversation_summaries (
                conversation_id text, last_modified_time datetime NOT NULL,
                status text NOT NULL DEFAULT '',
                parent_conversation_id text NOT NULL DEFAULT '',
                not_fully_idle numeric NOT NULL DEFAULT false,
                killed numeric NOT NULL DEFAULT false,
                has_waiting_steps NUMERIC NOT NULL DEFAULT 0,
                PRIMARY KEY (conversation_id));",
        )
        .await
        .unwrap();
        for (id, main, status, is_busy, waits, killed) in chats {
            list.execute(
                "INSERT INTO conversation_summaries
                 VALUES (?1, '2026-12-24 13:00:00.5+01:00', ?3, ?2, ?4, ?6, ?5)",
                params![*id, *main, *status, *is_busy, *waits, *killed],
            )
            .await
            .unwrap();
        }
        list
    }

    #[tokio::test]
    async fn antigravity_has_a_list_of_all_chats() {
        // Such a name must not be taken for an address with a question.
        let home = tempfile::Builder::new().prefix("50%20 #1 ").tempdir();
        let home = home.unwrap();
        let chat = home.path().join("brain/s1/.system_generated/logs/t.jsonl");
        let agy = agent("agy", &chat);
        let written = Some(noon() - chrono::TimeDelta::minutes(1));
        assert_eq!(own_word(&agy, written).await, None, "there is none");
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);

        let works = || Some((Doing::Works, None));
        let waits = || Some((Doing::Waits { what: None }, written));
        let end = Some(noon() + chrono::TimeDelta::milliseconds(500));
        let rests = |in_background| Some((Doing::Rests { in_background }, end));
        let busy = ("s1", "", IDLE, 1, 0, 0);
        for (chats, word) in [
            (vec![("s1", "", RUNS, 1, 0, 0)], works()),
            (
                vec![("s1", "", "CASCADE_RUN_STATUS_BUSY", 1, 0, 0)],
                works(),
            ),
            (vec![("s1", "", RUNS, 1, 1, 0)], waits()),
            (vec![("s1", "", IDLE, 0, 0, 0)], rests(false)),
            (vec![busy], rests(true)),
            (vec![("s1", "", "", 0, 0, 0)], None),
            (vec![("s1", "", RUNS, 1, 0, 1)], None),
            (vec![("s2", "", RUNS, 1, 1, 0)], None),
            (vec![], None),
            // What its subagents do is part of it.
            (vec![busy, ("s2", "s1", RUNS, 1, 0, 0)], works()),
            (vec![busy, ("s2", "s1", IDLE, 1, 0, 0)], works()),
            (vec![("s2", "s1", RUNS, 1, 1, 0), busy], waits()),
            (vec![busy, ("s2", "s1", IDLE, 0, 0, 0)], rests(true)),
            (vec![busy, ("s2", "s1", RUNS, 1, 1, 1)], rests(true)),
            (vec![busy, ("s2", "s3", RUNS, 1, 1, 0)], rests(true)),
            // This one was at work when its program was killed.
            (
                vec![("s1", "", IDLE, 0, 0, 0), ("s2", "s1", RUNS, 1, 1, 0)],
                rests(false),
            ),
        ] {
            let word = word.map(|(doing, since)| OwnWord { doing, since });
            let open = list(home.path(), &chats).await;
            assert_eq!(own_word(&agy, written).await, word, "{chats:?}");
            drop(open);
            let count = || fs::read_dir(home.path()).unwrap().count();
            assert_eq!(count(), 1);
            assert_eq!(own_word(&agy, written).await, word, "{chats:?}");
            assert_eq!(count(), 1, "nothing is left in its folder");
        }
        // Another version can have another list.
        fs::write(home.path().join("conversation_summaries.db"), "no list").unwrap();
        assert_eq!(own_word(&agy, written).await, None);
    }

    #[tokio::test]
    async fn the_others_say_nothing_themselves() {
        let codex = agent("codex", Path::new("/home/me/.codex/sessions/rollout.jsonl"));
        assert_eq!(own_word(&codex, None).await, None);
        let mut claude = agent("claude", Path::new("chat.jsonl"));
        assert_eq!(own_word(&claude, None).await, None);
        claude.transcript = None;
        assert_eq!(own_word(&claude, None).await, None);
    }
}
