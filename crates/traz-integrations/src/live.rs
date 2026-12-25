//! What the coding agents on this computer are doing (see [`traz_core::live`]).
//!
//! Their hooks say most of it. The rest comes from the programs that run, from
//! the files that the agents keep their chats in, and from what some write down
//! about themselves. So an agent that crashed, or was stopped without a hook,
//! does not stay busy, and one that got its answer does not wait any more.

use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;
use traz_core::live::MAX_LIVE_TASK;
use traz_core::redact::{add_own_patterns, sanitize_text};
use traz_core::{Doing, LiveAgent, LiveNews, LiveProcess, LiveReport, LiveStatus, TrazConfig};
use traz_db::LiveStore;

use crate::boot::shortened;
use crate::hooks::{
    end_of_file, first_line, is_automatic, last_stopped, prompt_title, relative_in_repo,
    split_pasted,
};
use crate::process::{self, Life, Process};
use crate::setup::Tool;

mod own_word;

/// The hooks with which traz records what Claude Code does. Every other one is
/// there only for the live agents, and needs no memory to be opened.
const RECORDING: [&str; 5] = [
    "context",
    "session-init",
    "file-edit",
    "observation",
    "summarize",
];

/// Whether the hook `event` is there only to say what an agent is doing.
pub fn is_only_live(event: &str) -> bool {
    !RECORDING.contains(&event)
}

/// What the tool wants to read from a hook that is there only for the live
/// agents. Most take no answer as one, and Kiro would show any to its agent.
pub fn answer(platform: &str, event: &str) -> &'static str {
    match (Tool::from_id(platform), event) {
        (Some(Tool::Cursor), "beforeSubmitPrompt") => r#"{"continue":true}"#,
        // Any other word than "continue" lets the agent stop.
        (Some(Tool::Antigravity), "Stop") => r#"{"decision":"stop"}"#,
        (Some(Tool::Cursor | Tool::Antigravity | Tool::GeminiCli), _) => "{}",
        _ => "",
    }
}

/// The name of an agent, as people know it.
pub fn agent_name(agent: &str) -> &str {
    match Tool::from_id(agent) {
        Some(tool) => tool.name(),
        None => agent,
    }
}

/// What a hook can see besides its input.
struct Around {
    /// The programs that it was started by, the nearest first.
    ancestors: Vec<Process>,
    /// The folder that it runs in.
    dir: PathBuf,
    /// Which command of a shell the agent was started by.
    run: Option<String>,
    /// Where Kiro puts the prompt.
    prompt: Option<String>,
    /// Finds the settings of a folder.
    config: fn(&Path) -> TrazConfig,
}

impl Around {
    fn now() -> Self {
        let variable = |name| env::var(name).ok().filter(|value| !value.trim().is_empty());
        Self {
            ancestors: process::ancestors(),
            dir: env::current_dir().unwrap_or_default(),
            run: variable("TRAZ_RUN"),
            prompt: variable("USER_PROMPT"),
            config: TrazConfig::of_folder,
        }
    }
}

/// The hook of an agent, and what it had to say.
#[derive(Debug)]
pub struct Heard {
    /// The file of the [`LiveStore`] that it belongs in.
    store: PathBuf,
    agent: String,
    session: String,
    project: Option<String>,
    reports: Vec<LiveReport>,
}

/// Take in what the hook `event` of an agent was called with. `None` if it is not
/// kept what agents do there.
pub async fn hear(platform: &str, event: &str, input: &str) -> Result<Option<Heard>> {
    let input = serde_json::from_str(input).unwrap_or(Value::Null);
    let Some(heard) = heard(platform, event, &input, &Around::now()) else {
        return Ok(None);
    };
    heard.keep().await?;
    Ok(Some(heard))
}

impl Heard {
    async fn keep(&self) -> Result<()> {
        if self.reports.is_empty() {
            return Ok(());
        }
        let store = LiveStore::open(&self.store).await?;
        for report in &self.reports {
            if matches!(report.news, LiveNews::Closed { .. }) {
                let mut agent = store.find(&report.agent, &report.session).await?;
                let is_idle = |agent: &LiveAgent| agent.status == LiveStatus::Idle;
                if agent.as_ref().is_none_or(is_idle)
                    && let Some(asked) = unheard_task(report)
                {
                    agent = store.report(&asked).await?;
                }
                // Codex has no hook for a task that failed, but it says so in the
                // chat.
                if let Some(end) = agent.as_ref().and_then(outcome) {
                    store.report(&end).await?;
                }
            }
            store.report(report).await?;
        }
        Ok(())
    }

    /// What this agent should know about the others that work in the same project,
    /// in words for its context. `None` if nobody does.
    pub async fn others_at_work(&self) -> Result<Option<String>> {
        /// Most of them that are named.
        const NAMED: usize = 5;
        let Some(project) = self.project.as_ref().filter(|_| self.store.exists()) else {
            return Ok(None);
        };
        let mut others = agents(&LiveStore::open(&self.store).await?).await?;
        others.retain(|agent| {
            let is_me = agent.agent == self.agent && agent.session == self.session;
            agent.is_busy() && agent.project.as_ref() == Some(project) && !is_me
        });
        if others.is_empty() {
            return Ok(None);
        }
        let now = Utc::now();
        let mut text = "--- OTHER AGENTS AT WORK IN THIS PROJECT ---\n".to_owned();
        for agent in others.iter().take(NAMED) {
            text.push_str(&format!("- {}\n", describe(agent, now)));
        }
        if others.len() > NAMED {
            text.push_str(&format!("- and {} more\n", others.len() - NAMED));
        }
        text.push_str(
            "They can change the same files as you, and their tasks are not yours. `traz_active` \
             shows what they do now.\n\n",
        );
        Ok(Some(text))
    }
}

/// An agent in one line for other agents, with what helps them to keep out of its
/// way: what it does, since when, where, and the files it changed.
pub fn describe(agent: &LiveAgent, now: DateTime<Utc>) -> String {
    /// Most files that are named, the latest first.
    const NAMED: usize = 5;
    let mut text = format!("{}: {}", agent_name(&agent.agent), agent.state(now));
    if let Some(task) = &agent.task {
        text.push_str(&format!(", \"{task}\""));
    }
    if let Some(detail) = &agent.detail {
        text.push_str(&format!(" ({detail})"));
    }
    if let Some(branch) = &agent.branch {
        text.push_str(&format!(", branch {branch}"));
    }
    if let Some(process) = agent.process_label() {
        text.push_str(&format!(", {process}"));
    }
    if !agent.files.is_empty() {
        let files: Vec<_> = agent.files.iter().rev().take(NAMED).cloned().collect();
        text.push_str(&format!(", changed {}", files.join(", ")));
        if agent.files.len() > NAMED {
            text.push_str(&format!(" and {} more", agent.files.len() - NAMED));
        }
    }
    text
}

/// The agents at work in a project besides the one that asks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Others {
    /// Each in one line.
    pub lines: Vec<String>,
    /// Whether the one that asks may be among them: a program with several chats
    /// cannot tell which of them it is.
    pub maybe_me: bool,
}

/// The agents at work in `project`, for a program that one of them may have
/// started. `ancestors` are the programs it was started by, the nearest first.
pub fn others_among(
    agents: &[LiveAgent],
    project: &str,
    ancestors: &[Process],
    now: DateTime<Utc>,
) -> Others {
    /// How much of a task is shown. The files say more to the others.
    const TASK: usize = 60;
    let is_here = |agent: &&LiveAgent| agent.is_busy() && agent.project.as_deref() == Some(project);
    let here: Vec<&LiveAgent> = agents.iter().filter(is_here).collect();
    // An agent can have been started by another one, so the nearest counts.
    let started_by = |program: &Process| -> Vec<&LiveAgent> {
        let program = std::slice::from_ref(program);
        let mine = here.iter().filter(|agent| is_mine(agent, program));
        mine.copied().collect()
    };
    let mut mine = ancestors.iter().map(started_by);
    let mine = mine.find(|mine| !mine.is_empty()).unwrap_or_default();
    let me = match mine.as_slice() {
        [me] => Some(*me),
        _ => None,
    };
    let is_other = |agent: &&&LiveAgent| me.is_none_or(|me| !std::ptr::eq(me, **agent));
    let others = here.iter().filter(is_other);
    let line = |agent: &&LiveAgent| {
        let mut agent = LiveAgent::clone(agent);
        agent.task = agent.task.map(|task| shortened(&task, TASK));
        agent.detail = None;
        describe(&agent, now)
    };
    Others {
        lines: others.map(line).collect(),
        maybe_me: mine.len() > 1,
    }
}

/// Who a hook is from, and its news. `None` if it is not kept what agents do
/// there.
fn heard(platform: &str, event: &str, input: &Value, around: &Around) -> Option<Heard> {
    let process = agent_process(&around.ancestors);
    let agent = agent_of(platform, input, process);
    // In Antigravity, a subagent has a chat of its own.
    let session = text(input, &["session_id", "sessionId", "rootConversationId"])
        .or_else(|| text(input, &["conversation_id", "conversationId"]))
        .map(str::to_owned)
        .or_else(|| Some(format!("p{}:{}", process?.pid, process?.started)))?;

    let dir = folder_in(input, &around.dir);
    let place = Place::of(dir.as_deref(), around.config)?;
    let news = news_in(event, input, around.prompt.as_deref())
        .into_iter()
        .filter_map(|news| place.fits(news));
    let transcript = text(input, &["transcript_path"]).or_else(|| {
        // Here, the one of a subagent is its own.
        text(input, &["transcriptPath"]).filter(|_| !is_in_subagent(input))
    });
    let reports = news.map(|news| LiveReport {
        turn: text(
            input,
            &["turn_id", "generation_id", "prompt_id", "promptId"],
        )
        .map(str::to_owned),
        process: process.cloned().map(LiveProcess::from),
        transcript: transcript.map(str::to_owned),
        run: around.run.clone(),
        ..place.put_in(LiveReport::new(&agent, &session, news))
    });
    Some(Heard {
        reports: reports.collect(),
        project: written(&place.project),
        store: place.store,
        agent,
        session,
    })
}

fn written(path: &Option<PathBuf>) -> Option<String> {
    path.as_ref().map(|path| path.display().to_string())
}

/// Where an agent works.
pub(crate) struct Place {
    /// The file of the [`LiveStore`] that the news from there belong in.
    pub(crate) store: PathBuf,
    /// `None` for an agent that has no folder open.
    workspace: Option<PathBuf>,
    /// The project with a memory that the folder is in. Elsewhere, nobody asked
    /// traz to remember what is done.
    project: Option<PathBuf>,
    /// The repository that the folder is in.
    root: Option<PathBuf>,
    branch: Option<String>,
}

impl Place {
    /// `None` if it is not kept what agents do there. `config` finds the settings
    /// of a folder. What these call a secret is hidden from then on, so call this
    /// before any words are looked at.
    pub(crate) fn of(dir: Option<&Path>, config: fn(&Path) -> TrazConfig) -> Option<Self> {
        let workspace = dir.map(full_path);
        let dir = workspace.as_deref().unwrap_or(Path::new(""));
        let repository = repository_of(dir);
        let config = match repository.as_ref().and_then(|(_, git)| main_worktree(git)) {
            Some(main) => of_worktree(config(dir), dir, || config(&main)),
            None => config(dir),
        };
        let store = config.live_store()?;
        if !config.secret_patterns.is_empty() {
            add_own_patterns(&config.secret_patterns);
        }
        let root = repository.as_ref().map(|(root, _)| root.clone());
        let project = config
            .project_of(root.as_deref().unwrap_or(dir))
            .filter(|_| workspace.is_some())
            .map(|project| full_path(&project));
        let branch = repository
            .filter(|_| project.is_some())
            .and_then(|(root, git)| branch_in(&root, &git));
        Some(Self {
            store,
            workspace,
            project,
            root,
            branch,
        })
    }

    /// The news as they are kept there. `None` if they are not.
    pub(crate) fn fits(&self, news: LiveNews) -> Option<LiveNews> {
        match &self.project {
            Some(project) => with_short_file(news, self.root.as_ref().or(Some(project))),
            None => without_words(news),
        }
    }

    /// The report of an agent that works there.
    pub(crate) fn put_in(&self, report: LiveReport) -> LiveReport {
        LiveReport {
            workspace: written(&self.workspace),
            project: written(&self.project),
            branch: self.branch.clone(),
            ..report
        }
    }
}

/// The first of these fields that has text in it.
fn text<'a>(input: &'a Value, names: &[&str]) -> Option<&'a str> {
    let texts = names.iter().filter_map(|name| input[*name].as_str());
    texts.map(str::trim).find(|text| !text.is_empty())
}

/// Programs that only start others.
pub(crate) const LAUNCHERS: [&str; 20] = [
    "sh",
    "bash",
    "zsh",
    "dash",
    "ash",
    "fish",
    "ksh",
    "tcsh",
    "csh",
    "busybox",
    "cmd",
    "powershell",
    "pwsh",
    "conhost",
    "openconsole",
    "winpty",
    "env",
    "sudo",
    "timeout",
    "traz",
];

/// Who takes the programs over whose parent has ended.
const ORPHANAGES: [&str; 7] = [
    "init",
    "systemd",
    "launchd",
    "tini",
    "dumb-init",
    "docker-init",
    // Of WSL, like `init(Ubuntu)` and `Relay(123)`.
    "sessionleader",
];

/// Whether `process` can have taken over a hook whose agent has ended.
fn is_orphanage(process: &Process) -> bool {
    let name = process.name.as_str();
    // In a container, the first program is anything, such as `sleep`. An agent can
    // be the first one, too.
    (process.pid == 1 && !crate::shell::is_agent(name))
        || ORPHANAGES.contains(&name)
        || name.starts_with("init(")
        || name.starts_with("relay(")
}

/// The program of the agent, among those that a hook was started by.
fn agent_process(ancestors: &[Process]) -> Option<&Process> {
    let is_launcher = |process: &&Process| LAUNCHERS.contains(&process.name.as_str());
    ancestors
        .iter()
        .find(|process| !is_launcher(process))
        // A hook in the background can still run when the agent has ended.
        .filter(|process| !is_orphanage(process))
}

/// Whether a hook is from Grok Build in a terminal. It has other hooks than the app,
/// and is the only one that sends the root of its workspace by this name.
pub(crate) fn is_grok_in_terminal(input: &Value) -> bool {
    !input["workspaceRoot"].is_null()
}

/// How the ID of a prompt starts that Grok Build gives itself in a terminal: when
/// something in the background is done, for a goal or a plan, and when it is time to
/// repeat a prompt.
const OWN_PROMPTS: [&str; 8] = [
    "task-completed-",
    "subagent-completed-",
    "workflow-completed-",
    "notifications-",
    "goal-summary-",
    "goal-classifier-nudge-",
    "scheduler-fired-",
    "plan-resume-",
];

/// Whether Grok Build goes on by itself with the prompt that a hook was called for.
/// The words alone do not tell.
pub(crate) fn is_own_prompt_of_grok(input: &Value) -> bool {
    let id = text(input, &["promptId"]).filter(|_| is_grok_in_terminal(input));
    id.is_some_and(|id| OWN_PROMPTS.iter().any(|start| id.starts_with(start)))
}

/// Whether Grok Build did not change the file that a hook in a terminal is about,
/// say because the text to replace is not there. It runs the hook all the same.
pub(crate) fn has_grok_changed_nothing(input: &Value) -> bool {
    // A long result is only a text, but one that says what is wrong is short.
    let result = &input["toolResult"];
    is_grok_in_terminal(input)
        && result["type"] == "SearchReplace"
        && result["EditsApplied"].is_null()
}

/// Which tool has run a hook of Claude Code with `input`: Grok Build and Copilot do
/// that as well.
pub(crate) fn runs_hook_of_claude(input: &Value) -> Tool {
    if is_grok_in_terminal(input) || !input["cursor_version"].is_null() {
        return Tool::Cursor;
    }
    // Claude Code does not send the time.
    match input["timestamp"].is_null() {
        true => Tool::ClaudeCode,
        false => Tool::Copilot,
    }
}

/// Whose hook it is. In a hook of Claude Code, the name in the command is not
/// enough.
fn agent_of(platform: &str, input: &Value, process: Option<&Process>) -> String {
    let tool = Tool::from_id(platform);
    let tool = match tool {
        Some(Tool::ClaudeCode) => Some(match runs_hook_of_claude(input) {
            Tool::ClaudeCode if process.is_some_and(|process| process.name == "copilot") => {
                Tool::Copilot
            }
            tool => tool,
        }),
        tool => tool,
    };
    match tool {
        Some(tool) => tool.id().to_owned(),
        None => platform.to_owned(),
    }
}

/// The folder that the agent works in.
fn folder_in(input: &Value, dir: &Path) -> Option<PathBuf> {
    if let Some(dir) = text(input, &["cwd"]) {
        return Some(PathBuf::from(dir));
    }
    for roots in ["workspace_roots", "workspacePaths"] {
        if let Some(roots) = input[roots].as_array() {
            // Grok Build has no folder open if it is empty, and runs its hooks in its
            // own. On Windows it writes "/c:/work".
            let root = roots.first()?.as_str()?;
            let drive = root.strip_prefix('/').filter(|root| {
                cfg!(windows) && root.as_bytes().get(1) == Some(&b':') && root.len() > 2
            });
            return Some(PathBuf::from(drive.unwrap_or(root)));
        }
    }
    Some(dir.to_path_buf())
}

/// Whether a hook was called by a subagent.
fn is_in_subagent(input: &Value) -> bool {
    let root = text(input, &["rootConversationId"]);
    text(input, &["agent_id", "agentId"]).is_some()
        || root.is_some_and(|root| text(input, &["conversationId"]) != Some(root))
}

/// The news in what a hook was called with. `prompt` is where Kiro puts the
/// prompt.
fn news_in(event: &str, input: &Value, prompt: Option<&str>) -> Vec<LiveNews> {
    // In a terminal, a subagent of Grok Build has a chat of its own, and does not
    // say to which one it belongs.
    if text(input, &["subagentType"]).is_some() {
        return vec![];
    }
    let in_terminal = is_grok_in_terminal(input);
    let news = match event.to_ascii_lowercase().as_str() {
        // There it also runs the hooks of the app and of Claude Code. It takes the
        // first of these for one after every tool, and after a question it does not
        // say when the user has answered.
        "afterfileedit" | "notification" if in_terminal => return vec![],
        "posttooluse" | "file-edit" if has_grok_changed_nothing(input) => return vec![],
        // It runs this one, too, when the chat is closed.
        "stop" | "summarize"
            if in_terminal && text(input, &["reason"]).is_some_and(|why| why != "end_turn") =>
        {
            return vec![];
        }
        // A long chat that is shortened goes on.
        "context" | "sessionstart" if text(input, &["source"]) == Some("compact") => return vec![],
        "context" | "sessionstart" => LiveNews::Opened,
        "session-init"
        | "userpromptsubmit"
        | "userpromptsubmitted"
        | "beforesubmitprompt"
        | "beforeagent" => LiveNews::Asked {
            task: text(input, &["prompt"])
                .or(prompt)
                .filter(|_| !is_own_prompt_of_grok(input))
                .and_then(task_in),
        },
        "preinvocation" => LiveNews::Works {
            task: text(input, &["lastUserInput"]).and_then(task_in),
        },
        "file-edit" | "afterfileedit" => {
            let of_tool = &input["tool_input"];
            let file = text(of_tool, &["file_path", "notebook_path"])
                .or_else(|| text(input, &["file_path", "file"]));
            return Vec::from_iter(file.map(|file| LiveNews::Edited {
                file: file.to_owned(),
            }));
        }
        // Here it is only for the tools that change a file.
        "posttooluse" if in_terminal => {
            let file = text(&input["tool_input"], &["file_path"]);
            return Vec::from_iter(file.map(|file| LiveNews::Edited {
                file: file.to_owned(),
            }));
        }
        // Antigravity says it after every tool.
        "posttooluse" => {
            let call = &input["toolCall"];
            let has_worked = text(input, &["error"]).is_none();
            let is_edit = matches!(text(call, &["name"]), Some("write_file" | "edit_file"));
            let file = text(&call["args"], &["Path"]).filter(|_| is_edit && has_worked);
            return Vec::from_iter(file.map(|file| LiveNews::Edited {
                file: file.to_owned(),
            }));
        }
        "permissionrequest" | "notification" => return Vec::from_iter(question_in(input)),
        "permissionreplied" => LiveNews::GoesOn,
        "summarize" | "stop" | "agentstop" | "afteragent" => end_in(input),
        "stopfailure" => LiveNews::Failed {
            why: reason_in(input),
        },
        "stopcancelled" => match text(input, &["reason"]) {
            Some("max_turns") => LiveNews::Failed {
                why: Some(LIMIT.to_owned()),
            },
            Some("no_progress") => LiveNews::Failed {
                why: Some("it made no progress".to_owned()),
            },
            _ => LiveNews::Stopped,
        },
        // Copilot tries again by itself after the others.
        "erroroccurred" if input["recoverable"] != Value::Bool(false) => return vec![],
        "erroroccurred" => LiveNews::Failed {
            why: reason_in(input),
        },
        "interrupt" => LiveNews::Stopped,
        "sessionend" => {
            let closed = LiveNews::Closed { exit_code: None };
            // Without a person in front of it, Grok Build and Copilot have no other
            // hook for the end of the task.
            return match text(input, &["reason"]) {
                Some("completed" | "complete") => vec![end_in(&Value::Null), closed],
                Some("error" | "timeout") => {
                    let why = reason_in(input);
                    vec![LiveNews::Failed { why }, closed]
                }
                _ => vec![closed],
            };
        }
        _ => return vec![],
    };
    // What starts and ends in a subagent is only a part of the task.
    if is_in_subagent(input) {
        return vec![];
    }
    vec![news]
}

/// What the user asked, in one line and without secrets. `None` if the agent
/// went on by itself.
fn task_in(prompt: &str) -> Option<String> {
    if is_automatic(prompt) {
        return None;
    }
    let (own, pasted) = split_pasted(prompt);
    Some(prompt_title(&own, &pasted)).filter(|task| !task.is_empty())
}

/// The first line of something that an agent said, without secrets.
fn line_of(text: &str) -> Option<String> {
    let line = first_line(&sanitize_text(text), MAX_LIVE_TASK);
    Some(line).filter(|line| !line.is_empty())
}

/// The kinds of notifications that ask the user something. Others say that the
/// agent is done, or that nobody has typed anything for a while.
pub(crate) const QUESTIONS: [&str; 4] = [
    "permission_prompt",
    "elicitation_dialog",
    "elicitation_url_dialog",
    "agent_needs_input",
];

/// What the agent asks the user, if this is why the hook was called.
fn question_in(input: &Value) -> Option<LiveNews> {
    let Some(message) = text(input, &["message"]) else {
        // The hook for permissions has no words for it, but the command.
        let command = text(&input["tool_input"], &["command"]).and_then(line_of);
        let tool = text(input, &["tool_name"]).and_then(line_of);
        let what = command
            .map(|command| format!("may it run `{command}`?"))
            .or_else(|| tool.map(|tool| format!("may it use {tool}?")));
        return Some(LiveNews::NeedsUser { what });
    };
    let is_question = match text(input, &["notification_type"]) {
        Some(kind) => QUESTIONS.contains(&kind) || kind == "ToolPermission",
        // Claude Code did not always say what kind it is.
        None => message.to_lowercase().contains("permission"),
    };
    is_question.then(|| LiveNews::NeedsUser {
        what: line_of(message),
    })
}

/// Why a task failed that was not done when a limit was reached.
const LIMIT: &str = "it reached a limit before the task was done";

/// How a task ended, by the hook that runs whenever the agent stops.
fn end_in(input: &Value) -> LiveNews {
    match text(input, &["status", "terminationReason"]) {
        Some("aborted" | "USER_CANCELED") => LiveNews::Stopped,
        Some("error" | "ERROR") => LiveNews::Failed {
            why: reason_in(input),
        },
        Some(limit) if limit.starts_with("MAX_") => LiveNews::Failed {
            why: Some(LIMIT.to_owned()),
        },
        _ => {
            let is_running = |task: &&Value| {
                let status = text(task, &["status"]);
                status.is_none_or(|status| matches!(status, "running" | "pending"))
            };
            let is_subagent = |task: &&Value| text(task, &["type"]) == Some("subagent");
            let tasks = ["background_tasks", "backgroundTasks"].map(|name| input[name].as_array());
            let tasks = tasks.into_iter().flatten().flatten();
            let tasks: Vec<_> = tasks.filter(is_running).collect();
            // The agent goes on by itself as soon as they are done.
            match tasks.iter().copied().filter(is_subagent).count() {
                0 => {}
                1 => {
                    let who = "1 subagent still works".to_owned();
                    return LiveNews::LeftToOthers { who };
                }
                n => {
                    let who = format!("{n} subagents still work");
                    return LiveNews::LeftToOthers { who };
                }
            }
            let note = match tasks.len() {
                0 if input["fullyIdle"] == Value::Bool(false) => {
                    "still busy in the background".into()
                }
                0 => return LiveNews::Finished { note: None },
                1 => "1 task still runs in the background".to_owned(),
                n => format!("{n} tasks still run in the background"),
            };
            LiveNews::Finished { note: Some(note) }
        }
    }
}

/// Why a task failed.
fn reason_in(input: &Value) -> Option<String> {
    let error = &input["error"];
    let why = text(error, &["message"])
        .or_else(|| text(input, &["error_message", "last_assistant_message"]))
        .or_else(|| text(input, &["error_details", "errorDetails", "error"]))?;
    // Codex passes on what the server answered.
    let answer: Option<Value> = serde_json::from_str(why).ok();
    let inner = answer.as_ref().and_then(|answer| {
        text(&answer["error"], &["message"]).or_else(|| text(answer, &["message"]))
    });
    line_of(inner.unwrap_or(why))
}

/// The news with the path that a changed file has in the repository at `root`.
/// `None` if the file is somewhere else, such as an agent's own plan.
fn with_short_file(news: LiveNews, root: Option<&PathBuf>) -> Option<LiveNews> {
    let LiveNews::Edited { file } = news else {
        return Some(news);
    };
    let root = root.map(|root| root.to_string_lossy().replace('\\', "/"));
    let file = relative_in_repo(&file, root.as_deref());
    let is_outside = Path::new(&file).is_absolute() || file.starts_with('/');
    (!is_outside).then(|| LiveNews::Edited {
        file: sanitize_text(&file).into_owned(),
    })
}

/// The news without what the task is.
fn without_words(news: LiveNews) -> Option<LiveNews> {
    Some(match news {
        LiveNews::Edited { .. } => return None,
        LiveNews::Asked { .. } => LiveNews::Asked { task: None },
        LiveNews::Works { .. } => LiveNews::Works { task: None },
        LiveNews::NeedsUser { .. } => LiveNews::NeedsUser { what: None },
        LiveNews::Finished { .. } => LiveNews::Finished { note: None },
        LiveNews::Failed { .. } => LiveNews::Failed { why: None },
        news => news,
    })
}

/// `path` as the system writes it, so that a folder is always the same text.
fn full_path(path: &Path) -> PathBuf {
    let Ok(full) = fs::canonicalize(path) else {
        return path.to_path_buf();
    };
    // Windows puts something in front that nobody else writes.
    let text = full.to_str().unwrap_or_default();
    match (text.strip_prefix(r"\\?\UNC\"), text.strip_prefix(r"\\?\")) {
        (Some(share), _) => PathBuf::from(format!(r"\\{share}")),
        (None, Some(path)) => PathBuf::from(path),
        (None, None) => full,
    }
}

/// The repository that `dir` is in, and the folder that git keeps it in. Without
/// running git, because the agents wait for it.
pub(crate) fn repository_of(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    dir.ancestors().find_map(|root| {
        let git = root.join(".git");
        if git.is_dir() {
            return Some((root.to_path_buf(), git));
        }
        // Another worktree of a repository has a file that says where it is.
        let file = fs::read_to_string(&git).ok()?;
        let folder = file.strip_prefix("gitdir:")?.trim();
        Some((root.to_path_buf(), root.join(folder)))
    })
}

/// The folder of the first worktree of a repository, for another one, which git
/// keeps in the folder `git`.
fn main_worktree(git: &Path) -> Option<PathBuf> {
    // Submodules do not have this file.
    let common = fs::read_to_string(git.join("commondir")).ok()?;
    let common = full_path(&git.join(common.trim()));
    let is_inside = common.file_name().is_some_and(|name| name == ".git");
    common.parent().filter(|_| is_inside).map(Path::to_path_buf)
}

/// The settings for the worktree `dir`: `own`, or those of the first worktree if
/// only that is in a project with a memory. Git does not copy the memory.
fn of_worktree(own: TrazConfig, dir: &Path, main: impl FnOnce() -> TrazConfig) -> TrazConfig {
    if own.project_of(dir).is_some() {
        return own;
    }
    let main = main();
    let is_project = main.project_of(dir).is_some();
    if is_project { main } else { own }
}

/// The branch that is checked out in the repository at `root`.
fn branch_in(root: &Path, git: &Path) -> Option<String> {
    let head = fs::read_to_string(git.join("HEAD")).ok()?;
    match head.trim().strip_prefix("ref: refs/heads/")? {
        // Then git keeps it in a format of its own.
        ".invalid" => crate::git::branch_name_in(root),
        branch => Some(branch.to_owned()),
    }
}

/// The project that the folder `dir` is in, as [`LiveAgent::project`] names it.
pub fn project_of(config: &TrazConfig, dir: &Path) -> Option<String> {
    let dir = full_path(dir);
    let repository = repository_of(&dir);
    let main = repository.as_ref().and_then(|(_, git)| main_worktree(git));
    let root = repository.map_or(dir, |(root, _)| root);
    let project = config
        .project_of(&root)
        .or_else(|| TrazConfig::of_folder(&main?).project_of(&root))?;
    Some(full_path(&project).display().to_string())
}

/// How much of the end of a chat is read. The end of a turn is the last thing in
/// it, and it can hold a long answer.
const TAIL: u64 = 256 * 1024;

/// How the task of a busy agent ended, by what its own program wrote into the
/// chat. No hook says that the user stopped Claude Code before version 2.1.335, or
/// that a task of Codex failed.
fn outcome(agent: &LiveAgent) -> Option<LiveReport> {
    let chat = agent.transcript.as_deref().filter(|_| agent.is_busy())?;
    let (news, at, turn) = match Tool::from_id(&agent.agent)? {
        Tool::ClaudeCode => (LiveNews::Stopped, last_stopped(chat, TAIL)?, None),
        Tool::Codex => last_end_in_codex(chat)?,
        _ => return None,
    };
    let is_this_one = match (&turn, &agent.turn) {
        (Some(turn), Some(current)) => turn == current,
        _ => agent.task_started_at < Some(at),
    };
    let news = match agent.project {
        Some(_) => news,
        None => without_words(news)?,
    };
    is_this_one.then(|| LiveReport {
        at,
        turn,
        ..LiveReport::new(&agent.agent, &agent.session, news)
    })
}

/// How the last turn in a chat of Codex ended, when, and which one it was.
fn last_end_in_codex(chat: &str) -> Option<(LiveNews, DateTime<Utc>, Option<String>)> {
    let end = end_of_file(chat, TAIL)?;
    let words = ["\"task_complete\"", "\"turn_complete\"", "\"turn_aborted\""];
    let mut lines = end.lines().rev();
    let mut last = lines
        .by_ref()
        .filter(|line| words.iter().any(|word| line.contains(word)));
    last.find_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        let end = &entry["payload"];
        let news = match end["type"]
            .as_str()
            .filter(|_| entry["type"] == "event_msg")?
        {
            "turn_aborted" => LiveNews::Stopped,
            "task_complete" | "turn_complete" if end["error"].is_null() => {
                LiveNews::Finished { note: None }
            }
            "task_complete" | "turn_complete" => LiveNews::Failed {
                why: reason_in(end),
            },
            _ => return None,
        };
        let turn = text(end, &["turn_id"]).map(str::to_owned);
        Some((news, entry["timestamp"].as_str()?.parse().ok()?, turn))
    })
}

/// What Codex was asked right before its chat was `closed`. Its hooks run in the
/// background, and end with it: `codex exec` can be over before one of them has
/// said anything, for example if the account has reached a limit.
fn unheard_task(closed: &LiveReport) -> Option<LiveReport> {
    let is_codex = closed.agent == Tool::Codex.id();
    let chat = closed.transcript.as_deref().filter(|_| is_codex)?;
    let end = end_of_file(chat, TAIL)?;
    let mut lines = end.lines().rev();
    let asked = lines.find_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        let turn = &entry["payload"];
        let item = &turn["item"];
        let is_prompt = turn["type"] == "item_completed" && item["type"] == "UserMessage";
        let mut parts = item["content"].as_array().filter(|_| is_prompt)?.iter();
        let news = LiveNews::Asked {
            task: parts
                .find_map(|part| text(part, &["text"]))
                .and_then(task_in),
        };
        Some(LiveReport {
            at: entry["timestamp"].as_str()?.parse().ok()?,
            turn: text(turn, &["turn_id"]).map(str::to_owned),
            news: match closed.project {
                Some(_) => news,
                None => without_words(news)?,
            },
            ..closed.clone()
        })
    })?;
    // One that was opened again only to read it has nothing new in it.
    let longest = TimeDelta::seconds(crate::live_hooks::TIMEOUT as i64);
    (closed.at - asked.at < longest).then_some(asked)
}

/// How long an agent may be silent whose program cannot be looked for.
const SILENT: TimeDelta = TimeDelta::hours(12);

/// What an agent writes into its chat before the hook that asks the user has
/// ended is not yet the answer.
const ANSWER: TimeDelta = TimeDelta::seconds(2);

/// A program that was started this long after a question, and that has been running
/// this long, is no hook for the question.
const HOOKS_START: TimeDelta = TimeDelta::milliseconds(500);
const HOOKS_TAKE: TimeDelta = TimeDelta::seconds(3);

/// The agents in the file `store` as [`agents`] finds them, which is
/// [`TrazConfig::live_db`]. None if it is not there yet: looking for them does
/// not make it.
pub async fn known(store: Option<&Path>) -> Result<Vec<LiveAgent>> {
    match store.filter(|store| store.exists()) {
        Some(store) => agents(&LiveStore::open(store).await?).await,
        None => Ok(Vec::new()),
    }
}

/// The command with which a chat goes on in a terminal, if its agent has one.
pub fn resume_command(agent: &LiveAgent) -> Option<String> {
    let resume = match Tool::from_id(&agent.agent)? {
        Tool::ClaudeCode => "claude --resume",
        Tool::Codex => "codex resume",
        Tool::Antigravity => "agy --conversation",
        Tool::OpenCode => "opencode --session",
        _ => return None,
    };
    // The agent has no say in what somebody copies into a shell.
    let id = &agent.session;
    let is_id = id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
    (is_id && !id.starts_with('-')).then(|| format!("{resume} {id}"))
}

/// The coding agents of this computer as they are now, in the order of
/// [`LiveAgent::order`]. Those whose program is gone are marked as stale.
pub async fn agents(store: &LiveStore) -> Result<Vec<LiveAgent>> {
    let now = Utc::now();
    let mut agents = Vec::new();
    let all = store.agents().await?;
    let is_watched = |agent: &LiveAgent| agent.is_open() && agent.process.is_some();
    let watched = all.iter().filter(|agent| is_watched(agent));
    let processes: Vec<_> = watched.filter_map(|agent| agent.process.clone()).collect();
    let mut lives = process::lives(&processes).into_iter();
    for mut agent in all {
        if agent.is_open() {
            let life = match is_watched(&agent) {
                true => lives.next().unwrap_or(Life::Unknown),
                false => Life::Unknown,
            };
            let before = agent.clone();
            let is_kept = look_after(&mut agent, life, now).await;
            if agent != before || !is_kept {
                // If it cannot be kept, somebody finds it out again.
                let _ = store.settle(&agent, is_kept, before.updated_at).await;
            }
            if !is_kept {
                continue;
            }
        }
        agents.push(agent);
    }
    agents.sort_by_key(LiveAgent::order);
    Ok(agents)
}

/// Bring an open chat up to date. Returns `false` if there is nothing left to
/// say about it.
async fn look_after(agent: &mut LiveAgent, life: Life, now: DateTime<Utc>) -> bool {
    let written = last_written(agent, life);
    let word = own_word::own_word(agent, written).await;
    // As long as it works, it goes on, whatever ended before.
    let is_at_work = word.as_ref().is_some_and(|word| word.doing == Doing::Works);
    if !is_at_work && let Some(end) = outcome(agent) {
        agent.hear(&end);
    }
    if let Some(word) = word {
        agent.agree_with(&word, now, life == Life::Gone);
    } else if agent.status == LiveStatus::Waiting
        && let Some(at) = answered_at(agent, written, now)
    {
        let goes_on = LiveReport {
            at,
            ..LiveReport::new(&agent.agent, &agent.session, LiveNews::GoesOn)
        };
        agent.hear(&goes_on);
    }
    let last_sign = written.map(|at| at.max(agent.updated_at));
    let is_lost = match life {
        Life::Running => false,
        Life::Gone => true,
        Life::Unknown => now - last_sign.unwrap_or(agent.updated_at) > SILENT,
    };
    !is_lost || agent.lost(now, last_sign)
}

/// When something was last written into the chat of an agent.
fn last_written(agent: &LiveAgent, life: Life) -> Option<DateTime<Utc>> {
    let chat = agent.transcript.as_deref()?;
    let changed = fs::metadata(chat).and_then(|file| file.modified()).ok()?;
    let changed = DateTime::<Utc>::from(changed);
    if life == Life::Running && agent.status != LiveStatus::Waiting {
        return Some(changed);
    }
    // Windows does not always know it before the file is closed.
    let end = end_of_file(chat, TAIL)?;
    let last = end.lines().rev().find_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        entry["timestamp"].as_str()?.parse().ok()
    });
    Some(last.map_or(changed, |last| changed.max(last)))
}

/// When the user answered the question that the agent waits with, if they have.
fn answered_at(
    agent: &LiveAgent,
    written: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let asked_at = agent.updated_at;
    if let Some(at) = written.filter(|at| *at > asked_at + ANSWER) {
        return Some(at);
    }
    // Codex writes nothing down before the command that it may run has ended.
    let is_command = |child: &process::Child| {
        LAUNCHERS.contains(&child.name.as_str())
            && child.since > asked_at + HOOKS_START
            && now - child.since > HOOKS_TAKE
    };
    let children = process::children(agent.process.as_ref()?.pid).into_iter();
    children
        .filter(is_command)
        .map(|command| command.since)
        .min()
}

/// Whether this program was started by the agent: `traz mcp` asks for it.
pub fn is_mine(agent: &LiveAgent, ancestors: &[Process]) -> bool {
    agent.process.as_ref().is_some_and(|process| {
        ancestors
            .iter()
            .any(|mine| mine.pid == process.pid && mine.started == process.started)
    })
}

#[cfg(test)]
mod tests;
