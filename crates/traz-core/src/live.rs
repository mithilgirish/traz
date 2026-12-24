//! What the coding agents on this computer are doing right now, as their hooks
//! and the shell report it.
//!
//! One [`LiveAgent`] is one chat: what the agent works on, whether it still
//! does, and which process it is. So a chat that nobody closed, because its
//! program crashed or its window was closed, does not look busy forever.

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

/// Most files that a task is kept with, the latest ones.
pub const MAX_LIVE_FILES: usize = 20;

/// Longest text of a task, in characters.
pub const MAX_LIVE_TASK: usize = 160;

/// How the session of an agent starts that only the shell knows of.
const FROM_SHELL: &str = "run:";

/// What an agent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LiveStatus {
    /// It works on a task.
    Running,
    /// It cannot go on before the user answers, say whether it may run a
    /// command.
    Waiting,
    /// Its chat is open, and nothing was asked in it yet.
    Idle,
    /// It is done with the last task.
    Completed,
    /// The last task ended with an error.
    Failed,
    /// The user stopped the last task, or closed the chat in the middle of it.
    Stopped,
    /// Its process is gone, although the task was not done: it crashed, or its
    /// window was closed.
    Stale,
}

impl LiveStatus {
    pub const ALL: [LiveStatus; 7] = [
        LiveStatus::Running,
        LiveStatus::Waiting,
        LiveStatus::Idle,
        LiveStatus::Completed,
        LiveStatus::Failed,
        LiveStatus::Stopped,
        LiveStatus::Stale,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LiveStatus::Running => "running",
            LiveStatus::Waiting => "waiting",
            LiveStatus::Idle => "idle",
            LiveStatus::Completed => "completed",
            LiveStatus::Failed => "failed",
            LiveStatus::Stopped => "stopped",
            LiveStatus::Stale => "stale",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.as_str() == text)
    }

    /// A character for it in a list, one column wide.
    pub fn mark(self) -> &'static str {
        match self {
            LiveStatus::Running => "●",
            LiveStatus::Waiting => "?",
            LiveStatus::Idle => "○",
            LiveStatus::Completed => "✓",
            LiveStatus::Failed => "✗",
            LiveStatus::Stopped => "■",
            LiveStatus::Stale => "!",
        }
    }

    /// Whether the agent is in the middle of a task.
    pub fn is_busy(self) -> bool {
        matches!(self, LiveStatus::Running | LiveStatus::Waiting)
    }

    /// Whether this is how a task ended.
    pub fn is_over(self) -> bool {
        !self.is_busy() && self != LiveStatus::Idle
    }
}

/// A process. Numbers are used again, so when it started tells it apart from a
/// later one with the same number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveProcess {
    pub pid: u32,
    /// When it started, in the words of the operating system. Only good for
    /// comparing.
    pub started: String,
}

/// A span of time in at most two units: `45s`, `4m 12s`, `2h 5m` or `3d 4h`.
pub fn short_span(span: TimeDelta) -> String {
    let seconds = span.num_seconds().max(0);
    let (minutes, hours, days) = (seconds / 60, seconds / 3_600, seconds / 86_400);
    let (first, second) = match (days, hours, minutes) {
        (0, 0, 0) => return format!("{seconds}s"),
        (0, 0, _) => ((minutes, 'm'), (seconds % 60, 's')),
        (0, ..) => ((hours, 'h'), (minutes % 60, 'm')),
        _ => ((days, 'd'), (hours % 24, 'h')),
    };
    match second {
        (0, _) => format!("{}{}", first.0, first.1),
        _ => format!("{}{} {}{}", first.0, first.1, second.0, second.1),
    }
}

/// Whether a shell gives this exit code for a program that Ctrl+Z has put to
/// sleep, or that wants to read while it is in the background.
pub fn is_suspended(exit_code: i32) -> bool {
    (146..=150).contains(&exit_code)
}

/// What an agent does by the word of its own program. Some keep that in a file as
/// long as they run. It holds until it changes, while [`LiveNews`] are only the
/// moments that there is a hook for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnWord {
    pub doing: Doing,
    /// Since when, if that is known.
    pub since: Option<DateTime<Utc>>,
}

/// See [`OwnWord`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doing {
    /// It works, or its subagents do.
    Works,
    /// It cannot go on before the user answers.
    Waits { what: Option<String> },
    /// Its turn is over. Something that it started can still run in the
    /// background.
    Rests { in_background: bool },
}

/// How far a hook and the [`OwnWord`] about the same moment can be apart.
const LAG: TimeDelta = TimeDelta::seconds(2);

/// What is said about an agent that is done while something that it started is not.
const IN_BACKGROUND: &str = "still busy in the background";

/// Something that happened in a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveNews {
    /// It was opened, or goes on after it was closed.
    Opened,
    /// The agent got a task. `None` if it went on by itself, say because a
    /// command in the background has ended.
    Asked { task: Option<String> },
    /// The agent works on this task. Antigravity says so before every call of
    /// its model, for a new task as well as for the one it has.
    Works { task: Option<String> },
    /// The agent changed a file.
    Edited { file: String },
    /// The agent asks the user something.
    NeedsUser { what: Option<String> },
    /// The user has answered.
    GoesOn,
    /// The agent is done with the task. `note` is what is left to say.
    Finished { note: Option<String> },
    /// The agent is done with its own part, and its subagents go on with the task.
    /// `who` says how many.
    LeftToOthers { who: String },
    /// The task ended with an error.
    Failed { why: Option<String> },
    /// The user stopped the agent.
    Stopped,
    /// The chat was closed, or its program has ended.
    Closed { exit_code: Option<i32> },
}

/// What a hook has to say about a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveReport {
    /// The agent, by the name that `traz setup` has for it.
    pub agent: String,
    /// The agent's own id of the chat.
    pub session: String,
    pub news: LiveNews,
    pub at: DateTime<Utc>,
    /// The agent's own id of the turn, if it has one. Hooks that run in the
    /// background can arrive in another order than they were started in.
    pub turn: Option<String>,
    /// The folder that the agent works in.
    pub workspace: Option<String>,
    /// The project with a memory that the folder is in.
    pub project: Option<String>,
    pub branch: Option<String>,
    pub process: Option<LiveProcess>,
    /// The file that the agent keeps the chat in.
    pub transcript: Option<String>,
    /// Which command of a shell the agent was started by.
    pub run: Option<String>,
}

impl LiveReport {
    pub fn new(agent: &str, session: &str, news: LiveNews) -> Self {
        Self {
            agent: agent.to_owned(),
            session: session.to_owned(),
            news,
            at: Utc::now(),
            turn: None,
            workspace: None,
            project: None,
            branch: None,
            process: None,
            transcript: None,
            run: None,
        }
    }

    /// The report of a shell about the agent that its command `run` starts. As
    /// soon as the agent has something to say itself, that takes its place.
    pub fn from_shell(agent: &str, run: &str, news: LiveNews) -> Self {
        Self {
            run: Some(run.to_owned()),
            ..Self::new(agent, &format!("{FROM_SHELL}{run}"), news)
        }
    }

    /// Whether only the shell knows of the agent.
    pub fn is_from_shell(&self) -> bool {
        self.session.starts_with(FROM_SHELL)
    }
}

/// A chat with a coding agent, and what the agent is doing in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveAgent {
    pub id: i64,
    pub agent: String,
    pub session: String,
    pub status: LiveStatus,
    /// What it was asked last, in one line.
    pub task: Option<String>,
    /// What else there is to say about the status, such as the error. A running
    /// agent has one only while others work on its task: its subagents.
    pub detail: Option<String>,
    pub workspace: String,
    pub project: Option<String>,
    pub branch: Option<String>,
    pub process: Option<LiveProcess>,
    /// The files that it changed for this task, the latest last.
    pub files: Vec<String>,
    #[serde(skip)]
    pub transcript: Option<String>,
    #[serde(skip)]
    pub turn: Option<String>,
    /// The turn before that.
    #[serde(skip)]
    pub last_turn: Option<String>,
    #[serde(skip)]
    pub run: Option<String>,
    /// When the chat was opened.
    pub started_at: DateTime<Utc>,
    pub task_started_at: Option<DateTime<Utc>>,
    pub task_ended_at: Option<DateTime<Utc>>,
    /// When something was last heard of it.
    pub updated_at: DateTime<Utc>,
    /// When the chat was closed. `None` as long as it is open.
    pub ended_at: Option<DateTime<Utc>>,
    /// The exit code of the program, if a shell saw it end.
    pub exit_code: Option<i32>,
}

impl LiveAgent {
    /// The chat of the first report about it, before the news in it.
    pub fn new(report: &LiveReport) -> Self {
        Self {
            id: 0,
            agent: report.agent.clone(),
            session: report.session.clone(),
            status: LiveStatus::Idle,
            task: None,
            detail: None,
            workspace: report.workspace.clone().unwrap_or_default(),
            project: report.project.clone(),
            branch: report.branch.clone(),
            process: report.process.clone(),
            files: Vec::new(),
            transcript: report.transcript.clone(),
            turn: None,
            last_turn: None,
            run: report.run.clone(),
            started_at: report.at,
            task_started_at: None,
            task_ended_at: None,
            updated_at: report.at,
            ended_at: None,
            exit_code: None,
        }
    }

    /// Whether the chat is still open.
    pub fn is_open(&self) -> bool {
        self.ended_at.is_none()
    }

    /// Whether only the shell knows of the agent, which has no hooks of its own.
    /// Then its task is the command that started it, and it runs as long as its
    /// program does.
    pub fn is_from_shell(&self) -> bool {
        self.session.starts_with(FROM_SHELL)
    }

    /// Whether the agent is in the middle of a task.
    pub fn is_busy(&self) -> bool {
        self.is_open() && self.status.is_busy()
    }

    /// When something last changed.
    pub fn last_change(&self) -> DateTime<Utc> {
        self.ended_at
            .unwrap_or(self.updated_at)
            .max(self.updated_at)
    }

    /// The name of the folder of its project, or of the one that it works in.
    pub fn place(&self) -> &str {
        let dir = self.project.as_deref().unwrap_or(&self.workspace);
        let name = dir.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next();
        name.filter(|name| !name.is_empty()).unwrap_or(dir)
    }

    /// Its process as people read it: `PID 4711`. `None` once it has ended,
    /// because the number can be that of another program then.
    pub fn process_label(&self) -> Option<String> {
        let pid = self.process.as_ref().filter(|_| self.is_open())?.pid;
        Some(if self.is_from_shell() {
            // Only the shell is known that waits for it.
            format!("shell PID {pid}")
        } else {
            format!("PID {pid}")
        })
    }

    /// What it is doing in a few words, with the time that goes with it:
    /// `running for 4m 12s`.
    pub fn state(&self, now: DateTime<Utc>) -> String {
        let status = self.status.as_str();
        if self.status == LiveStatus::Waiting {
            let since = short_span(now - self.updated_at);
            return format!("waiting for the user for {since}");
        }
        if self.is_busy() {
            let span = self.duration(now).unwrap_or_default();
            return format!("{status} for {}", short_span(span));
        }
        if self.status == LiveStatus::Idle {
            return status.to_owned();
        }
        let end = self.task_ended_at.unwrap_or(self.last_change());
        let ago = format!("{} ago", short_span(now - end));
        if self.status == LiveStatus::Stale {
            // Nobody saw when it ended.
            return format!("{status}, last seen {ago}");
        }
        let ago = format!("{status} {ago}");
        match self.duration(now) {
            Some(took) => format!("{ago} after {}", short_span(took)),
            None => ago,
        }
    }

    /// Sorts agents for people: those that need them first, then those at work,
    /// then the rest, and the latest first in each.
    pub fn order(&self) -> impl Ord + use<> {
        // The time of a task at work stays the same, and so does its place.
        let (rank, at) = match self.status {
            LiveStatus::Waiting if self.is_open() => (0, self.task_started_at),
            LiveStatus::Running if self.is_open() => (1, self.task_started_at),
            _ => (2, Some(self.last_change())),
        };
        (rank, std::cmp::Reverse((at, self.id)))
    }

    /// How long it works on the task, or worked on it. `None` if nobody saw when
    /// it ended.
    pub fn duration(&self, now: DateTime<Utc>) -> Option<TimeDelta> {
        let end = self.task_ended_at.or(self.is_busy().then_some(now))?;
        Some((end - self.task_started_at?).max(TimeDelta::zero()))
    }

    /// Take in what a hook reported. Returns `false` if there is nothing left to
    /// say about the chat: it was closed before anything was asked in it.
    pub fn hear(&mut self, report: &LiveReport) -> bool {
        let at = report.at;
        // A subagent in the background can still change files for an older turn.
        let is_of_any_turn = matches!(
            report.news,
            LiveNews::Opened | LiveNews::Closed { .. } | LiveNews::Edited { .. }
        );
        if !is_of_any_turn && report.turn.is_some() && report.turn == self.last_turn {
            // The next turn was faster, say because its prompt was in a queue.
            return true;
        }
        let is_other_turn = report.turn.is_some() && report.turn != self.turn;
        // Whether a report on how the task ended is news.
        let can_end = self.status.is_busy() || self.status == LiveStatus::Idle || is_other_turn;
        let is_other_program = matches!(
            (&self.process, &report.process),
            (Some(known), Some(new)) if known != new
        );
        let heard_before = self.updated_at;
        self.updated_at = self.updated_at.max(at);

        // Where it is and which process it is can change, say if the chat goes
        // on in another window.
        for (known, new) in [
            (&mut self.project, &report.project),
            (&mut self.branch, &report.branch),
            (&mut self.transcript, &report.transcript),
            (&mut self.run, &report.run),
        ] {
            if new.is_some() {
                known.clone_from(new);
            }
        }
        if report.process.is_some() {
            self.process.clone_from(&report.process);
        }

        match &report.news {
            LiveNews::Opened => {
                if self.is_busy() {
                    // The hook of the first prompt can be faster than this one, and
                    // Claude Code also says it in the middle of a task, when it
                    // shortens a long chat.
                    if !is_other_program {
                        return true;
                    }
                    // The one that worked on the task crashed, and nobody saw it.
                    self.end(LiveStatus::Stopped, None, Some(heard_before));
                }
                if let Some(workspace) = &report.workspace {
                    self.workspace.clone_from(workspace);
                }
                self.started_at = at;
                self.ended_at = None;
                self.exit_code = None;
                if self.status == LiveStatus::Stale {
                    self.status = LiveStatus::Stopped;
                    self.detail = None;
                }
            }
            LiveNews::Works { task }
                if self.is_busy() && (task.is_none() || *task == self.task) =>
            {
                self.goes_on(at);
            }
            // Something in the background has ended, and it is still the same task.
            LiveNews::Asked { task: None } if self.is_busy() => self.goes_on(at),
            LiveNews::Asked { task } | LiveNews::Works { task } => {
                let ended_already = !is_other_turn && report.turn.is_some();
                if let Some(task) = task {
                    self.task = Some(task.clone());
                    self.files.clear();
                }
                if let Some(workspace) = &report.workspace {
                    self.workspace.clone_from(workspace);
                }
                if ended_already && self.status.is_over() {
                    self.task_started_at = Some(at).min(self.task_ended_at);
                } else {
                    self.status = LiveStatus::Running;
                    self.detail = None;
                    self.task_started_at = Some(at);
                    self.task_ended_at = None;
                    self.ended_at = None;
                    self.exit_code = None;
                }
            }
            LiveNews::Edited { file } => {
                self.files.retain(|known| known != file);
                self.files.push(file.clone());
                if self.files.len() > MAX_LIVE_FILES {
                    self.files.remove(0);
                }
                // After the end of a task, a subagent in the background still
                // works on it.
                if matches!(self.status, LiveStatus::Waiting | LiveStatus::Idle) {
                    self.goes_on(at);
                }
            }
            LiveNews::NeedsUser { what } => {
                if self.is_open() {
                    self.waits(what, at);
                }
            }
            LiveNews::GoesOn => {
                if self.status == LiveStatus::Waiting {
                    self.goes_on(at);
                }
            }
            LiveNews::Finished { note } if can_end => {
                self.end(LiveStatus::Completed, note.clone(), Some(at));
            }
            LiveNews::LeftToOthers { who } if can_end => {
                self.goes_on(at);
                self.detail = Some(who.clone());
            }
            LiveNews::Failed { why } if can_end => {
                self.end(LiveStatus::Failed, why.clone(), Some(at));
            }
            LiveNews::Stopped if self.status.is_busy() || is_other_turn => {
                self.end(LiveStatus::Stopped, None, Some(at));
            }
            LiveNews::Finished { .. }
            | LiveNews::LeftToOthers { .. }
            | LiveNews::Failed { .. }
            | LiveNews::Stopped => {}
            LiveNews::Closed { exit_code } => {
                if !self.is_open() {
                    // The agent said so itself, and now the shell knows how.
                    self.exit_code = self.exit_code.or(*exit_code);
                    return true;
                }
                self.exit_code = *exit_code;
                if self.status.is_busy() {
                    let (status, detail) = match *exit_code {
                        Some(0) => (LiveStatus::Completed, None),
                        // Ctrl+C in a Unix shell, and on Windows.
                        Some(130 | -1_073_741_510) => (LiveStatus::Stopped, None),
                        Some(code) if is_suspended(code) => (
                            LiveStatus::Stopped,
                            Some("suspended in its shell".to_owned()),
                        ),
                        Some(code) => (LiveStatus::Failed, Some(format!("exit code {code}"))),
                        None => (
                            LiveStatus::Stopped,
                            Some("closed before it was done".to_owned()),
                        ),
                    };
                    self.end(status, detail, Some(at));
                }
                if self.status == LiveStatus::Idle && self.task.is_none() {
                    return false;
                }
                self.close(at);
            }
        }
        // The turn is the one that it works on, or that it ended last. An edit can
        // be there before the prompt that asked for it.
        let is_of_turn = matches!(
            report.news,
            LiveNews::Asked { .. }
                | LiveNews::Works { .. }
                | LiveNews::Finished { .. }
                | LiveNews::LeftToOthers { .. }
                | LiveNews::Failed { .. }
                | LiveNews::Stopped
        );
        if is_of_turn && is_other_turn {
            self.last_turn = std::mem::replace(&mut self.turn, report.turn.clone());
        }
        true
    }

    /// Bring it in line with the word of its own program, read `now`. There is no
    /// hook for the answer to a question, and not in every tool one for a user who
    /// stops the agent. If the program `is_gone`, no hook comes any more that would
    /// know better.
    pub fn agree_with(&mut self, word: &OwnWord, now: DateTime<Utc>, is_gone: bool) {
        if is_gone && !matches!(word.doing, Doing::Rests { .. }) {
            // It had no time to write down that it was done.
            return;
        }
        let has_passed = |at: DateTime<Utc>| is_gone || now - at > LAG;
        let is_settled = has_passed(self.updated_at);
        let is_news = is_settled || word.since > Some(self.updated_at);
        let at = word.since.unwrap_or(now);
        match (&word.doing, self.status) {
            // Another prompt was in its queue when the user stopped it.
            (Doing::Works, LiveStatus::Waiting | LiveStatus::Stopped) if is_news => {
                self.goes_on(at);
            }
            // It has not rested since. If it has, the user does something without
            // a task, such as a command of their own.
            (Doing::Works, LiveStatus::Completed)
                if is_settled && word.since.is_none_or(|at| Some(at) <= self.task_ended_at) =>
            {
                let who = self.detail.take().unwrap_or(IN_BACKGROUND.to_owned());
                self.goes_on(at);
                self.detail = Some(who);
            }
            (Doing::Waits { what }, LiveStatus::Waiting) => {
                // The hook can say more on it. But the one of Claude Code says of a
                // question, too, that it needs a permission.
                let known = self.detail.as_deref().unwrap_or_default();
                if let Some(what) = what
                    && !known.starts_with(what)
                {
                    self.detail = Some(what.clone());
                }
                return;
            }
            (Doing::Waits { .. }, LiveStatus::Idle) => return,
            (Doing::Waits { what }, _) if is_news => self.waits(what, at),
            // It has not heard of the task yet.
            (Doing::Rests { .. }, _) if self.task_started_at > Some(at + LAG) => return,
            (Doing::Rests { in_background }, status)
                if is_settled && word.since.is_none_or(has_passed) =>
            {
                let note = in_background.then(|| IN_BACKGROUND.to_owned());
                match status {
                    LiveStatus::Running if self.detail.is_some() => {
                        self.end(LiveStatus::Completed, note, Some(at));
                    }
                    LiveStatus::Running | LiveStatus::Waiting => {
                        self.end(LiveStatus::Stopped, None, Some(at));
                    }
                    LiveStatus::Completed if !in_background => {
                        self.detail = None;
                        return;
                    }
                    _ => return,
                }
            }
            _ => return,
        }
        self.updated_at = self.updated_at.max(at);
    }

    /// Its process is gone, or gave no sign of life for too long, which was found
    /// out `now`. `last_sign` is when it still worked, if that is known. Returns
    /// `false` if there is nothing left to say about the chat.
    pub fn lost(&mut self, now: DateTime<Utc>, last_sign: Option<DateTime<Utc>>) -> bool {
        if !self.is_open() {
            return true;
        }
        if self.status == LiveStatus::Idle && self.task.is_none() {
            return false;
        }
        if self.status.is_busy() {
            let detail = "its program ended before the task was done".to_owned();
            self.end(LiveStatus::Stale, Some(detail), last_sign);
        }
        self.close(now);
        true
    }

    fn close(&mut self, at: DateTime<Utc>) {
        if self.status == LiveStatus::Completed {
            // What still ran in the background has ended with it.
            self.detail = None;
        }
        self.ended_at = Some(at);
    }

    fn waits(&mut self, what: &Option<String>, at: DateTime<Utc>) {
        self.status = LiveStatus::Waiting;
        self.detail.clone_from(what);
        self.task_started_at.get_or_insert(at);
        self.task_ended_at = None;
    }

    fn goes_on(&mut self, at: DateTime<Utc>) {
        self.status = LiveStatus::Running;
        self.detail = None;
        self.task_started_at.get_or_insert(at);
        self.task_ended_at = None;
    }

    fn end(&mut self, status: LiveStatus, detail: Option<String>, at: Option<DateTime<Utc>>) {
        if !self.status.is_busy() {
            // Nobody has heard of its start. The time is that of the task before.
            self.task_started_at = None;
        }
        self.status = status;
        self.detail = detail;
        self.task_ended_at = at;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_is_short() {
        for (seconds, text) in [
            (-5, "0s"),
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (252, "4m 12s"),
            (3_600, "1h"),
            (3_600 + 59, "1h"),
            (7_500, "2h 5m"),
            (86_400, "1d"),
            (86_400 * 3 + 3_600 * 4, "3d 4h"),
        ] {
            assert_eq!(short_span(TimeDelta::seconds(seconds)), text);
        }
    }

    fn start() -> DateTime<Utc> {
        "2026-12-24T05:00:00Z".parse().unwrap()
    }

    /// A chat after `news`, one minute after the other, and whether it is kept.
    fn after(news: &[LiveNews]) -> (LiveAgent, bool) {
        let mut agent = LiveAgent::new(&LiveReport {
            at: start(),
            ..LiveReport::new("claude", "s1", LiveNews::Opened)
        });
        let mut kept = true;
        for (minute, news) in news.iter().enumerate() {
            let report = LiveReport {
                at: start() + TimeDelta::minutes(minute as i64),
                ..LiveReport::new("claude", "s1", news.clone())
            };
            kept = agent.hear(&report);
        }
        (agent, kept)
    }

    fn asked(task: &str) -> LiveNews {
        LiveNews::Asked {
            task: Some(task.to_owned()),
        }
    }

    fn done() -> LiveNews {
        LiveNews::Finished { note: None }
    }

    fn closed() -> LiveNews {
        LiveNews::Closed { exit_code: None }
    }

    #[test]
    fn a_task_runs_and_is_completed() {
        let (agent, _) = after(&[LiveNews::Opened]);
        assert_eq!(agent.status, LiveStatus::Idle);
        assert_eq!(agent.duration(start()), None);

        let (agent, _) = after(&[LiveNews::Opened, asked("fix it")]);
        assert_eq!(agent.status, LiveStatus::Running);
        assert!(agent.is_busy());
        let later = start() + TimeDelta::minutes(5);
        assert_eq!(agent.duration(later), Some(TimeDelta::minutes(4)));

        let (agent, _) = after(&[LiveNews::Opened, asked("fix it"), done()]);
        assert_eq!(agent.status, LiveStatus::Completed);
        assert_eq!(agent.task.as_deref(), Some("fix it"));
        assert!(agent.is_open() && !agent.is_busy());
        assert_eq!(agent.duration(later), Some(TimeDelta::minutes(1)));

        let (agent, _) = after(&[LiveNews::Opened, asked("fix it"), done(), closed()]);
        assert_eq!(agent.status, LiveStatus::Completed, "the result stays");
        assert!(!agent.is_open());

        // The hooks can be new, and the task older.
        let (agent, _) = after(&[LiveNews::Opened, done()]);
        assert_eq!(agent.state(later), "completed 4m ago");
    }

    #[test]
    fn where_it_is_is_said_in_a_few_words() {
        let (mut agent, _) = after(&[asked("a")]);
        for (workspace, project, place) in [
            (r"C:\work\shop\src", Some(r"C:\work\shop"), "shop"),
            ("/work/shop/", None, "shop"),
            ("/", None, "/"),
            ("", None, ""),
        ] {
            agent.workspace = workspace.to_owned();
            agent.project = project.map(str::to_owned);
            assert_eq!(agent.place(), place);
        }
        assert_eq!(agent.process_label(), None);
        agent.process = Some(LiveProcess {
            pid: 4711,
            started: "1".into(),
        });
        assert_eq!(agent.process_label().as_deref(), Some("PID 4711"));
        agent.session = "run:1".into();
        assert_eq!(agent.process_label().as_deref(), Some("shell PID 4711"));
        agent.ended_at = Some(start());
        assert_eq!(agent.process_label(), None);
    }

    #[test]
    fn its_state_is_said_in_a_few_words() {
        let now = start() + TimeDelta::minutes(9);
        let ask = LiveNews::NeedsUser { what: None };
        for (news, text) in [
            (vec![LiveNews::Opened], "idle"),
            (vec![asked("a")], "running for 9m"),
            (vec![asked("a"), ask], "waiting for the user for 8m"),
            (vec![asked("a"), done()], "completed 8m ago after 1m"),
            (
                vec![asked("a"), done(), closed()],
                "completed 8m ago after 1m",
            ),
            (vec![asked("a"), closed()], "stopped 8m ago after 1m"),
        ] {
            assert_eq!(after(&news).0.state(now), text);
        }
        let (mut agent, _) = after(&[asked("a")]);
        agent.lost(now - TimeDelta::seconds(30), None);
        assert_eq!(
            agent.state(now),
            "stale, last seen 30s ago",
            "nobody saw when it ended"
        );
    }

    #[test]
    fn who_needs_the_user_comes_first() {
        let ask = LiveNews::NeedsUser { what: None };
        let named = |name: &str, news: &[LiveNews], minutes: i64| {
            let (mut agent, _) = after(news);
            agent.session = name.to_owned();
            agent.updated_at += TimeDelta::minutes(minutes);
            agent.task_started_at = agent
                .task_started_at
                .map(|at| at + TimeDelta::minutes(minutes));
            agent
        };
        let mut agents = [
            named("done", &[asked("a"), done()], 50),
            named("idle", &[LiveNews::Opened], 60),
            named("old", &[asked("a"), done(), closed()], 0),
            named("busy", &[asked("a")], 1),
            named("busy later", &[asked("a")], 2),
            named("asks", &[asked("a"), ask], 0),
        ];
        agents.sort_by_key(LiveAgent::order);
        let order = agents.each_ref().map(|agent| agent.session.as_str());
        assert_eq!(order, ["asks", "busy later", "busy", "idle", "done", "old"]);
        // More news of an agent at work do not move it.
        agents[2].updated_at += TimeDelta::hours(1);
        agents.sort_by_key(LiveAgent::order);
        assert_eq!(agents[2].session, "busy");
    }

    #[test]
    fn a_question_to_the_user_is_waiting_until_it_is_answered() {
        let ask = LiveNews::NeedsUser {
            what: Some("may it run `rm`?".into()),
        };
        let (agent, _) = after(&[LiveNews::Opened, asked("fix it"), ask.clone()]);
        assert_eq!(agent.status, LiveStatus::Waiting);
        assert_eq!(agent.detail.as_deref(), Some("may it run `rm`?"));
        for answer in [
            LiveNews::GoesOn,
            LiveNews::Edited {
                file: "a.rs".into(),
            },
        ] {
            let (agent, _) = after(&[LiveNews::Opened, asked("fix it"), ask.clone(), answer]);
            assert_eq!(agent.status, LiveStatus::Running);
            assert_eq!(agent.detail, None);
        }
        let (agent, _) = after(&[LiveNews::Opened, asked("fix it"), done(), LiveNews::GoesOn]);
        assert_eq!(agent.status, LiveStatus::Completed, "nothing was asked");
        let (agent, _) = after(&[asked("fix it"), done(), closed(), ask]);
        assert_eq!(agent.status, LiveStatus::Completed, "nobody is there");
        assert!(!agent.is_open());
    }

    #[test]
    fn a_chat_in_which_nothing_was_asked_leaves_nothing() {
        let (_, kept) = after(&[LiveNews::Opened, closed()]);
        assert!(!kept);
        let (mut agent, _) = after(&[LiveNews::Opened]);
        assert!(!agent.lost(start(), None));
        // But the last task of a chat that was opened again stays.
        let (agent, kept) = after(&[
            LiveNews::Opened,
            asked("fix it"),
            done(),
            closed(),
            LiveNews::Opened,
        ]);
        assert!(kept && agent.is_open());
        assert_eq!(agent.status, LiveStatus::Completed);
        let (agent, kept) = after(&[
            LiveNews::Opened,
            asked("fix it"),
            done(),
            closed(),
            LiveNews::Opened,
            closed(),
        ]);
        assert!(kept && !agent.is_open());
    }

    #[test]
    fn a_long_chat_that_is_shortened_goes_on() {
        // Claude Code reports a new start of the session in the middle.
        let (agent, _) = after(&[LiveNews::Opened, asked("fix it"), LiveNews::Opened]);
        assert_eq!(agent.status, LiveStatus::Running);
        assert_eq!(agent.task_started_at, Some(start() + TimeDelta::minutes(1)));
    }

    #[test]
    fn an_agent_that_goes_on_by_itself_keeps_its_task() {
        let by_itself = LiveNews::Asked { task: None };
        let file = LiveNews::Edited {
            file: "a.rs".into(),
        };
        let (agent, _) = after(&[asked("fix it"), file, done(), by_itself]);
        assert_eq!(agent.status, LiveStatus::Running);
        assert_eq!(agent.task.as_deref(), Some("fix it"));
        assert_eq!(agent.files, ["a.rs"]);
        let (agent, _) = after(&[asked("fix it"), asked("and this")]);
        assert_eq!(agent.task.as_deref(), Some("and this"));
    }

    #[test]
    fn the_exit_code_says_how_a_program_ended() {
        for (code, status, detail) in [
            (Some(0), LiveStatus::Completed, None),
            (Some(130), LiveStatus::Stopped, None),
            (Some(-1_073_741_510), LiveStatus::Stopped, None),
            (Some(2), LiveStatus::Failed, Some("exit code 2")),
            (
                Some(148),
                LiveStatus::Stopped,
                Some("suspended in its shell"),
            ),
            (None, LiveStatus::Stopped, Some("closed before it was done")),
        ] {
            let end = LiveNews::Closed { exit_code: code };
            let (agent, kept) = after(&[asked("aider"), end]);
            assert!(kept);
            assert_eq!(agent.status, status, "{code:?}");
            assert_eq!(agent.detail.as_deref(), detail, "{code:?}");
            assert_eq!(agent.exit_code, code);
        }
        // The agent said how it ended, and the shell adds its code.
        let end = LiveNews::Closed { exit_code: Some(1) };
        let (agent, _) = after(&[asked("x"), done(), closed(), end]);
        assert_eq!(agent.status, LiveStatus::Completed);
        assert_eq!(agent.exit_code, Some(1));
    }

    #[test]
    fn a_process_that_is_gone_leaves_a_stale_task() {
        let (busy, _) = after(&[LiveNews::Opened, asked("fix it")]);
        let now = start() + TimeDelta::hours(1);
        let last_sign = start() + TimeDelta::minutes(20);
        for (last_sign, duration) in [
            (Some(last_sign), Some(TimeDelta::minutes(19))),
            // It is not said to have worked until somebody looked.
            (None, None),
        ] {
            let mut agent = busy.clone();
            assert!(agent.lost(now, last_sign));
            assert_eq!(agent.status, LiveStatus::Stale);
            assert_eq!(agent.ended_at, Some(now));
            assert_eq!(agent.duration(now), duration);
        }

        // Not a task that was done before.
        let (mut agent, _) = after(&[LiveNews::Opened, asked("fix it"), done()]);
        assert!(agent.lost(now, None));
        assert_eq!(agent.status, LiveStatus::Completed);
        assert_eq!(agent.duration(now), Some(TimeDelta::minutes(1)));
        assert!(!agent.is_open());

        // The chat can go on in a new window.
        let (mut agent, _) = after(&[asked("fix it")]);
        agent.lost(now, None);
        let report = LiveReport::new("claude", "s1", LiveNews::Opened);
        agent.hear(&report);
        assert_eq!(agent.status, LiveStatus::Stopped);
        assert!(agent.is_open());
    }

    #[test]
    fn a_chat_that_another_program_opens_has_no_task_at_work() {
        // Its program crashed, and it was opened again before anybody looked.
        let by = |pid: u32, minutes: i64, news: LiveNews| LiveReport {
            at: start() + TimeDelta::minutes(minutes),
            process: Some(LiveProcess {
                pid,
                started: "1".into(),
            }),
            ..LiveReport::new("claude", "s1", news)
        };
        for last in [LiveNews::NeedsUser { what: None }, LiveNews::GoesOn] {
            let mut agent = LiveAgent::new(&by(1, 0, LiveNews::Opened));
            agent.hear(&by(1, 1, asked("fix it")));
            agent.hear(&by(1, 3, last));
            // The same one can say so late.
            agent.hear(&by(1, 3, LiveNews::Opened));
            assert!(agent.is_busy());

            agent.hear(&by(2, 60, LiveNews::Opened));
            assert!(agent.is_open() && !agent.is_busy());
            let now = start() + TimeDelta::minutes(63);
            assert_eq!(agent.state(now), "stopped 1h ago after 2m");
            assert_eq!(agent.process_label().as_deref(), Some("PID 2"));
            agent.hear(&by(2, 61, asked("and this")));
            assert_eq!(agent.state(now), "running for 2m");
        }
    }

    #[test]
    fn hooks_can_arrive_in_another_order() {
        // Codex runs its hooks in the background: the end of a short turn can be
        // there before its start.
        let news = |turn: &str, news: LiveNews| LiveReport {
            turn: Some(turn.to_owned()),
            ..LiveReport::new("codex", "s1", news)
        };
        let mut agent = LiveAgent::new(&LiveReport::new("codex", "s1", LiveNews::Opened));
        let first = LiveReport {
            at: Utc::now() - TimeDelta::minutes(9),
            ..news("t1", asked("fix it"))
        };
        agent.hear(&first);
        agent.hear(&news("t1", done()));
        for (turn, end, status) in [
            ("t2", done(), LiveStatus::Completed),
            ("t3", LiveNews::Stopped, LiveStatus::Stopped),
            ("t4", LiveNews::Failed { why: None }, LiveStatus::Failed),
        ] {
            agent.hear(&news(turn, end));
            assert_eq!(agent.status, status);
            assert_eq!(agent.duration(Utc::now()), None, "not since {turn} began");
            agent.hear(&news(turn, asked(turn)));
            assert_eq!(agent.status, status);
            assert_eq!(agent.duration(Utc::now()), Some(TimeDelta::zero()));
            assert_eq!(agent.task.as_deref(), Some(turn));
        }
        agent.hear(&news("t5", asked("next")));
        assert_eq!(agent.status, LiveStatus::Running);
        // So can the start of the next one, if its prompt was in a queue.
        for late in [LiveNews::Stopped, asked("t4")] {
            agent.hear(&news("t4", late));
            assert_eq!(agent.status, LiveStatus::Running);
            assert_eq!(agent.task.as_deref(), Some("next"));
        }
        // Something that came before the turn does not end it.
        agent.hear(&news("t5", LiveNews::Opened));
        assert_eq!(agent.status, LiveStatus::Running);
        agent.hear(&news("t5", done()));
        // An edit is faster than the prompt that asked for it.
        let edit = LiveNews::Edited {
            file: "a.rs".into(),
        };
        let (new, _) = after(&[LiveNews::Opened, edit.clone()]);
        assert_eq!(new.status, LiveStatus::Running);
        agent.hear(&news("t6", edit));
        agent.hear(&news("t6", asked("more")));
        assert_eq!(agent.status, LiveStatus::Running);
        // What is heard later but happened before does not turn back the time.
        let heard = agent.updated_at;
        let mut late = news("t6", LiveNews::GoesOn);
        late.at = heard - TimeDelta::seconds(3);
        agent.hear(&late);
        assert_eq!(agent.updated_at, heard);
        // The chat ends in any turn.
        agent.hear(&news("t5", closed()));
        assert!(!agent.is_open());
    }

    #[test]
    fn a_task_that_is_said_again_and_again_starts_once() {
        let works = |task: &str| LiveNews::Works {
            task: Some(task.to_owned()),
        };
        let one = start() + TimeDelta::minutes(1);
        let (agent, _) = after(&[LiveNews::Opened, works("fix it"), works("fix it")]);
        assert_eq!(agent.status, LiveStatus::Running);
        assert_eq!(agent.task_started_at, Some(one));
        // Another one is new, and the same one is after the end.
        for news in [works("and this"), done()] {
            let again = works(if news == done() { "fix it" } else { "and this" });
            let (agent, _) = after(&[LiveNews::Opened, works("fix it"), news, again]);
            assert_eq!(agent.status, LiveStatus::Running);
            assert!(agent.task_started_at > Some(one));
        }
        // Where the task is not kept, it only says that the agent works.
        let hidden = LiveNews::Works { task: None };
        let ask = LiveNews::NeedsUser { what: None };
        let (agent, _) = after(&[hidden.clone(), hidden.clone(), ask, hidden]);
        assert_eq!(agent.status, LiveStatus::Running);
        assert_eq!(agent.task_started_at, Some(start()));
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        start() + TimeDelta::seconds(seconds)
    }

    fn works(since: Option<i64>) -> OwnWord {
        let (doing, since) = (Doing::Works, since.map(at));
        OwnWord { doing, since }
    }

    fn waits(since: i64) -> OwnWord {
        let what = Some("may it?".to_owned());
        let (doing, since) = (Doing::Waits { what }, Some(at(since)));
        OwnWord { doing, since }
    }

    fn rests(since: i64, in_background: bool) -> OwnWord {
        let (doing, since) = (Doing::Rests { in_background }, Some(at(since)));
        OwnWord { doing, since }
    }

    /// The agent after its own program has said so, as somebody reads it at this
    /// second.
    fn told(agent: &LiveAgent, word: &OwnWord, second: i64) -> LiveAgent {
        let mut agent = agent.clone();
        agent.agree_with(word, at(second), false);
        agent
    }

    #[test]
    fn an_answer_that_no_hook_tells_of_is_in_its_own_word() {
        let ask = LiveNews::NeedsUser { what: None };
        let (asking, _) = after(&[asked("fix it"), ask]);
        for (word, second, status) in [
            (works(Some(61)), 62, LiveStatus::Running),
            // It worked until it asked, and that can still be written there.
            (works(Some(0)), 61, LiveStatus::Waiting),
            (works(Some(0)), 63, LiveStatus::Running),
            (works(None), 61, LiveStatus::Waiting),
            (works(None), 63, LiveStatus::Running),
            (waits(60), 90, LiveStatus::Waiting),
        ] {
            let agent = told(&asking, &word, second);
            assert_eq!(agent.status, status, "{word:?} {second}");
            assert_eq!(agent.task_started_at, Some(start()));
        }
        // It can also ask before its hook has said so.
        let (at_work, _) = after(&[asked("fix it")]);
        let agent = told(&at_work, &waits(30), 31);
        assert_eq!(agent.state(at(40)), "waiting for the user for 10s");
        assert_eq!(agent.detail.as_deref(), Some("may it?"));
        assert_eq!(told(&agent, &waits(30), 50), agent, "it is no news");
        for (heard, what) in [
            (Some("may it? It wants to delete a file."), None),
            (Some("something else"), Some("may it?")),
            (None, Some("may it?")),
        ] {
            let ask = LiveNews::NeedsUser {
                what: heard.map(str::to_owned),
            };
            let (asking, _) = after(&[asked("fix it"), ask]);
            let agent = told(&asking, &waits(60), 60);
            assert_eq!(agent.detail.as_deref(), what.or(heard));
        }
        // Without a task, there is nothing to go on with.
        let (idle, _) = after(&[LiveNews::Opened]);
        for word in [waits(30), works(Some(30)), rests(30, false)] {
            assert_eq!(told(&idle, &word, 60), idle);
        }
    }

    #[test]
    fn a_user_can_stop_it_without_a_hook() {
        let (at_work, _) = after(&[LiveNews::Opened, asked("fix it")]);
        let agent = told(&at_work, &rests(90, false), 100);
        assert_eq!(agent.status, LiveStatus::Stopped);
        assert_eq!(agent.duration(at(100)), Some(TimeDelta::seconds(30)));
        assert_eq!(told(&agent, &rests(90, false), 120), agent);

        for (word, second) in [
            // The hook for the end of the task can still come.
            (rests(90, false), 91),
            // It rested before the task, and does not know of it yet.
            (rests(30, false), 100),
            (works(Some(59)), 100),
        ] {
            assert_eq!(told(&at_work, &word, second), at_work, "{word:?}");
        }

        // The hook for the next prompt came first: it was in the queue.
        let agent = told(&agent, &works(Some(90)), 100);
        assert_eq!(agent.status, LiveStatus::Running);
        assert_eq!(agent.duration(at(100)), Some(TimeDelta::seconds(40)));
    }

    #[test]
    fn what_goes_on_in_the_background_is_not_done() {
        let note = "1 task still runs in the background";
        let finished = LiveNews::Finished {
            note: Some(note.into()),
        };
        let (ended, _) = after(&[asked("fix it"), finished]);
        // It is still at work, or has only not written down yet that it is not.
        assert_eq!(told(&ended, &works(Some(0)), 61), ended);
        let agent = told(&ended, &works(Some(0)), 70);
        assert_eq!(agent.state(at(70)), "running for 1m 10s");
        assert_eq!(agent.detail.as_deref(), Some(note));
        // Then nobody has stopped it.
        for (in_background, note) in [(false, None), (true, Some(IN_BACKGROUND))] {
            let agent = told(&agent, &rests(80, in_background), 90);
            assert_eq!(agent.state(at(90)), "completed 10s ago after 1m 20s");
            assert_eq!(agent.detail.as_deref(), note);
        }
        // A command of the user is no part of the task.
        assert_eq!(told(&ended, &works(Some(75)), 90), ended);

        // The note goes with what it was about.
        assert_eq!(told(&ended, &rests(60, true), 90), ended);
        let agent = told(&ended, &rests(80, false), 90);
        assert_eq!(
            (agent.status, &agent.detail),
            (LiveStatus::Completed, &None)
        );
        assert_eq!(agent.task_ended_at, ended.task_ended_at);
        let mut left = ended.clone();
        left.hear(&LiveReport::new("claude", "s1", closed()));
        let mut lost = ended;
        assert!(lost.lost(at(90), None));
        for agent in [left, lost] {
            assert_eq!((agent.status, agent.detail), (LiveStatus::Completed, None));
        }
    }

    #[test]
    fn a_program_that_is_gone_does_not_work_any_more() {
        let (ended, _) = after(&[asked("fix it"), done()]);
        let (at_work, _) = after(&[asked("fix it")]);
        for (agent, word, status) in [
            // It was killed before it could write that it was done.
            (&ended, works(None), LiveStatus::Completed),
            (&at_work, waits(60), LiveStatus::Running),
            // No hook comes any more.
            (&at_work, rests(60, false), LiveStatus::Stopped),
        ] {
            let mut agent = agent.clone();
            agent.agree_with(&word, at(61), true);
            assert_eq!(agent.status, status, "{word:?}");
        }
    }

    #[test]
    fn a_task_goes_on_as_long_as_its_subagents_do() {
        let left = LiveNews::LeftToOthers {
            who: "1 subagent still works".into(),
        };
        let woken = LiveNews::Asked { task: None };
        let news = [asked("fix it"), left, woken, done()];
        let (agent, _) = after(&news[..2]);
        assert!(agent.is_busy());
        assert_eq!(agent.detail.as_deref(), Some("1 subagent still works"));
        // Then the agent takes in what they say.
        let (agent, _) = after(&news[..3]);
        assert_eq!((agent.status, agent.detail), (LiveStatus::Running, None));
        let (agent, _) = after(&news);
        assert_eq!(agent.status, LiveStatus::Completed);
        assert_eq!(agent.duration(at(0)), Some(TimeDelta::minutes(3)));
        // One that the user has stopped is not at work again.
        let (agent, _) = after(&[asked("fix it"), LiveNews::Stopped, news[1].clone()]);
        assert_eq!(agent.status, LiveStatus::Stopped);
    }

    #[test]
    fn an_edit_for_an_older_turn_counts() {
        let edit = LiveNews::Edited {
            file: "cart.rs".into(),
        };
        let news = [("a", asked("one")), ("b", asked("two")), ("a", edit)];
        let mut agent = LiveAgent::new(&LiveReport::new("claude", "s1", LiveNews::Opened));
        for (turn, news) in news {
            agent.hear(&LiveReport {
                turn: Some(turn.into()),
                ..LiveReport::new("claude", "s1", news)
            });
        }
        assert_eq!(agent.files, ["cart.rs"]);
        assert_eq!(agent.task.as_deref(), Some("two"));
    }

    #[test]
    fn the_last_files_are_kept() {
        let edits: Vec<LiveNews> = (0..25)
            .map(|n| LiveNews::Edited {
                file: format!("{n}.rs"),
            })
            .collect();
        let mut news = vec![asked("fix it")];
        news.extend(edits);
        news.push(LiveNews::Edited {
            file: "10.rs".into(),
        });
        let (agent, _) = after(&news);
        assert_eq!(agent.files.len(), MAX_LIVE_FILES);
        assert_eq!(agent.files.last().map(String::as_str), Some("10.rs"));
        assert_eq!(agent.files.iter().filter(|f| *f == "10.rs").count(), 1);
    }

    #[test]
    fn every_status_can_be_read_back() {
        for status in LiveStatus::ALL {
            assert_eq!(LiveStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(LiveStatus::parse("ghost"), None);
    }
}
