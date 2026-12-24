//! Where the coding agents of this computer are kept while they work (see
//! [`traz_core::live`]): a small database of its own in the user's data folder.
//!
//! Nothing in it is worth a backup. If it is damaged, it is made anew.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, TimeDelta, Utc};
use libsql::{Connection, Row, TransactionBehavior, Value, params, params_from_iter};
use traz_core::live::is_suspended;
use traz_core::redact::{Cleaner, ExactTexts};
use traz_core::{LiveAgent, LiveNews, LiveProcess, LiveReport, LiveStatus};

use crate::scrub::{empty_wal, set_pragma};

/// The version of the tables. When it is raised, those of the older one can go:
/// nothing in them is worth to be moved.
const VERSION: i64 = 1;

/// How long a hook waits for another one that is writing. The agent waits as well.
const PATIENCE: Duration = Duration::from_millis(1_500);

/// How long a closed chat is kept, and how many of them.
const KEPT: TimeDelta = TimeDelta::days(7);
const MOST: i64 = 200;

/// A program that the shell saw for less than this was no work: it showed its
/// version, or did not start.
const BRIEF: TimeDelta = TimeDelta::seconds(10);

/// How long it is known that a command of a shell has ended.
const REMEMBERED: TimeDelta = TimeDelta::days(1);

const TABLES: &str = "
CREATE TABLE agents (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    agent           TEXT    NOT NULL,
    session         TEXT    NOT NULL,
    status          TEXT    NOT NULL,
    task            TEXT,
    detail          TEXT,
    workspace       TEXT    NOT NULL,
    project         TEXT,
    branch          TEXT,
    pid             INTEGER,
    process_started TEXT,
    files           TEXT    NOT NULL,
    transcript      TEXT,
    turn            TEXT,
    last_turn       TEXT,
    run             TEXT,
    started_at      INTEGER NOT NULL,
    task_started_at INTEGER,
    task_ended_at   INTEGER,
    updated_at      INTEGER NOT NULL,
    ended_at        INTEGER,
    exit_code       INTEGER,
    UNIQUE (agent, session)
);
CREATE TABLE ended_runs (
    run TEXT PRIMARY KEY,
    at  INTEGER NOT NULL
);";

/// The columns after `id`, in the order of [`values`]. Times are milliseconds.
const COLUMNS: &str = "agent, session, status, task, detail, workspace, project, branch, pid, \
     process_started, files, transcript, turn, last_turn, run, started_at, task_started_at, \
     task_ended_at, updated_at, ended_at, exit_code";

/// The coding agents of this computer.
pub struct LiveStore {
    conn: Connection,
    path: PathBuf,
}

impl LiveStore {
    /// Open the store at `path`, or make it.
    pub async fn open(path: &Path) -> Result<Self> {
        match Self::try_open(path).await {
            // `$TRAZ_LIVE_DB` can name any file.
            Err(e) if is_damaged(&e) && !was_a_database(path) => {
                Err(e.context(format!("{} is not from traz", path.display())))
            }
            Err(e) if is_damaged(&e) => {
                for end in ["", "-wal", "-shm"] {
                    let mut file = path.as_os_str().to_owned();
                    file.push(end);
                    let _ = std::fs::remove_file(file);
                }
                Self::try_open(path).await
            }
            opened => opened,
        }
    }

    async fn try_open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent().filter(|dir| !dir.exists()) {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("Could not make {}", dir.display()))?;
        }
        let is_new = !path.exists();
        let name = path.to_str().context("Its path is not valid UTF-8")?;
        let database = libsql::Builder::new_local(name).build().await?;
        let conn = database.connect()?;
        if is_new {
            only_for_the_user(path);
        }
        conn.busy_timeout(PATIENCE)?;
        use_wal(&conn).await?;
        for pragma in [
            "synchronous = NORMAL",
            // A task that is forgotten is not to be found in the file any more.
            "secure_delete = ON",
        ] {
            set_pragma(&conn, pragma).await?;
        }

        let store = Self {
            conn,
            path: path.to_owned(),
        };
        store.prepare().await?;
        Ok(store)
    }

    /// Make the tables if they are not there.
    async fn prepare(&self) -> Result<()> {
        let version = self.version().await?;
        if version == VERSION {
            return Ok(());
        }
        if version > VERSION {
            bail!(
                "{} was made by a newer traz. Update this one, or remove the file.",
                self.path.display()
            );
        }
        let tx = self.writing().await?;
        // Another hook can have made it meanwhile.
        if self.version().await? < VERSION {
            let tables = format!("{TABLES} PRAGMA user_version = {VERSION};");
            tx.execute_batch(&tables).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn version(&self) -> Result<i64> {
        let mut rows = self.conn.query("PRAGMA user_version", ()).await?;
        let row = rows.next().await?.context("PRAGMA user_version is empty")?;
        Ok(row.get(0)?)
    }

    async fn writing(&self) -> Result<libsql::Transaction> {
        let immediate = TransactionBehavior::Immediate;
        Ok(self.conn.transaction_with_behavior(immediate).await?)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Take in what a hook reported. Returns the chat as it is now, or `None` if
    /// there is nothing to say about it.
    pub async fn report(&self, report: &LiveReport) -> Result<Option<LiveAgent>> {
        let tx = self.writing().await?;
        let known = self.find(&report.agent, &report.session).await?;
        let is_new = known.is_none();
        // How something ended that nobody saw begin is no news.
        let begins = !matches!(
            report.news,
            LiveNews::Closed { .. } | LiveNews::Stopped | LiveNews::GoesOn
        );
        if is_new && !begins {
            tx.rollback().await?;
            return Ok(None);
        }
        // What the shell saw of the same program.
        let mut shell = None;
        if let Some(run) = &report.run {
            if !report.is_from_shell() {
                shell = self.shell_row(run).await?;
            } else if is_new && (self.has_run(run).await? || self.has_ended(run).await?) {
                // The agent was faster, and knows more, or it did not even start.
                tx.rollback().await?;
                return Ok(None);
            }
        }

        let mut agent = known.unwrap_or_else(|| LiveAgent::new(report));
        let is_kept = agent.hear(report);
        if let Some(shell) = shell {
            self.delete(shell.id).await?;
            agent.started_at = shell.started_at;
        }
        if is_kept {
            agent.id = self.put(&agent).await?;
        } else if !is_new {
            self.delete(agent.id).await?;
        }
        self.forget_old_ones(report.at).await?;
        tx.commit().await?;
        Ok(is_kept.then_some(agent))
    }

    /// The command `run` of a shell has ended: so did the agents it started.
    pub async fn run_ended(
        &self,
        run: &str,
        exit_code: Option<i32>,
        at: DateTime<Utc>,
    ) -> Result<()> {
        let tx = self.writing().await?;
        let agents = self
            .select("WHERE run = ?", vec![run.to_owned().into()])
            .await?;
        for mut agent in agents {
            if exit_code.is_some_and(is_suspended) && !agent.is_from_shell() {
                // It goes on later, and then it says so itself.
                continue;
            }
            let is_brief = agent.is_from_shell() && at - agent.started_at < BRIEF;
            let report = LiveReport {
                at,
                ..LiveReport::new(&agent.agent, &agent.session, LiveNews::Closed { exit_code })
            };
            if is_brief || !agent.hear(&report) {
                self.delete(agent.id).await?;
            } else {
                self.put(&agent).await?;
            }
        }
        // The shell does not wait for traz, so the report on the start of a
        // command that ended at once can come after this one.
        let now = at.timestamp_millis();
        let sql = "INSERT OR REPLACE INTO ended_runs (run, at) VALUES (?, ?)";
        self.conn.execute(sql, params![run, now]).await?;
        let old = now - REMEMBERED.num_milliseconds();
        let sql = "DELETE FROM ended_runs WHERE at < ?";
        self.conn.execute(sql, params![old]).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Every chat, the one that something was heard of last first.
    pub async fn agents(&self) -> Result<Vec<LiveAgent>> {
        let mut agents = self.select("", Vec::new()).await?;
        agents.sort_by_key(|agent| std::cmp::Reverse((agent.last_change(), agent.id)));
        Ok(agents)
    }

    /// Keep `agent` as somebody found it to be now, or remove it, unless a hook
    /// reported something since it was read. Returns whether that was so.
    pub async fn settle(
        &self,
        agent: &LiveAgent,
        kept: bool,
        read_at: DateTime<Utc>,
    ) -> Result<bool> {
        let tx = self.writing().await?;
        let id = agent.id.into();
        let now = self.select("WHERE id = ?", vec![id]).await?;
        let is_current = now.first().is_some_and(|now| now.updated_at == read_at);
        if is_current && kept {
            self.put(agent).await?;
        } else if is_current {
            self.delete(agent.id).await?;
        }
        tx.commit().await?;
        Ok(is_current)
    }

    /// Remove a chat from the list. It comes back with the next thing that its
    /// agent does.
    pub async fn remove(&self, id: i64) -> Result<bool> {
        Ok(self.delete(id).await? > 0)
    }

    /// Remove every chat whose task is over: completed, failed, stopped or stale.
    /// With a `project`, only those in it.
    pub async fn clear(&self, project: Option<&str>) -> Result<usize> {
        let mut over: Vec<_> = LiveStatus::ALL
            .into_iter()
            .filter(|status| status.is_over())
            .map(|status| Value::from(status.as_str()))
            .collect();
        let marks = vec!["?"; over.len()].join(", ");
        let mut sql = format!("DELETE FROM agents WHERE status IN ({marks})");
        if let Some(project) = project {
            sql.push_str(" AND project = ?");
            over.push(project.into());
        }
        let removed = self.conn.execute(&sql, params_from_iter(over)).await?;
        Ok(removed as usize)
    }

    /// Forget everything, as if no agent had ever worked here.
    pub async fn forget_all(&self) -> Result<()> {
        let tx = self.writing().await?;
        tx.execute_batch("DELETE FROM agents; DELETE FROM ended_runs;")
            .await?;
        tx.commit().await?;
        // Else, the last program that closes the file does it.
        let _ = empty_wal(&self.conn).await;
        Ok(())
    }

    /// Take the secrets out of what is kept of the agents: those that traz
    /// recognises, and the texts in `exact`. Without `write`, they are only looked
    /// for. Returns how many agents have some.
    pub async fn scrub(&self, exact: &ExactTexts, write: bool) -> Result<usize> {
        let tx = match write {
            true => Some(self.writing().await?),
            false => None,
        };
        let mut found = 0;
        for mut agent in self.agents().await? {
            let mut words = Cleaner::with(exact);
            for text in agent.task.iter_mut().chain(&mut agent.detail) {
                *text = words.clean(text).into_owned();
            }
            for name in agent.files.iter_mut().chain(&mut agent.branch) {
                *name = words.clean_name(name).into_owned();
            }
            // An agent is found by its folder, so that cannot have another name.
            let mut folder = Cleaner::with(exact);
            let paths = [&agent.project, &agent.transcript].into_iter().flatten();
            for path in paths.chain([&agent.workspace]) {
                folder.clean_name(path);
            }
            let is_kept = folder.kinds.is_empty();
            if is_kept && words.kinds.is_empty() {
                continue;
            }
            found += 1;
            if write && is_kept {
                // Who has read it before does not write the old text back.
                agent.updated_at += TimeDelta::milliseconds(1);
                self.put(&agent).await?;
            } else if write {
                self.delete(agent.id).await?;
            }
        }
        if let Some(tx) = tx {
            tx.commit().await?;
            empty_wal(&self.conn).await?;
        }
        Ok(found)
    }

    async fn select(&self, condition: &str, values: Vec<Value>) -> Result<Vec<LiveAgent>> {
        let sql = format!("SELECT id, {COLUMNS} FROM agents {condition}");
        let mut rows = self.conn.query(&sql, params_from_iter(values)).await?;
        let mut agents = Vec::new();
        while let Some(row) = rows.next().await? {
            agents.push(read(&row)?);
        }
        Ok(agents)
    }

    /// The chat `session` of an agent.
    pub async fn find(&self, agent: &str, session: &str) -> Result<Option<LiveAgent>> {
        let values = vec![agent.to_owned().into(), session.to_owned().into()];
        let found = self
            .select("WHERE agent = ? AND session = ?", values)
            .await?;
        Ok(found.into_iter().next())
    }

    async fn has_run(&self, run: &str) -> Result<bool> {
        let found = self.select("WHERE run = ?", vec![run.to_owned().into()]);
        Ok(!found.await?.is_empty())
    }

    async fn has_ended(&self, run: &str) -> Result<bool> {
        let sql = "SELECT 1 FROM ended_runs WHERE run = ?";
        let mut rows = self.conn.query(sql, params![run]).await?;
        Ok(rows.next().await?.is_some())
    }

    /// What the shell knows about its command `run`.
    async fn shell_row(&self, run: &str) -> Result<Option<LiveAgent>> {
        let found = self
            .select("WHERE run = ?", vec![run.to_owned().into()])
            .await?;
        Ok(found.into_iter().find(LiveAgent::is_from_shell))
    }

    /// Write `agent`, and return its number.
    async fn put(&self, agent: &LiveAgent) -> Result<i64> {
        let mut values = values(agent)?;
        let marks = vec!["?"; values.len()].join(", ");
        if agent.id == 0 {
            let sql = format!("INSERT INTO agents ({COLUMNS}) VALUES ({marks})");
            self.conn.execute(&sql, params_from_iter(values)).await?;
            return Ok(self.conn.last_insert_rowid());
        }
        values.push(agent.id.into());
        let sql = format!("UPDATE agents SET ({COLUMNS}) = ({marks}) WHERE id = ?");
        self.conn.execute(&sql, params_from_iter(values)).await?;
        Ok(agent.id)
    }

    async fn delete(&self, id: i64) -> Result<u64> {
        let sql = "DELETE FROM agents WHERE id = ?";
        Ok(self.conn.execute(sql, params![id]).await?)
    }

    async fn forget_old_ones(&self, now: DateTime<Utc>) -> Result<()> {
        let old = (now - KEPT).timestamp_millis();
        self.conn
            .execute(
                "DELETE FROM agents WHERE ended_at < ?1 OR id IN (
                    SELECT id FROM agents WHERE ended_at IS NOT NULL
                    ORDER BY ended_at DESC, id DESC LIMIT -1 OFFSET ?2)",
                params![old, MOST],
            )
            .await?;
        Ok(())
    }
}

/// Let others read while one is writing. SQLite does not wait for its turn in this,
/// and several hooks can make the file at the same time.
async fn use_wal(conn: &Connection) -> Result<()> {
    let start = Instant::now();
    loop {
        let done = set_pragma(conn, "journal_mode = WAL").await;
        let is_locked = matches!(&done, Err(e) if format!("{e:#}").contains("locked"));
        if !is_locked || start.elapsed() > PATIENCE {
            return done;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Whether the file is no database that can be read.
fn is_damaged(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("file is not a database") || text.contains("malformed")
}

/// Whether there is anything of a database left in the file. After a power failure,
/// it can start with zeros.
fn was_a_database(path: &Path) -> bool {
    let mut start = [0; 16];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut start));
    read.is_ok() && (start == *b"SQLite format 3\0" || start == [0; 16])
}

/// Let nobody else on the computer read the file: tasks are in it.
fn only_for_the_user(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// The values of [`COLUMNS`].
fn values(agent: &LiveAgent) -> Result<Vec<Value>> {
    let text = |text: &Option<String>| text.clone().map_or(Value::Null, Value::Text);
    let time = |at: Option<DateTime<Utc>>| {
        at.map_or(Value::Null, |at| Value::Integer(at.timestamp_millis()))
    };
    let process = agent.process.as_ref();
    Ok(vec![
        agent.agent.clone().into(),
        agent.session.clone().into(),
        agent.status.as_str().into(),
        text(&agent.task),
        text(&agent.detail),
        agent.workspace.clone().into(),
        text(&agent.project),
        text(&agent.branch),
        process.map_or(Value::Null, |process| i64::from(process.pid).into()),
        text(&process.map(|process| process.started.clone())),
        serde_json::to_string(&agent.files)?.into(),
        text(&agent.transcript),
        text(&agent.turn),
        text(&agent.last_turn),
        text(&agent.run),
        time(Some(agent.started_at)),
        time(agent.task_started_at),
        time(agent.task_ended_at),
        time(Some(agent.updated_at)),
        time(agent.ended_at),
        agent
            .exit_code
            .map_or(Value::Null, |code| i64::from(code).into()),
    ])
}

/// The chat in a row of `id` and [`COLUMNS`].
fn read(row: &Row) -> Result<LiveAgent> {
    let time = |column: i32| -> Result<Option<DateTime<Utc>>> {
        let at: Option<i64> = row.get(column)?;
        Ok(at.and_then(DateTime::from_timestamp_millis))
    };
    let status: String = row.get(3)?;
    let pid: Option<i64> = row.get(9)?;
    let started: Option<String> = row.get(10)?;
    let files: String = row.get(11)?;
    let exit_code: Option<i64> = row.get(21)?;
    Ok(LiveAgent {
        id: row.get(0)?,
        agent: row.get(1)?,
        session: row.get(2)?,
        status: LiveStatus::parse(&status)
            .with_context(|| format!("\"{status}\" is no status of an agent"))?,
        task: row.get(4)?,
        detail: row.get(5)?,
        workspace: row.get(6)?,
        project: row.get(7)?,
        branch: row.get(8)?,
        process: pid.zip(started).and_then(|(pid, started)| {
            let pid = u32::try_from(pid).ok()?;
            Some(LiveProcess { pid, started })
        }),
        files: serde_json::from_str(&files).unwrap_or_default(),
        transcript: row.get(12)?,
        turn: row.get(13)?,
        last_turn: row.get(14)?,
        run: row.get(15)?,
        started_at: time(16)?.context("A chat without a start")?,
        task_started_at: time(17)?,
        task_ended_at: time(18)?,
        updated_at: time(19)?.context("A chat without a time")?,
        ended_at: time(20)?,
        exit_code: exit_code.and_then(|code| i32::try_from(code).ok()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn file(&self) -> PathBuf {
            self.0.path().join("sub").join("live.db")
        }

        async fn open(&self) -> LiveStore {
            LiveStore::open(&self.file()).await.unwrap()
        }
    }

    fn noon() -> DateTime<Utc> {
        "2026-12-24T12:00:00.123Z".parse().unwrap()
    }

    fn asked(task: &str) -> LiveNews {
        LiveNews::Asked {
            task: Some(task.to_owned()),
        }
    }

    fn done() -> LiveNews {
        LiveNews::Finished { note: None }
    }

    /// A report of the chat `session` with Codex, `seconds` after noon.
    fn news(session: &str, seconds: i64, news: LiveNews) -> LiveReport {
        LiveReport {
            at: noon() + TimeDelta::seconds(seconds),
            ..LiveReport::new("codex", session, news)
        }
    }

    #[tokio::test]
    async fn a_chat_is_kept_as_it_was_reported() {
        let folder = Folder::new();
        let store = folder.open().await;
        let report = LiveReport {
            workspace: Some("/work/shop".into()),
            project: Some("/work/shop".into()),
            branch: Some("feat/cart".into()),
            process: Some(LiveProcess {
                pid: 4_000_000_000,
                started: "77:12".into(),
            }),
            transcript: Some("/chats/s1.jsonl".into()),
            turn: Some("t1".into()),
            run: Some("9-1".into()),
            ..news("s1", 0, asked("Fix the \"cart\" 🛒"))
        };
        let mut second = news("s1", 1, asked("Fix the prices"));
        second.turn = Some("t2".into());
        let edits = ["src/cart.rs", "src/lib.rs"].map(|file| LiveNews::Edited {
            file: file.to_owned(),
        });
        let ends = [
            LiveNews::Failed {
                why: Some("rate limit".into()),
            },
            LiveNews::Closed {
                exit_code: Some(-1),
            },
        ];
        let later = (2..).zip(edits.into_iter().chain(ends));
        let later = later.map(|(seconds, what)| news("s1", seconds, what));

        // As if it had never been written.
        let mut expected = LiveAgent::new(&report);
        expected.id = 1;
        for report in [report, second].into_iter().chain(later) {
            expected.hear(&report);
            let now = store.report(&report).await.unwrap();
            assert_eq!(now.as_ref(), Some(&expected));
        }
        assert_eq!(expected.status, LiveStatus::Failed);
        assert_eq!(expected.files.len(), 2);
        assert_eq!(expected.last_turn.as_deref(), Some("t1"));
        assert_eq!(expected.exit_code, Some(-1));
        // Another program reads the same.
        drop(store);
        assert_eq!(folder.open().await.agents().await.unwrap(), [expected]);
    }

    #[tokio::test]
    async fn the_latest_chat_is_first() {
        let folder = Folder::new();
        let store = folder.open().await;
        for (second, session) in ["a", "b", "c", "a"].into_iter().enumerate() {
            let report = news(session, second as i64, asked(session));
            store.report(&report).await.unwrap();
        }
        // The same session of another agent is another chat.
        let other = LiveReport {
            agent: "cursor".into(),
            ..news("a", 9, asked("x"))
        };
        store.report(&other).await.unwrap();
        let agents = store.agents().await.unwrap();
        let order: Vec<_> = agents
            .iter()
            .map(|a| (a.agent.as_str(), a.session.as_str()))
            .collect();
        assert_eq!(
            order,
            [
                ("cursor", "a"),
                ("codex", "a"),
                ("codex", "c"),
                ("codex", "b")
            ]
        );
    }

    #[tokio::test]
    async fn an_end_without_a_beginning_is_no_news() {
        let folder = Folder::new();
        let store = folder.open().await;
        for (second, news_) in [
            LiveNews::Closed { exit_code: None },
            LiveNews::Stopped,
            LiveNews::GoesOn,
        ]
        .into_iter()
        .enumerate()
        {
            let kept = store.report(&news("s1", second as i64, news_)).await;
            assert_eq!(kept.unwrap(), None);
        }
        // Nor is a chat that was closed without a word.
        store
            .report(&news("s1", 5, LiveNews::Opened))
            .await
            .unwrap();
        assert_eq!(store.agents().await.unwrap().len(), 1);
        let end = LiveNews::Closed { exit_code: Some(0) };
        assert_eq!(store.report(&news("s1", 6, end)).await.unwrap(), None);
        assert!(store.agents().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn what_the_agent_says_itself_replaces_what_the_shell_saw() {
        let folder = Folder::new();
        let store = folder.open().await;
        let shell = |run: &str, second: i64, news: LiveNews| LiveReport {
            at: noon() + TimeDelta::seconds(second),
            ..LiveReport::from_shell("codex", run, news)
        };
        let own = |session: &str, run: &str, second: i64, what: LiveNews| LiveReport {
            run: Some(run.to_owned()),
            ..news(session, second, what)
        };
        // The shell is first, and then the agent.
        let started = shell("1", 0, asked("codex --yolo"));
        let seen = store.report(&started).await.unwrap().unwrap();
        assert!(seen.is_from_shell());
        let opened = own("s1", "1", 2, LiveNews::Opened);
        let agent = store.report(&opened).await.unwrap().unwrap();
        assert_eq!(agent.started_at, noon());
        assert_eq!((agent.task, agent.status), (None, LiveStatus::Idle));
        // The agent is first.
        store
            .report(&own("s2", "2", 3, asked("fix it")))
            .await
            .unwrap();
        assert_eq!(
            store.report(&shell("2", 4, asked("codex"))).await.unwrap(),
            None
        );
        let sessions: Vec<_> = store.agents().await.unwrap();
        let sessions: Vec<_> = sessions.iter().map(|a| a.session.as_str()).collect();
        assert_eq!(sessions, ["s2", "s1"]);

        // The end of the command is the end of every chat in it.
        store
            .report(&own("s3", "2", 5, asked("next")))
            .await
            .unwrap();
        let at = noon() + TimeDelta::seconds(60);
        store.run_ended("2", Some(1), at).await.unwrap();
        store.run_ended("1", Some(0), at).await.unwrap();
        let agents = store.agents().await.unwrap();
        let ends: Vec<_> = agents
            .iter()
            .map(|a| (a.session.as_str(), a.status, a.is_open()))
            .collect();
        assert_eq!(
            ends,
            [
                ("s3", LiveStatus::Failed, false),
                ("s2", LiveStatus::Failed, false),
            ],
            "nothing was asked in s1"
        );
    }

    #[tokio::test]
    async fn a_program_that_ran_only_for_a_moment_is_not_kept() {
        let folder = Folder::new();
        let store = folder.open().await;
        for (run, seconds, kept) in [("1", 9, 0), ("2", 10, 1)] {
            let start = LiveReport {
                at: noon(),
                ..LiveReport::from_shell("aider", run, asked("aider"))
            };
            store.report(&start).await.unwrap();
            let end = noon() + TimeDelta::seconds(seconds);
            store.run_ended(run, Some(2), end).await.unwrap();
            assert_eq!(store.agents().await.unwrap().len(), kept, "{seconds} s");
        }
        // One that says itself what it does was asked something.
        let own = LiveReport {
            run: Some("3".into()),
            ..news("s1", 0, asked("a"))
        };
        store.report(&own).await.unwrap();
        let end = noon() + TimeDelta::seconds(1);
        store.run_ended("3", Some(2), end).await.unwrap();
        assert_eq!(store.agents().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_start_that_comes_after_the_end_is_no_news() {
        let folder = Folder::new();
        let store = folder.open().await;
        let start = |run: &str, seconds: i64| LiveReport {
            at: noon() + TimeDelta::seconds(seconds),
            ..LiveReport::from_shell("aider", run, asked("aider"))
        };
        store.run_ended("1", Some(127), noon()).await.unwrap();
        assert_eq!(store.report(&start("1", 0)).await.unwrap(), None);
        assert!(store.report(&start("2", 0)).await.unwrap().is_some());
        // Nobody needs to know that forever.
        let later = noon() + REMEMBERED + TimeDelta::seconds(1);
        store.run_ended("3", Some(0), later).await.unwrap();
        let again = start("1", REMEMBERED.num_seconds() + 2);
        assert!(store.report(&again).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_program_that_sleeps_has_not_ended() {
        let folder = Folder::new();
        let store = folder.open().await;
        let of_run = |report: LiveReport| LiveReport {
            run: Some("1".into()),
            ..report
        };
        let chat = of_run(news("s1", 0, asked("a")));
        store.report(&chat).await.unwrap();
        let at = noon() + TimeDelta::seconds(60);
        store.run_ended("1", Some(148), at).await.unwrap();
        let chat = store.find("codex", "s1").await.unwrap().unwrap();
        assert!(chat.is_busy(), "it says itself how it goes on");

        // With another one, the shell is the only one who could.
        let start = LiveReport {
            at: noon(),
            ..LiveReport::from_shell("aider", "2", asked("aider"))
        };
        store.report(&start).await.unwrap();
        store.run_ended("2", Some(146), at).await.unwrap();
        let aider = store.find("aider", "run:2").await.unwrap().unwrap();
        assert_eq!(
            (aider.status, aider.is_open()),
            (LiveStatus::Stopped, false)
        );
        assert_eq!(aider.detail.as_deref(), Some("suspended in its shell"));
    }

    #[tokio::test]
    async fn what_was_found_out_does_not_replace_newer_news() {
        let folder = Folder::new();
        let store = folder.open().await;
        let agent = store.report(&news("s1", 0, asked("a"))).await.unwrap();
        let mut agent = agent.unwrap();
        let read_at = agent.updated_at;
        agent.lost(noon() + TimeDelta::seconds(1), None);
        // Its hook was faster: it goes on in another window.
        store.report(&news("s1", 2, asked("b"))).await.unwrap();
        assert!(!store.settle(&agent, true, read_at).await.unwrap());
        assert!(!store.settle(&agent, false, read_at).await.unwrap());
        let now = store.agents().await.unwrap().remove(0);
        assert_eq!((now.status, now.is_open()), (LiveStatus::Running, true));

        let read_at = now.updated_at;
        agent = now;
        agent.lost(noon() + TimeDelta::seconds(3), Some(read_at));
        assert!(store.settle(&agent, true, read_at).await.unwrap());
        assert_eq!(store.agents().await.unwrap(), [agent.clone()]);
        assert!(store.settle(&agent, false, read_at).await.unwrap());
        assert!(store.agents().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn only_what_is_over_is_cleared() {
        let folder = Folder::new();
        let store = folder.open().await;
        let waits = LiveNews::NeedsUser { what: None };
        for (session, all) in [
            ("running", vec![asked("a")]),
            ("waiting", vec![asked("a"), waits]),
            ("idle", vec![LiveNews::Opened]),
            ("completed", vec![asked("a"), done()]),
            ("failed", vec![asked("a"), LiveNews::Failed { why: None }]),
            ("stopped", vec![asked("a"), LiveNews::Stopped]),
            (
                "closed",
                vec![asked("a"), done(), LiveNews::Closed { exit_code: None }],
            ),
        ] {
            for what in all {
                store.report(&news(session, 0, what)).await.unwrap();
            }
        }
        let mut stale = store
            .report(&news("stale", 0, asked("a")))
            .await
            .unwrap()
            .unwrap();
        let read_at = stale.updated_at;
        stale.lost(noon(), None);
        assert!(store.settle(&stale, true, read_at).await.unwrap());

        assert_eq!(store.clear(Some("/work/shop")).await.unwrap(), 0);
        let there = LiveReport {
            project: Some("/work/shop".into()),
            ..news("there", 0, asked("a"))
        };
        store.report(&there).await.unwrap();
        store.report(&news("there", 1, done())).await.unwrap();
        assert_eq!(store.clear(Some("/work/shop")).await.unwrap(), 1);
        assert_eq!(store.clear(None).await.unwrap(), 5);
        let mut left: Vec<_> = store.agents().await.unwrap();
        left.sort_by(|a, b| a.session.cmp(&b.session));
        let left: Vec<_> = left.iter().map(|a| a.session.as_str()).collect();
        assert_eq!(left, ["idle", "running", "waiting"]);

        let id = store.agents().await.unwrap()[0].id;
        assert!(store.remove(id).await.unwrap());
        assert!(!store.remove(id).await.unwrap());
        assert_eq!(store.agents().await.unwrap().len(), 2);

        store.run_ended("1", None, noon()).await.unwrap();
        store.forget_all().await.unwrap();
        assert!(store.agents().await.unwrap().is_empty());
        assert!(!store.has_ended("1").await.unwrap());
    }

    /// Whether `text` is anywhere in the files of the store.
    fn is_in_files(folder: &Folder, text: &str) -> bool {
        let dir = folder.file().parent().unwrap().to_owned();
        let files = std::fs::read_dir(dir).unwrap().flatten();
        files.into_iter().any(|file| {
            let bytes = std::fs::read(file.path()).unwrap();
            bytes
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        })
    }

    #[tokio::test]
    async fn what_is_forgotten_is_not_left_in_the_file() {
        let folder = Folder::new();
        for all in [false, true] {
            let store = folder.open().await;
            store
                .report(&news("s1", 0, asked("Call Bluewhale")))
                .await
                .unwrap();
            store.report(&news("s1", 1, done())).await.unwrap();
            assert!(is_in_files(&folder, "Bluewhale"));
            if all {
                // Another program has the file open.
                let other = folder.open().await;
                store.forget_all().await.unwrap();
                assert!(!is_in_files(&folder, "Bluewhale"));
                drop(other);
            } else {
                assert_eq!(store.clear(None).await.unwrap(), 1);
                drop(store);
            }
            assert!(!is_in_files(&folder, "Bluewhale"), "{all}");
        }
    }

    #[tokio::test]
    async fn secrets_are_taken_out_of_it() {
        let folder = Folder::new();
        let store = folder.open().await;
        let key = concat!("AK", "IAIOSFODNN7EXAMPLE");
        let edit = |file: &str| LiveNews::Edited { file: file.into() };
        let why = Some(format!("bad key {key}"));
        for (session, all) in [
            ("task", vec![asked("Call Bluewhale")]),
            ("detail", vec![asked("a"), LiveNews::Failed { why }]),
            (
                "file",
                vec![asked("a"), edit("Bluewhale/a.rs"), edit("b.rs")],
            ),
            ("nothing", vec![asked("Call blue whales")]),
        ] {
            for what in all {
                store.report(&news(session, 0, what)).await.unwrap();
            }
        }
        for (session, branch, workspace) in [
            ("branch", "feat/Bluewhale", "/work/shop"),
            ("folder", "main", "/work/Bluewhale"),
        ] {
            let report = LiveReport {
                branch: Some(branch.into()),
                workspace: Some(workspace.into()),
                ..news(session, 0, asked("a"))
            };
            store.report(&report).await.unwrap();
        }
        let before = store.agents().await.unwrap();

        // Without the text, there is only the key.
        let nothing = ExactTexts::default();
        assert_eq!(store.scrub(&nothing, false).await.unwrap(), 1);
        let name = ExactTexts::from_lines("Bluewhale").unwrap();
        assert_eq!(store.scrub(&name, false).await.unwrap(), 5);
        assert_eq!(store.agents().await.unwrap(), before, "only looked for");

        assert_eq!(store.scrub(&name, true).await.unwrap(), 5);
        for text in ["Bluewhale", key] {
            assert!(!is_in_files(&folder, text), "{text}");
        }
        let task = store.find("codex", "task").await.unwrap().unwrap();
        assert_eq!(task.task.as_deref(), Some("Call [REDACTED]"));
        assert_eq!(task.status, LiveStatus::Running);
        let detail = store.find("codex", "detail").await.unwrap().unwrap();
        assert_eq!(detail.detail.as_deref(), Some("bad key [REDACTED]"));
        let file = store.find("codex", "file").await.unwrap().unwrap();
        assert_eq!(file.files, ["[REDACTED]/a.rs", "b.rs"]);
        let branch = store.find("codex", "branch").await.unwrap().unwrap();
        assert_eq!(branch.branch.as_deref(), Some("feat/[REDACTED]"));
        assert_eq!(store.find("codex", "folder").await.unwrap(), None);
        let is_same = |agent: &&LiveAgent| agent.session == "nothing";
        let same = store.find("codex", "nothing").await.unwrap();
        assert_eq!(same.as_ref(), before.iter().find(is_same));
        assert_eq!(store.scrub(&name, true).await.unwrap(), 0);

        // A window that had read the list before does not bring the text back.
        let mut old = before.into_iter().find(|agent| agent.session == "task");
        let old = old.as_mut().unwrap();
        let read_at = old.updated_at;
        old.lost(noon(), None);
        assert!(!store.settle(old, true, read_at).await.unwrap());
        assert!(!is_in_files(&folder, "Bluewhale"));
    }

    #[tokio::test]
    async fn old_chats_are_forgotten() {
        let folder = Folder::new();
        let store = folder.open().await;
        let end = || LiveNews::Closed { exit_code: None };
        store.report(&news("old", 0, asked("a"))).await.unwrap();
        store.report(&news("old", 1, end())).await.unwrap();
        store.report(&news("open", 0, asked("a"))).await.unwrap();
        let days = |days: i64| TimeDelta::days(days).num_seconds();
        store
            .report(&news("new", days(6), asked("a")))
            .await
            .unwrap();
        assert_eq!(store.agents().await.unwrap().len(), 3);
        store
            .report(&news("new", days(7) + 2, done()))
            .await
            .unwrap();
        let agents = store.agents().await.unwrap();
        let left: Vec<_> = agents.iter().map(|a| a.session.as_str()).collect();
        assert_eq!(left, ["new", "open"], "an open chat stays");

        let many = i64::from(MOST as i32) + 5;
        for n in 0..many {
            let session = format!("s{n}");
            store
                .report(&news(&session, days(7) + n, asked("a")))
                .await
                .unwrap();
            store
                .report(&news(&session, days(7) + n, end()))
                .await
                .unwrap();
        }
        let agents = store.agents().await.unwrap();
        assert_eq!(agents.len() as i64, MOST + 2);
        assert!(agents.iter().all(|a| a.session != "s4"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn hooks_that_run_at_the_same_time_all_count() {
        // They also make the file at the same time.
        for _ in 0..8 {
            let folder = Folder::new();
            let tasks: Vec<_> = (0..12)
                .map(|n| {
                    let file = folder.file();
                    tokio::spawn(async move {
                        let store = LiveStore::open(&file).await?;
                        let edit = LiveNews::Edited {
                            file: format!("{n}.rs"),
                        };
                        store.report(&news("s1", n, edit)).await
                    })
                })
                .collect();
            for task in tasks {
                task.await.unwrap().unwrap();
            }
            let agents = folder.open().await.agents().await.unwrap();
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0].files.len(), 12);
        }
    }

    #[tokio::test]
    async fn a_damaged_file_is_made_anew() {
        let folder = Folder::new();
        for start in [100, 0] {
            let store = folder.open().await;
            store.report(&news("s1", 0, asked("a"))).await.unwrap();
            assert_eq!(store.agents().await.unwrap().len(), 1);
            // Closing it moves everything into the file.
            drop(store);
            let mut bytes = std::fs::read(folder.file()).unwrap();
            assert!(bytes.len() > 4_096);
            bytes[start..].fill(0);
            std::fs::write(folder.file(), bytes).unwrap();
            let store = folder.open().await;
            assert!(store.agents().await.unwrap().is_empty(), "from {start}");
        }
    }

    #[tokio::test]
    async fn a_file_that_is_not_from_this_traz_is_left_alone() {
        let folder = Folder::new();
        let file = folder.file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let error_of = async |file: &Path| {
            let error = LiveStore::open(file).await.err().unwrap();
            format!("{error:#}")
        };
        let text = "Somebody pointed traz to the wrong file. ".repeat(40);
        for text in [&text[..], "short"] {
            std::fs::write(&file, text).unwrap();
            let error = error_of(&file).await;
            assert!(error.contains("live.db is not from traz: "), "{error}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }

        let connect = async |file: &Path| {
            let database = libsql::Builder::new_local(file.to_str().unwrap());
            database.build().await.unwrap().connect().unwrap()
        };
        std::fs::remove_file(&file).unwrap();
        let conn = connect(&file).await;
        conn.execute("CREATE TABLE agents (name TEXT)", ())
            .await
            .unwrap();
        conn.execute("INSERT INTO agents VALUES ('007')", ())
            .await
            .unwrap();
        let error = error_of(&file).await;
        assert!(error.contains("already exists"), "{error}");
        let mut rows = conn.query("SELECT name FROM agents", ()).await.unwrap();
        let name: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
        assert_eq!(name, "007");
        drop((rows, conn));

        let newer = file.with_file_name("newer.db");
        let store = LiveStore::open(&newer).await.unwrap();
        store
            .conn
            .execute("PRAGMA user_version = 99", ())
            .await
            .unwrap();
        drop(store);
        let error = error_of(&newer).await;
        assert!(error.contains("newer traz"), "{error}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nobody_else_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new();
        folder.open().await;
        let mode = std::fs::metadata(folder.file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
