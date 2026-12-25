use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime};
use traz_core::Event;
use traz_core::diff::CUT;
use traz_core::prompt::strip_tags;
use traz_core::redact::{Cleaner, ExactTexts, sanitize_text};
use traz_db::{Db, NewPrompt, PromptAnswer};

use crate::boot::Boot;
use crate::live::{
    Others, has_grok_changed_nothing, is_grok_in_terminal, is_own_prompt_of_grok,
    runs_hook_of_claude,
};
use crate::setup::Tool;

#[derive(Debug, Clone, Deserialize)]
pub struct HookInput {
    #[serde(
        alias = "conversation_id",
        alias = "generation_id",
        alias = "session_id"
    )]
    pub session_id: Option<String>,
    /// The file in which Claude Code keeps the chat.
    pub transcript_path: Option<String>,
    pub cwd: Option<String>,
    #[serde(alias = "query", alias = "input", alias = "message")]
    pub prompt: Option<String>,
    pub tool_name: Option<String>,
    pub tool_input: Option<Value>,
    pub tool_response: Option<Value>,
    pub file_path: Option<String>,
    pub edits: Option<Value>,
    pub last_assistant_message: Option<String>,
    pub exit_code: Option<i32>,
    /// Set when a subagent made the call (Claude Code).
    #[serde(default)]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(non_snake_case)]
pub struct HookOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hookSpecificOutput: Option<HookSpecificOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub systemMessage: Option<String>,
    #[serde(rename = "continue")]
    pub should_continue: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(non_snake_case)]
pub struct HookSpecificOutput {
    pub hookEventName: String,
    pub additionalContext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveSessionState {
    pub session_id: String,
    pub tool: String,
    pub updated_at: u64,
}

/// Handle a lifecycle hook event from an AI agent platform.
///
/// Parses standard input payload, updates the shared session registry, logs events,
/// and returns the stdout JSON payload for context injection.
/// Derives a safe session key for a branch name using hex encoding.
pub fn session_key_for_branch(branch_name: &str) -> String {
    branch_name
        .as_bytes()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect()
}

/// Max bytes for hook-generated titles/summaries. Kept under the DB validation
/// limits (500 / 10_000 bytes) so large tool outputs are truncated instead of
/// the whole event being rejected and silently dropped.
const HOOK_TITLE_MAX: usize = 480;
const HOOK_SUMMARY_MAX: usize = 9_500;
/// How many new events a prompt prepares for the search by meaning.
const ADDED_BY_A_PROMPT: usize = 4;

/// Truncate `s` to at most `max_bytes` on a UTF-8 char boundary, appending a marker.
pub(crate) fn clamp_text(s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes.saturating_sub(CUT.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{CUT}", &s[..end])
}

pub async fn handle_hook(
    db: &Db,
    platform: &str,
    event_type: &str,
    stdin_data: &str,
) -> Result<String> {
    handle_hook_with(db, platform, event_type, stdin_data, None).await
}

/// [`handle_hook`] with what the agent should know about the others that work in
/// this project right now (see [`crate::live::Heard::others_at_work`]).
pub async fn handle_hook_with(
    db: &Db,
    platform: &str,
    event_type: &str,
    stdin_data: &str,
    others_at_work: Option<String>,
) -> Result<String> {
    let mut input: HookInput = serde_json::from_str(stdin_data).unwrap_or(HookInput {
        session_id: None,
        transcript_path: None,
        cwd: None,
        prompt: None,
        tool_name: None,
        tool_input: None,
        tool_response: None,
        file_path: None,
        edits: None,
        last_assistant_message: None,
        exit_code: None,
        agent_id: None,
    });

    // Claude Code: one event per turn that changed files (see `claude_turn`).
    let mut platform = platform;
    if is_claude(platform) {
        let sent: Value = serde_json::from_str(stdin_data).unwrap_or(Value::Null);
        let who = who_runs(&sent);
        if who != CLAUDE_CODE {
            platform = who;
        }
        if input.last_assistant_message.is_none() {
            let message = sent["lastAssistantMessage"].as_str();
            input.last_assistant_message = message.map(str::to_owned);
        }
        if is_own_prompt_of_grok(&sent) {
            input.prompt = None;
        }
        // In a terminal, a subagent of Grok Build has a chat of its own, whose
        // prompt is not the user's, and no hook that says when it ends.
        let is_turn = sent["subagentType"].is_null();
        match event_type {
            "file-edit" | "summarize" => {
                let is_nothing = event_type == "file-edit" && has_grok_changed_nothing(&sent);
                if is_turn && !is_nothing {
                    claude_turn(db, event_type, &input, who).await?;
                }
                return Ok(serde_json::to_string(&HookOutput {
                    hookSpecificOutput: None,
                    systemMessage: None,
                    should_continue: true,
                })?);
            }
            "session-init" if is_turn => claude_turn(db, event_type, &input, who).await?,
            _ => {}
        }
    }

    let data_dir = db.path().parent().unwrap_or_else(|| Path::new("."));

    // Phase 2: Worktree Session Isolation
    // Keep the raw Option so we know when we're outside a git repo.
    let branch_name_opt = crate::git::get_current_branch_normalized();
    // For session-file keying we need a stable string; use "_global" when outside git.
    let session_key = branch_name_opt.as_deref().unwrap_or("_global");
    let safe_branch_name = session_key_for_branch(session_key);

    let sessions_dir = data_dir.join("sessions");
    let _ = fs::create_dir_all(&sessions_dir);
    let active_session_path =
        sessions_dir.join(format!("active_session_{}.json", safe_branch_name));

    // Migrate legacy session file: before the "_global" key was introduced, out-of-git
    // sessions were keyed under "main". Rename on first encounter so existing installs
    // don't lose shared-memory state after upgrade.
    if branch_name_opt.is_none() && !active_session_path.exists() {
        let legacy_key = session_key_for_branch("main");
        let legacy_path = sessions_dir.join(format!("active_session_{}.json", legacy_key));
        if legacy_path.exists() {
            let _ = fs::rename(&legacy_path, &active_session_path);
        }
    }

    // Shared Memory Layer: Track the most recently active session
    let mut other_session_context = String::new();
    if let Some(others) = others_at_work {
        other_session_context = others;
    } else if let Some(state) = fs::read_to_string(&active_session_path)
        .ok()
        .and_then(|content| serde_json::from_str::<ActiveSessionState>(&content).ok())
    {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // If another tool was active recently (within past 2 hours), surface that context
        if state.tool != platform && now.saturating_sub(state.updated_at) < 7200 {
            other_session_context = format!(
                "--- SHARED MEMORY UPDATE ---\n\
                 Note: A session using '{}' was active recently (Session ID: {}).\n\
                 Recent timeline changes below are synchronized across both tools.\n\n",
                state.tool, state.session_id
            );
        }
    }

    let response = match event_type {
        "session-init" => {
            // Update active session metadata
            if let Some(ref session_id) = input.session_id {
                let state = ActiveSessionState {
                    session_id: session_id.clone(),
                    tool: platform.to_string(),
                    updated_at: SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                };
                if let Ok(serialized) = serde_json::to_string_pretty(&state) {
                    let _ = fs::write(&active_session_path, serialized);
                }
            }

            let mut additional_context = String::new();
            if let Some(prompt) = input
                .prompt
                .as_deref()
                .filter(|p| p.trim().len() >= 20 && !is_automatic(p))
            {
                let search_branch_names: Vec<String> = if let Some(ref bn) = branch_name_opt {
                    let mut branches = db.get_ancestor_branches(bn).await.unwrap_or_default();
                    if branches.is_empty() {
                        branches.push(bn.clone());
                    }
                    branches
                } else {
                    Vec::new()
                };
                let search_branch_refs: Vec<&str> =
                    search_branch_names.iter().map(|s| s.as_str()).collect();
                let filters = if branch_name_opt.is_none() {
                    // Outside git — search all branches (NULL + named)
                    traz_db::SearchFilters::default()
                } else {
                    traz_db::SearchFilters {
                        branch_names: Some(search_branch_refs),
                        ..Default::default()
                    }
                };
                // Few, because the user waits for the answer to this prompt.
                db.catch_up(ADDED_BY_A_PROMPT).await;
                let matches = db
                    .hybrid_search(prompt, &filters, 3)
                    .await
                    .unwrap_or_default();
                if !matches.is_empty() {
                    additional_context.push_str("### Relevant Historical Context:\n");
                    for (event, _) in matches {
                        additional_context.push_str(&format!(
                            "- **[{}] {}** ({}): {}\n",
                            event.event_type,
                            event.title,
                            event.owner(),
                            event.summary.as_deref().unwrap_or_default()
                        ));
                    }
                    additional_context.push('\n');
                }
            }

            let context_combined = format!("{}{}", other_session_context, additional_context);
            if !context_combined.trim().is_empty() {
                HookOutput {
                    hookSpecificOutput: Some(HookSpecificOutput {
                        hookEventName: "UserPromptSubmit".to_string(),
                        additionalContext: format!(
                            "{}\n\n{}",
                            traz_core::redact::MEMORY_IS_DATA,
                            context_combined
                        ),
                    }),
                    systemMessage: None,
                    should_continue: true,
                }
            } else {
                HookOutput {
                    hookSpecificOutput: None,
                    systemMessage: None,
                    should_continue: true,
                }
            }
        }

        "context" => {
            let limit = 10;
            let ctx_branch_names: Vec<String> = if let Some(ref bn) = branch_name_opt {
                let mut branches = db.get_ancestor_branches(bn).await.unwrap_or_default();
                if branches.is_empty() {
                    branches.push(bn.clone());
                }
                branches
            } else {
                Vec::new()
            };
            let ctx_branch_refs: Vec<&str> = ctx_branch_names.iter().map(|s| s.as_str()).collect();
            let branch_filter: Option<Vec<&str>> = if branch_name_opt.is_none() {
                // Outside git — no branch filter so NULL-branch events are included
                None
            } else {
                Some(ctx_branch_refs)
            };
            let notes = match db.count_notes().await {
                Ok(count) if count.open > 0 => format!(
                    "Internal notes: {} open (traz_notes lists them).\n\n",
                    count.open
                ),
                _ => String::new(),
            };
            // The agent has heard about the others already.
            let boot = Boot::read(db, Path::new("."), Ok(Others::default())).await;
            let boot = boot.before_events();
            match db
                .get_context_optimized(
                    None,
                    limit,
                    traz_core::OutputFormat::Markdown,
                    None,
                    false,
                    &traz_db::SearchFilters {
                        branch_names: branch_filter,
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(context_summary) => HookOutput {
                    hookSpecificOutput: Some(HookSpecificOutput {
                        hookEventName: "SessionStart".to_string(),
                        additionalContext: format!(
                            "{}\n\n{}{}{}{}",
                            traz_core::redact::MEMORY_IS_DATA,
                            other_session_context,
                            boot,
                            notes,
                            context_summary
                        ),
                    }),
                    systemMessage: Some(format!(
                        "traz: Context successfully synchronized from database: {}",
                        db.path().display()
                    )),
                    should_continue: true,
                },
                Err(e) => HookOutput {
                    hookSpecificOutput: Some(HookSpecificOutput {
                        hookEventName: "SessionStart".to_string(),
                        additionalContext: other_session_context,
                    }),
                    systemMessage: Some(format!(
                        "traz: Warning: Failed to fetch context summary from database: {}",
                        e
                    )),
                    should_continue: true,
                },
            }
        }

        "observation" => {
            if let Some(ref tool_name) = input.tool_name {
                let is_failed = input.exit_code.unwrap_or(0) != 0;
                let mut title = format!("Ran tool: {}", tool_name);
                let mut event_type = "note".to_string();

                if is_failed {
                    title = format!(
                        "Command/Tool {} failed (exit status {})",
                        tool_name,
                        input.exit_code.unwrap_or(1)
                    );
                    event_type = "config".to_string();
                }

                let summary = match (&input.tool_input, &input.tool_response) {
                    (Some(inp), Some(resp)) => Some(format!(
                        "Input:\n{}\n\nOutput:\n{}",
                        serde_json::to_string_pretty(inp).unwrap_or_default(),
                        serde_json::to_string_pretty(resp).unwrap_or_default()
                    )),
                    (Some(inp), None) => Some(format!(
                        "Input:\n{}",
                        serde_json::to_string_pretty(inp).unwrap_or_default()
                    )),
                    (None, Some(resp)) => Some(format!(
                        "Output:\n{}",
                        serde_json::to_string_pretty(resp).unwrap_or_default()
                    )),
                    _ => None,
                };

                let title = clamp_text(title, HOOK_TITLE_MAX);
                let summary = summary.map(|s| clamp_text(s, HOOK_SUMMARY_MAX));
                let branch = branch_name_opt.clone();
                let event =
                    Event::new(platform.to_string(), event_type, title, summary, None, None)
                        .with_session(input.session_id.clone().unwrap_or_default())
                        .with_branch(branch);
                let _ = db.insert_event(&event).await;
            }

            HookOutput {
                hookSpecificOutput: None,
                systemMessage: None,
                should_continue: true,
            }
        }

        "file-edit" => {
            if let Some(ref file_path) = input.file_path {
                let title = clamp_text(format!("Modified file: {}", file_path), HOOK_TITLE_MAX);
                let summary = input
                    .edits
                    .as_ref()
                    .map(|e| serde_json::to_string_pretty(e).unwrap_or_default())
                    .map(|s| clamp_text(s, HOOK_SUMMARY_MAX));
                let branch = branch_name_opt.clone();
                let event = Event::new(
                    platform.to_string(),
                    "refactor".to_string(),
                    title,
                    summary,
                    Some(vec![file_path.clone()]),
                    None,
                )
                .with_session(input.session_id.clone().unwrap_or_default())
                .with_branch(branch);
                let _ = db.insert_event(&event).await;
            }

            HookOutput {
                hookSpecificOutput: None,
                systemMessage: None,
                should_continue: true,
            }
        }

        "summarize" => {
            if let Some(last_msg) = input
                .last_assistant_message
                .as_deref()
                .filter(|m| !m.trim().is_empty())
            {
                let event = Event::new(
                    platform.to_string(),
                    "note".to_string(),
                    format!("Session ended: {}", platform),
                    Some(clamp_text(last_msg.to_string(), HOOK_SUMMARY_MAX)),
                    None,
                    None,
                )
                .with_session(input.session_id.clone().unwrap_or_default());
                let _ = db.insert_event(&event).await;
            }

            HookOutput {
                hookSpecificOutput: None,
                systemMessage: None,
                should_continue: true,
            }
        }

        _ => HookOutput {
            hookSpecificOutput: None,
            systemMessage: None,
            should_continue: true,
        },
    };

    Ok(serde_json::to_string(&response)?)
}

/// Whether `platform` is Claude Code.
fn is_claude(platform: &str) -> bool {
    matches!(platform, "claude" | "claude-code")
}

/// What the events of Claude Code are called.
const CLAUDE_CODE: &str = "claude-code";

/// Who runs the hooks of Claude Code with `input`, as their events are called. Grok
/// Build and GitHub Copilot run the ones in a project as well.
fn who_runs(input: &Value) -> &'static str {
    match runs_hook_of_claude(input) {
        Tool::ClaudeCode => CLAUDE_CODE,
        // The app still says that it is Cursor.
        Tool::Cursor if is_grok_in_terminal(input) => "grok-build",
        tool => tool.id(),
    }
}

/// How the names of the files with a [`ClaudeTurn`] start.
const TURN: &str = "claude_turn_";

/// What Claude Code did in the current turn, kept between its hook calls.
#[derive(Debug, Default, Serialize, Deserialize)]
struct ClaudeTurn {
    /// The prompts of the turn (more than one if a turn ended without a
    /// Stop, for example when interrupted).
    prompts: Vec<String>,
    /// The event title, from the first prompt's own words.
    #[serde(default)]
    title: Option<String>,
    /// Files edited, relative to the repository root, in order.
    files: Vec<String>,
    /// The repository root, for the diff.
    root: Option<String>,
    /// The file in which Claude Code keeps the chat.
    #[serde(default)]
    transcript: Option<String>,
    /// Who works on it, if it is another tool that runs the hooks of Claude Code.
    #[serde(default)]
    by_other: Option<String>,
    /// The prompts to add the next reply, files and event to, the latest last.
    #[serde(default)]
    saved: Vec<SavedPrompt>,
}

/// A saved prompt (see [`traz_core::prompt`]) that something can still come of.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedPrompt {
    /// Its UUID, because its number can be another prompt's if the memory was
    /// deleted or restored. `None` if it was not saved: what comes of it does not
    /// belong to an earlier prompt.
    uuid: Option<String>,
    asked_at: DateTime<Utc>,
    /// The files edited since it was given that were not added to it yet.
    files: Vec<String>,
    /// Whether Claude has stopped since, by itself or because the user stopped it.
    /// It can go on by itself, say because a background task has ended, and that
    /// still belongs to the prompt until there is a newer one.
    ended: bool,
}

/// Most files that a turn or a prompt is given.
const MAX_FILES: usize = 100;

fn add_file(files: &mut Vec<String>, file: &str) {
    if files.len() < MAX_FILES && !files.iter().any(|f| f == file) {
        files.push(file.to_owned());
    }
}

/// Longest event title made from a prompt, in characters.
const PROMPT_TITLE_CHARS: usize = 160;

/// The first non-empty line of `text`, at most `max` characters.
pub(crate) fn first_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= max {
        return line.to_string();
    }
    let mut out: String = line.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Longest part of a prompt kept for the user's own words, and for each
/// pasted text, in bytes.
const PROMPT_OWN_BYTES: usize = 1_500;
const PROMPT_PASTE_BYTES: usize = 500;

/// Whether `prompt` is a message Claude Code sends on its own (a background
/// task finishing, the report of a subagent, a reminder) rather than something
/// the user asked.
pub(crate) fn is_automatic(prompt: &str) -> bool {
    let p = prompt.trim_start();
    [
        "<task-notification>",
        "<agent-message ",
        "<system-reminder>",
    ]
    .iter()
    .any(|tag| p.starts_with(tag))
}

/// Split `prompt` into the user's own words and the texts they pasted, which
/// Claude Code wraps in `<pasted_content id="…">` … `</pasted_content id="…">`.
///
/// Secrets are hidden in each on its own: after the first line of a private key
/// everything goes, and in a paste that must not be the user's question.
pub(crate) fn split_pasted(prompt: &str) -> (String, Vec<String>) {
    const OPEN: &str = "<pasted_content";
    const CLOSE: &str = "</pasted_content";
    let (mut own, mut pasted, mut rest) = (String::new(), Vec::new(), prompt);
    while let Some(start) = rest.find(OPEN) {
        own.push_str(&rest[..start]);
        let tag = &rest[start..];
        let Some(open_end) = tag.find('>') else {
            own.push_str(tag);
            rest = "";
            break;
        };
        let body = &tag[open_end + 1..];
        match body.find(CLOSE) {
            Some(close) => {
                pasted.push(&body[..close]);
                let after = &body[close..];
                rest = after.find('>').map_or("", |i| &after[i + 1..]);
            }
            None => {
                pasted.push(body);
                rest = "";
            }
        }
    }
    own.push_str(rest);
    let safe = |text: &str| sanitize_text(text.trim()).into_owned();
    (safe(&own), pasted.into_iter().map(safe).collect())
}

/// What a prompt is kept as: the user's own words in full (up to a limit),
/// then each pasted text shortened, so a long paste cannot push out what the
/// user actually asked.
fn prompt_record(own: &str, pasted: &[String]) -> String {
    if pasted.is_empty() {
        return clamp_text(own.to_string(), 2_000);
    }
    let mut text = clamp_text(own.to_string(), PROMPT_OWN_BYTES);
    for paste in pasted {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("[pasted]\n");
        text.push_str(&clamp_text(paste.clone(), PROMPT_PASTE_BYTES));
    }
    // However many pastes, the whole stays bounded.
    clamp_text(text, PROMPT_OWN_BYTES + 2 * PROMPT_PASTE_BYTES)
}

/// The event title for a prompt: the first line of the user's own words
/// (a slash command's name rather than its markup), or of the pasted text
/// when that is all there is.
pub(crate) fn prompt_title(own: &str, pasted: &[String]) -> String {
    let line = own
        .lines()
        .map(str::trim)
        .map(|l| {
            if l.starts_with('<') {
                strip_tags(l)
            } else {
                l.to_string()
            }
        })
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default();
    if !line.is_empty() {
        return first_line(&line, PROMPT_TITLE_CHARS);
    }
    match pasted
        .iter()
        .map(|p| first_line(p, PROMPT_TITLE_CHARS - 8))
        .find(|l| !l.is_empty())
    {
        Some(line) => format!("Pasted: {line}"),
        None => String::new(),
    }
}

/// The repository root containing `dir`, with forward slashes.
fn repo_root(dir: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(dir)
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .replace('\\', "/")
    })
}

/// `path` relative to `root` when inside it (compared without regard to
/// slash direction, and case on Windows), else unchanged.
fn relative_to(path: &str, root: Option<&str>) -> String {
    let path = path.replace('\\', "/");
    let Some(root) = root else { return path };
    let root = root.trim_end_matches('/');
    let (p, r) = if cfg!(windows) {
        (path.to_lowercase(), root.to_lowercase())
    } else {
        (path.clone(), root.to_string())
    };
    if p.starts_with(&r) && p[r.len()..].starts_with('/') {
        path[root.len() + 1..].to_string()
    } else {
        path
    }
}

/// `path` relative to the repository at `root`, like [`relative_to`], but
/// also when the two are spelled differently: through a symlink (macOS's
/// `/var` is `/private/var`) or a Windows short name (`RUNNER~1`). Paths
/// outside the repository stay absolute.
pub(crate) fn relative_in_repo(path: &str, root: Option<&str>) -> String {
    let relative = relative_to(path, root);
    let still_absolute = Path::new(&relative).is_absolute() || relative.starts_with('/');
    if let Some(root) = root
        && still_absolute
        && let (Ok(file), Ok(root)) = (fs::canonicalize(path), fs::canonicalize(root))
        && let Ok(inside) = file.strip_prefix(&root)
    {
        return inside.to_string_lossy().replace('\\', "/");
    }
    relative
}

/// The file a Claude Code tool call edited: `tool_input.file_path` (or
/// `notebook_path`), or a top-level `file_path` as other tools send it.
fn edited_file(input: &HookInput) -> Option<String> {
    let from_tool = |key: &str| {
        input
            .tool_input
            .as_ref()
            .and_then(|t| t.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    from_tool("file_path")
        .or_else(|| from_tool("notebook_path"))
        .or_else(|| input.file_path.clone())
        .filter(|p| !p.trim().is_empty())
}

/// Record Claude Code's work as one event per turn: the prompt starts a
/// turn, each edit adds its file, and the end of the turn (Stop) writes a
/// `task` event with the prompt as its title, Claude's final message as its
/// summary, and the edited files and their diff. Turns that edit nothing
/// (questions, reviews) write nothing, so the timeline holds work, not chat.
///
/// Where the user wants their prompts saved, every prompt is, apart from the
/// timeline (see [`traz_core::prompt`]): when it is given, so that it stays even
/// if Claude Code never gets to the end, and the end of the turn adds what came
/// of it.
///
/// `who` is the tool that did it (see [`who_runs`]).
async fn claude_turn(db: &Db, event_type: &str, input: &HookInput, who: &str) -> Result<()> {
    let data_dir = db.path().parent().unwrap_or_else(|| Path::new("."));
    let sessions = data_dir.join("sessions");
    let _ = fs::create_dir_all(&sessions);
    let key = session_key_for_branch(input.session_id.as_deref().unwrap_or("default"));
    let state_path = sessions.join(format!("{TURN}{key}.json"));
    let mut turn: ClaudeTurn = fs::read_to_string(&state_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if input.transcript_path.is_some() {
        turn.transcript = input.transcript_path.clone();
    }
    turn.by_other = (who != CLAUDE_CODE).then(|| who.to_owned());
    let cwd = input
        .cwd
        .as_deref()
        .map(Path::new)
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok());

    match event_type {
        "session-init" => {
            let asked_at = Utc::now();
            remove_stale_turns(&sessions);
            let prompt = input.prompt.as_deref().unwrap_or_default();
            // Claude Code's own messages can also come in the middle of a turn.
            if prompt.trim().is_empty() || is_automatic(prompt) {
                return Ok(());
            }
            if turn.files.is_empty() {
                turn.prompts.clear();
                turn.title = None;
            }
            let (own, pasted) = split_pasted(prompt);
            if turn.title.is_none() {
                turn.title = Some(prompt_title(&own, &pasted)).filter(|t| !t.is_empty());
            }
            let record = prompt_record(&own, &pasted);
            let uuid = match db.config.saves_prompts() {
                true => save_prompt(db, input, who, cwd.as_deref(), &record)
                    .await
                    // Claude Code must get the prompt all the same.
                    .inspect_err(|e| eprintln!("traz could not save this prompt: {e:#}"))
                    .ok(),
                false => None,
            };
            // The earlier ones stay, even if no file was edited yet: the user may
            // have added this one while Claude works on them. If they stopped
            // Claude instead, nothing more comes of those.
            if turn.saved.iter().any(|p| p.uuid.is_some() && !p.ended)
                // A long chat has hundreds of megabytes, and what counts is near the end.
                && let Some(stopped_at) = input
                    .transcript_path
                    .as_deref()
                    .and_then(|chat| last_stopped(chat, 4 * 1024 * 1024))
            {
                for earlier in &mut turn.saved {
                    earlier.ended |= earlier.asked_at < stopped_at;
                }
            }
            turn.saved.push(SavedPrompt {
                uuid,
                asked_at,
                files: Vec::new(),
                ended: false,
            });
            turn.prompts.push(record);
        }
        "file-edit" => {
            let Some(file) = edited_file(input) else {
                return Ok(());
            };
            if turn.root.is_none() {
                turn.root = cwd.as_deref().and_then(repo_root);
            }
            let file = relative_in_repo(&file, turn.root.as_deref());
            // Files outside the repository (Claude Code's own plan files,
            // say) are not part of the project's work.
            let outside =
                turn.root.is_some() && (Path::new(&file).is_absolute() || file.starts_with('/'));
            if !outside {
                add_file(&mut turn.files, &file);
                let latest = turn.saved.len().saturating_sub(1);
                for (n, prompt) in turn.saved.iter_mut().enumerate() {
                    if !prompt.ended || n == latest {
                        add_file(&mut prompt.files, &file);
                    }
                }
            }
        }
        "summarize" => {
            // What Claude does by itself from now on goes to the last prompt. This
            // comes first, because recording takes a while, and an agent in the
            // background can edit a file in the meantime.
            let mut next = ClaudeTurn::default();
            if db.config.saves_prompts()
                && let Some(last) = turn.saved.last().filter(|p| p.uuid.is_some())
            {
                next.saved.push(SavedPrompt {
                    files: Vec::new(),
                    ended: true,
                    ..last.clone()
                });
            }
            if next.saved.is_empty() || keep_turn(&state_path, &next).is_err() {
                let _ = fs::remove_file(&state_path);
            }

            let event = match turn.files.is_empty() {
                true => Ok(None),
                false => record_work(db, input, who, &turn).await.map(Some),
            };
            if !db.config.saves_prompts() {
                return event.map(drop);
            }
            // The reply and the files are kept even if the event is not.
            let recorded = event.as_ref().ok().and_then(Option::as_deref);
            let answered = answer_prompts(db, input, &turn.saved, recorded).await;
            return event.and(answered);
        }
        _ => return Ok(()),
    }
    let _ = keep_turn(&state_path, &turn);
    Ok(())
}

/// Keep `turn` for the next hook call.
fn keep_turn(state_path: &Path, turn: &ClaudeTurn) -> Result<()> {
    crate::git::write_atomic(state_path, &serde_json::to_string(turn)?)
}

/// How many turns that have not ended hold secrets, in the project with its memory
/// in `data_dir`. traz v0.1.1 kept their prompts as they were typed. With `write`,
/// the secrets and the texts in `exact` are removed from them.
pub fn clean_open_turns(data_dir: &Path, exact: &ExactTexts, write: bool) -> Result<usize> {
    let Ok(entries) = fs::read_dir(data_dir.join("sessions")) else {
        return Ok(0);
    };
    let mut found = 0;
    for entry in entries.flatten() {
        // Also a file that was not finished when traz was interrupted.
        let path = entry.path();
        let is_turn = entry.file_name().to_string_lossy().contains(TURN);
        let Some(text) = fs::read_to_string(&path).ok().filter(|_| is_turn) else {
            continue;
        };
        let mut cleaner = Cleaner::with(exact);
        let clean = match serde_json::from_str::<ClaudeTurn>(&text) {
            Ok(mut turn) => {
                for text in turn.prompts.iter_mut().chain(&mut turn.title) {
                    *text = cleaner.clean(text).into_owned();
                }
                let saved = turn.saved.iter_mut().flat_map(|prompt| &mut prompt.files);
                for file in turn.files.iter_mut().chain(saved) {
                    *file = cleaner.clean_name(file).into_owned();
                }
                serde_json::to_string(&turn)?
            }
            Err(_) => cleaner.clean(&text).into_owned(),
        };
        if cleaner.kinds.is_empty() {
            continue;
        }
        found += 1;
        if write {
            // The time says when something happened in the turn.
            let changed = entry.metadata().and_then(|file| file.modified());
            crate::git::write_atomic(&path, &clean)?;
            if let Ok(changed) = changed {
                let file = fs::OpenOptions::new().write(true).open(&path)?;
                file.set_modified(changed)?;
            }
        }
    }
    Ok(found)
}

/// A turn of Claude Code that has not ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTurn {
    /// The chat it is in.
    pub chat: String,
    /// What Claude was asked, as the title of the event will be.
    pub title: Option<String>,
    /// The files it edited so far, the latest last.
    pub files: Vec<String>,
    /// Whether it still goes on. Not if the user stopped Claude, or if Claude has
    /// been quiet for so long that its window was probably closed.
    pub is_working: bool,
}

/// The turns of Claude Code that have not ended in the project with its memory
/// in `data_dir`, the one that something happened in last first.
pub fn open_turns(data_dir: &Path) -> Vec<OpenTurn> {
    const QUIET: Duration = Duration::from_secs(10 * 60);
    /// The hook of an edit can still run when the user stops Claude.
    const HOOK: TimeDelta = TimeDelta::seconds(5);
    let Ok(entries) = fs::read_dir(data_dir.join("sessions")) else {
        return Vec::new();
    };
    let changed = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut turns = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(chat) = name
            .strip_prefix(TURN)
            .and_then(|n| n.strip_suffix(".json"))
        else {
            continue;
        };
        let text = fs::read_to_string(entry.path()).unwrap_or_default();
        let Ok(turn) = serde_json::from_str::<ClaudeTurn>(&text) else {
            continue;
        };
        let is_empty = turn.prompts.is_empty() && turn.files.is_empty();
        if is_empty || turn.by_other.is_some() {
            continue;
        }
        let transcript = turn.transcript.as_deref();
        // Claude Code writes everything that it does into the chat.
        let written = changed(&entry.path());
        let active = written.max(transcript.map(Path::new).and_then(changed));
        let is_quiet = active.is_none_or(|at| at.elapsed().is_ok_and(|age| age > QUIET));
        let asked_at = turn.saved.last().map(|prompt| prompt.asked_at);
        // Nothing comes after that, so it is at the very end. But an agent in the
        // background can go on, and wake Claude up without a prompt.
        let was_stopped = || {
            let stopped_at = transcript.and_then(|chat| last_stopped(chat, 256 * 1024));
            stopped_at.is_some_and(|at| {
                let edited_at = written.map(DateTime::<Utc>::from);
                asked_at < Some(at) && edited_at < Some(at + HOOK)
            })
        };
        let turn = OpenTurn {
            chat: chat.to_owned(),
            title: turn.title.map(|title| sanitize_text(&title).into_owned()),
            files: turn.files,
            is_working: !is_quiet && !was_stopped(),
        };
        turns.push((active, turn));
    }
    turns.sort_by_key(|(active, _)| std::cmp::Reverse(*active));
    turns.into_iter().map(|(_, turn)| turn).collect()
}

/// When the user last stopped Claude in the middle of its work, if that is in the
/// last `tail` bytes of the chat. No hook runs then, but Claude Code writes it
/// into the transcript.
pub(crate) fn last_stopped(transcript: &str, tail: u64) -> Option<DateTime<Utc>> {
    const NOTE: &str = "[Request interrupted by user";
    let tail = end_of_file(transcript, tail)?;
    let mut notes = tail.lines().rev().filter(|line| line.contains(NOTE));
    notes.find_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        // Other entries can quote it.
        let text = entry["message"]["content"][0]["text"].as_str()?;
        let is_one = entry["type"] == "user" && text.starts_with(NOTE);
        entry["timestamp"].as_str().filter(|_| is_one)?.parse().ok()
    })
}

/// The last `bytes` of a text file, which can start in the middle of a line.
pub(crate) fn end_of_file(path: &str, bytes: u64) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut end = Vec::new();
    file.read_to_end(&mut end).ok()?;
    Some(String::from_utf8_lossy(&end).into_owned())
}

/// Write the `task` event of a turn that edited files. Returns its UUID.
async fn record_work(db: &Db, input: &HookInput, who: &str, turn: &ClaudeTurn) -> Result<String> {
    let title = turn
        .title
        .clone()
        // State saved by an older traz has no title.
        .or_else(|| turn.prompts.first().map(|p| prompt_title(p, &[])))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| {
            let name = match Tool::from_client(who) {
                Some(tool) => tool.name(),
                None => who,
            };
            format!("{name} edited {} file(s)", turn.files.len())
        });
    let summary = input
        .last_assistant_message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| clamp_text(m.to_string(), HOOK_SUMMARY_MAX));
    let branch = match turn.root.as_deref() {
        Some(root) => crate::git::branch_name_in(Path::new(root)),
        None => crate::git::get_current_branch_normalized(),
    };
    let mut metadata = serde_json::json!({ "prompts": turn.prompts });
    // Which saved prompts these are, so that deleting one can name this event.
    // They are the latest ones: both lists grow together, and only `prompts`
    // starts anew if nothing was edited before the next prompt.
    let earlier = turn.saved.len().saturating_sub(turn.prompts.len());
    let saved = turn.saved[earlier..].iter();
    let saved: Vec<_> = saved.filter_map(|p| p.uuid.as_deref()).collect();
    if !saved.is_empty() {
        metadata["saved_prompts"] = saved.into();
    }
    let mut event = Event::new(
        who.to_string(),
        "task".to_string(),
        clamp_text(title, HOOK_TITLE_MAX),
        summary,
        Some(turn.files.clone()),
        None,
    )
    .with_branch(branch)
    .with_metadata(metadata);
    if let Some(session) = input.session_id.clone() {
        event = event.with_session(session);
    }
    if let Some(root) = turn.root.as_deref()
        && let Some(diff) = crate::git::diff_of_files(Path::new(root), &turn.files)
    {
        event = event.with_diff(diff);
    }
    db.insert_event(&event).await?;
    Ok(event.uuid)
}

/// Save a prompt with where it was given. Returns its UUID.
async fn save_prompt(
    db: &Db,
    input: &HookInput,
    who: &str,
    dir: Option<&Path>,
    text: &str,
) -> Result<String> {
    let (branch, commit) = (
        dir.and_then(crate::git::branch_name_in),
        dir.and_then(crate::git::commit_in),
    );
    let new = NewPrompt {
        tool: who,
        session_id: input.session_id.as_deref(),
        branch: branch.as_deref(),
        commit: commit.as_deref(),
        text,
    };
    Ok(db.save_prompt(&new).await?.uuid)
}

/// Add what came of a turn to its saved prompts: to each the files edited since
/// it was given, and the event with these changes; to the last one the reply.
async fn answer_prompts(
    db: &Db,
    input: &HookInput,
    saved: &[SavedPrompt],
    event: Option<&str>,
) -> Result<()> {
    let mut result = Ok(());
    for (n, prompt) in saved.iter().enumerate() {
        let Some(uuid) = &prompt.uuid else { continue };
        let last = n + 1 == saved.len();
        let answer = PromptAnswer {
            reply: input.last_assistant_message.as_deref().filter(|_| last),
            files: &prompt.files,
            event: event.filter(|_| !prompt.files.is_empty()),
        };
        // If this fails, the next one still gets what came of it.
        result = result.and(db.answer_prompt(uuid, &answer).await);
    }
    result
}

/// Remove the saved turns of sessions untouched for a week (a session that
/// ended without a Stop, or was cleared), so they do not pile up.
fn remove_stale_turns(sessions: &Path) {
    const WEEK: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);
    let Ok(entries) = fs::read_dir(sessions) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > WEEK);
        if stale && entry.file_name().to_string_lossy().starts_with(TURN) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    async fn setup_test_env(test_name: &str) -> (Db, std::path::PathBuf) {
        let ts = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique_dir = std::env::temp_dir().join(format!("traz_test_{}_{}", test_name, ts));
        let _ = std::fs::create_dir_all(&unique_dir);
        let db_path = unique_dir.join("traz.db");
        let db = Db::open(&db_path).await.unwrap();
        (db, unique_dir)
    }

    fn cleanup_test_env(unique_dir: std::path::PathBuf) {
        let _ = std::fs::remove_dir_all(unique_dir);
    }

    #[tokio::test]
    async fn an_agent_is_told_who_else_is_at_work() {
        let (db, test_dir) = setup_test_env("others_at_work").await;
        let start = r#"{"session_id": "one", "prompt": "Hello"}"#;
        handle_hook(&db, "codex", "session-init", start)
            .await
            .unwrap();
        let others = "--- OTHER AGENTS AT WORK IN THIS PROJECT ---\n- Codex\n\n";
        for event in ["session-init", "context"] {
            for told in [None, Some(others.to_owned())] {
                let is_told = told.is_some();
                let input = r#"{"session_id": "two", "prompt": "Hi"}"#;
                let output = handle_hook_with(&db, "cursor", event, input, told)
                    .await
                    .unwrap();
                let output: HookOutput = serde_json::from_str(&output).unwrap();
                let text = output.hookSpecificOutput.unwrap().additionalContext;
                assert!(text.starts_with(traz_core::redact::MEMORY_IS_DATA));
                assert_eq!(text.contains(others), is_told, "{event}: {text}");
                // It says the same with less in it.
                assert_eq!(text.contains("SHARED MEMORY UPDATE"), !is_told, "{text}");
                // For the next round, Codex was the last one again.
                handle_hook(&db, "codex", "session-init", start)
                    .await
                    .unwrap();
            }
        }
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_hook_session_init_with_shared_memory() {
        let (db, test_dir) = setup_test_env("session_init_shared").await;

        // Pre-populate active_session_default.json with another tool active recently
        let sessions_dir = test_dir.join("sessions");
        let _ = std::fs::create_dir_all(&sessions_dir);
        let branch_name =
            crate::git::get_current_branch_normalized().unwrap_or_else(|| "_global".to_string());
        let safe_branch_name = session_key_for_branch(&branch_name);
        let active_session_path =
            sessions_dir.join(format!("active_session_{}.json", safe_branch_name));
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let state = ActiveSessionState {
            session_id: "other-session-456".to_string(),
            tool: "claude-code".to_string(),
            updated_at: now - 600, // 10 minutes ago
        };
        let serialized = serde_json::to_string_pretty(&state).unwrap();
        fs::write(&active_session_path, serialized).unwrap();

        let stdin_payload = r#"{
            "conversation_id": "test-session-123",
            "cwd": "/some/project",
            "prompt": "Hello this is a test prompt"
        }"#;

        let res_str = handle_hook(&db, "cursor", "session-init", stdin_payload)
            .await
            .unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();

        assert!(res.should_continue);
        let specific_output = res.hookSpecificOutput.unwrap();
        assert_eq!(specific_output.hookEventName, "UserPromptSubmit");
        assert!(
            specific_output
                .additionalContext
                .contains("SHARED MEMORY UPDATE")
        );
        assert!(specific_output.additionalContext.contains("claude-code"));
        assert!(
            specific_output
                .additionalContext
                .contains("other-session-456")
        );

        // Verify active session state has updated to cursor
        let updated_content = fs::read_to_string(&active_session_path).unwrap();
        let updated_state: ActiveSessionState = serde_json::from_str(&updated_content).unwrap();
        assert_eq!(updated_state.tool, "cursor");
        assert_eq!(updated_state.session_id, "test-session-123");

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_hook_session_init_expired_shared_memory() {
        let (db, test_dir) = setup_test_env("session_init_expired").await;

        // Pre-populate active_session_default.json with another tool active long ago
        let sessions_dir = test_dir.join("sessions");
        let _ = std::fs::create_dir_all(&sessions_dir);
        let branch_name =
            crate::git::get_current_branch_normalized().unwrap_or_else(|| "_global".to_string());
        let safe_branch_name = session_key_for_branch(&branch_name);
        let active_session_path =
            sessions_dir.join(format!("active_session_{}.json", safe_branch_name));
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let state = ActiveSessionState {
            session_id: "other-session-456".to_string(),
            tool: "claude-code".to_string(),
            updated_at: now - 8000, // > 2 hours ago
        };
        let serialized = serde_json::to_string_pretty(&state).unwrap();
        fs::write(&active_session_path, serialized).unwrap();

        let stdin_payload = r#"{
            "conversation_id": "test-session-123",
            "cwd": "/some/project",
            "prompt": "Hello this is a test prompt"
        }"#;

        let res_str = handle_hook(&db, "cursor", "session-init", stdin_payload)
            .await
            .unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();

        assert!(res.should_continue);
        // Should not have output or additional context because prompt is < 20 chars
        // and shared memory was expired.
        assert!(res.hookSpecificOutput.is_none());

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_hook_context() {
        let (db, test_dir) = setup_test_env("context").await;

        let res_str = handle_hook(&db, "cursor", "context", "{}").await.unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();

        assert!(res.should_continue);
        let spec = res.hookSpecificOutput.unwrap();
        assert_eq!(spec.hookEventName, "SessionStart");
        assert!(
            res.systemMessage
                .unwrap()
                .contains("traz: Context successfully synchronized")
        );
        assert!(!spec.additionalContext.contains("Internal notes"));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn a_session_starts_with_the_number_of_open_notes() {
        let (db, test_dir) = setup_test_env("context_notes").await;
        for title in ["a", "b", "c"] {
            let change = traz_db::NoteChange {
                title: Some(title),
                done: Some(title == "c"),
                ..Default::default()
            };
            db.save_note(None, &change, "user").await.unwrap();
        }
        let res_str = handle_hook(&db, "claude", "context", "{}").await.unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();
        let context = res.hookSpecificOutput.unwrap().additionalContext;
        assert!(
            context.contains("\n\nInternal notes: 2 open (traz_notes lists them).\n\n"),
            "{context}"
        );
        cleanup_test_env(test_dir);
    }

    /// It is not among the latest events, so nothing else would show it.
    #[tokio::test]
    async fn a_session_starts_with_an_old_checkpoint() {
        let (db, test_dir) = setup_test_env("context_checkpoint").await;
        let owner = traz_core::EventOwner::new("claude-code");
        let message = Some("Half of the login works".to_owned());
        db.mark_checkpoint(None, message, &owner).await.unwrap();
        for n in 1..=12 {
            let title = format!("Part {n}");
            let event = Event::new("cursor".into(), "feature".into(), title, None, None, None);
            db.insert_event(&event).await.unwrap();
        }
        let res_str = handle_hook(&db, "claude", "context", "{}").await.unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();
        let context = res.hookSpecificOutput.unwrap().additionalContext;
        assert!(
            context.contains("WHERE IT STOPPED\n- #1 checkpoint, just now, claude-code, 12 newer events: Half of the login works\n\n# traz"),
            "{context}"
        );
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_hook_observation() {
        let (db, test_dir) = setup_test_env("observation").await;

        let stdin_payload = r#"{
            "conversation_id": "session-obs-789",
            "tool_name": "cargo test",
            "tool_input": { "args": ["--verbose"] },
            "tool_response": "tests passed",
            "exit_code": 0
        }"#;

        let res_str = handle_hook(&db, "cursor", "observation", stdin_payload)
            .await
            .unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();
        assert!(res.should_continue);

        // Verify database entry
        let events = db.get_recent_events(10).await.unwrap();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.tool, "cursor");
        assert_eq!(event.event_type, "note");
        assert_eq!(event.title, "Ran tool: cargo test");
        assert_eq!(event.session_id.as_deref(), Some("session-obs-789"));
        assert!(event.summary.as_ref().unwrap().contains("Input"));
        assert!(event.summary.as_ref().unwrap().contains("Output"));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_hook_file_edit() {
        let (db, test_dir) = setup_test_env("file_edit").await;

        let stdin_payload = r#"{
            "conversation_id": "session-edit-101",
            "file_path": "src/lib.rs",
            "edits": { "insertions": 10 }
        }"#;

        let res_str = handle_hook(&db, "cursor", "file-edit", stdin_payload)
            .await
            .unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();
        assert!(res.should_continue);

        // Verify database entry
        let events = db.get_recent_events(10).await.unwrap();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.tool, "cursor");
        assert_eq!(event.event_type, "refactor");
        assert_eq!(event.title, "Modified file: src/lib.rs");
        assert_eq!(event.session_id.as_deref(), Some("session-edit-101"));
        assert_eq!(
            event.files.as_ref().unwrap(),
            &vec!["src/lib.rs".to_string()]
        );

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_hook_summarize() {
        let (db, test_dir) = setup_test_env("summarize").await;

        let stdin_payload = r#"{
            "conversation_id": "session-sum-202",
            "last_assistant_message": "Completed implementing tests."
        }"#;

        let res_str = handle_hook(&db, "cursor", "summarize", stdin_payload)
            .await
            .unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();
        assert!(res.should_continue);

        // Verify database entry
        let events = db.get_recent_events(10).await.unwrap();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.tool, "cursor");
        assert_eq!(event.event_type, "note");
        assert_eq!(event.title, "Session ended: cursor");
        assert_eq!(
            event.summary.as_ref().unwrap(),
            "Completed implementing tests."
        );
        assert_eq!(event.session_id.as_deref(), Some("session-sum-202"));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_hook_invalid_stdin() {
        let (db, test_dir) = setup_test_env("invalid_stdin").await;

        let res_str = handle_hook(&db, "cursor", "session-init", "{invalid-json}")
            .await
            .unwrap();
        let res: HookOutput = serde_json::from_str(&res_str).unwrap();
        assert!(res.should_continue);
        assert!(res.hookSpecificOutput.is_none());

        cleanup_test_env(test_dir);
    }

    /// Claude Code's hook input, as it sends it.
    fn claude(session: &str, extra: serde_json::Value) -> String {
        let mut v = serde_json::json!({ "session_id": session, "cwd": std::env::temp_dir() });
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v.to_string()
    }

    #[tokio::test]
    async fn a_claude_turn_that_edits_files_becomes_one_event() {
        let (db, dir) = setup_test_env("claude_turn").await;
        let s = "sess-1";
        handle_hook(
            &db,
            "claude",
            "session-init",
            &claude(
                s,
                serde_json::json!({
                    "prompt": "Fix the token refresh race\nIt fails under load."
                }),
            ),
        )
        .await
        .unwrap();
        for file in [
            "/repo/src/auth.rs",
            "/repo/src/auth.rs",
            "/repo/tests/auth.rs",
        ] {
            let out = handle_hook(
                &db,
                "claude",
                "file-edit",
                &claude(
                    s,
                    serde_json::json!({
                        "tool_name": "Edit",
                        "tool_input": { "file_path": file, "old_string": "a", "new_string": "b" }
                    }),
                ),
            )
            .await
            .unwrap();
            assert!(out.contains("\"continue\":true"));
        }
        assert_eq!(
            db.count_events().await.unwrap(),
            0,
            "edits alone add no events"
        );

        handle_hook(
            &db,
            "claude",
            "summarize",
            &claude(
                s,
                serde_json::json!({
                    "stop_hook_active": false,
                    "last_assistant_message": "Guarded the refresh with a mutex and added a test."
                }),
            ),
        )
        .await
        .unwrap();

        let events = db.get_recent_events(10).await.unwrap();
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.tool, "claude-code");
        assert_eq!(e.event_type, "task");
        assert_eq!(e.title, "Fix the token refresh race");
        assert_eq!(
            e.summary.as_deref(),
            Some("Guarded the refresh with a mutex and added a test.")
        );
        assert_eq!(
            e.files.as_deref().unwrap(),
            [
                "/repo/src/auth.rs".to_string(),
                "/repo/tests/auth.rs".to_string()
            ]
        );
        assert_eq!(e.session_id.as_deref(), Some(s));

        // The turn is finished: another Stop records nothing more.
        handle_hook(
            &db,
            "claude",
            "summarize",
            &claude(s, serde_json::json!({})),
        )
        .await
        .unwrap();
        assert_eq!(db.count_events().await.unwrap(), 1);
        drop(db);
        cleanup_test_env(dir);
    }

    #[test]
    fn a_prompt_is_titled_by_the_users_own_words_not_what_they_pasted() {
        let prompt_title = |prompt: &str| {
            let (own, pasted) = split_pasted(prompt);
            prompt_title(&own, &pasted)
        };
        let prompt_record = |prompt: &str| {
            let (own, pasted) = split_pasted(prompt);
            prompt_record(&own, &pasted)
        };
        let paste = format!(
            "<pasted_content id=\"39ec\">\n  agy mcp list returns No MCP servers.\n{}\n</pasted_content id=\"39ec\">",
            "log line\n".repeat(400)
        );
        let prompt = format!("{paste}\n\nmake sure it works for agy cli");
        assert_eq!(prompt_title(&prompt), "make sure it works for agy cli");
        let record = prompt_record(&prompt);
        assert!(
            record.starts_with("make sure it works for agy cli\n\n[pasted]\nagy mcp list"),
            "{record}"
        );
        assert!(
            record.len() < 2_100,
            "the paste is shortened: {}",
            record.len()
        );

        // Only a paste: say so. A slash command: its name, not its markup.
        assert_eq!(
            prompt_title("<pasted_content id=\"1\">\nerror: boom\n</pasted_content id=\"1\">"),
            "Pasted: error: boom"
        );
        assert_eq!(
            prompt_title("<command-name>/review</command-name>\n<command-args>42</command-args>"),
            "/review"
        );
        // Ordinary text, including angle brackets mid-line, is unchanged.
        assert_eq!(
            prompt_title("Return Vec<String> here\nmore"),
            "Return Vec<String> here"
        );
        assert_eq!(prompt_record("plain"), "plain");
        let many =
            "<pasted_content id=\"x\">\nlog\n</pasted_content id=\"x\">\n".repeat(50) + "why?";
        assert!(
            prompt_record(&many).len() <= 2_500,
            "many pastes stay bounded"
        );
        assert_eq!(prompt_title(&many), "why?");

        // Half a private key in a paste does not take the question with it.
        let key = concat!(
            "<pasted_content id=\"1\">\n-----BEGIN PRI",
            "VATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASC\n</pasted_content id=\"1\">\nwhy is it refused?"
        );
        assert_eq!(prompt_title(key), "why is it refused?");
        assert_eq!(
            prompt_record(key),
            "why is it refused?\n\n[pasted]\n[REDACTED] (private key)"
        );
        // Code that looks for one is not one.
        let code = "<pasted_content id=\"1\">\nif pem.startswith(\"-----BEGIN PRIVATE KEY-----\"):\n    \
                    return False\n</pasted_content id=\"1\">\nwhy does this return False?";
        assert_eq!(prompt_title(code), "why does this return False?");
        assert_eq!(
            prompt_record(code),
            "why does this return False?\n\n[pasted]\n\
             if pem.startswith(\"-----BEGIN PRIVATE KEY-----\"):\n    return False"
        );

        assert!(is_automatic(
            "<task-notification>\n<status>completed</status>\n</task-notification>"
        ));
        assert!(is_automatic("  <system-reminder>x</system-reminder>"));
        assert!(is_automatic("<agent-message from=\"a1\">\ndone"));
        assert!(!is_automatic("why does <task-notification> show up?"));
    }

    #[tokio::test]
    async fn a_turn_keeps_the_users_words_and_skips_automatic_messages() {
        let (db, dir) = setup_test_env("claude_paste").await;
        let s = "s";
        let prompts = [
            format!(
                "<pasted_content id=\"a\">\n{}</pasted_content id=\"a\">\nfix the agy setup",
                "pasted line\n".repeat(500)
            ),
            "<task-notification>\n<status>completed</status>\n</task-notification>".to_string(),
        ];
        for prompt in &prompts {
            handle_hook(
                &db,
                "claude",
                "session-init",
                &claude(s, serde_json::json!({ "prompt": prompt })),
            )
            .await
            .unwrap();
            handle_hook(
                &db,
                "claude",
                "file-edit",
                &claude(
                    s,
                    serde_json::json!({
                        "tool_name": "Edit",
                        "tool_input": { "file_path": "/repo/src/setup.rs" }
                    }),
                ),
            )
            .await
            .unwrap();
        }
        handle_hook(
            &db,
            "claude",
            "summarize",
            &claude(s, serde_json::json!({ "last_assistant_message": "Done." })),
        )
        .await
        .unwrap();

        let events = db.get_recent_events(10).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "fix the agy setup");
        let kept = &events[0].metadata.as_ref().unwrap()["prompts"];
        assert_eq!(kept.as_array().unwrap().len(), 1, "{kept}");
        assert!(kept[0].as_str().unwrap().starts_with("fix the agy setup"));
        drop(db);
        cleanup_test_env(dir);
    }

    #[tokio::test]
    async fn a_claude_turn_without_edits_records_nothing() {
        let (db, dir) = setup_test_env("claude_chat").await;
        handle_hook(
            &db,
            "claude",
            "session-init",
            &claude(
                "s",
                serde_json::json!({
                    "prompt": "What does this function do?"
                }),
            ),
        )
        .await
        .unwrap();
        handle_hook(
            &db,
            "claude",
            "summarize",
            &claude(
                "s",
                serde_json::json!({
                    "last_assistant_message": "It parses the config."
                }),
            ),
        )
        .await
        .unwrap();
        assert_eq!(db.count_events().await.unwrap(), 0);
        drop(db);
        cleanup_test_env(dir);
    }

    /// A database that saves prompts, and a way to send Claude Code's hooks for
    /// the chat "s" to it. The folder comes last so that it is dropped last.
    async fn saving_db() -> (Db, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        db.config.embeddings_enabled = false;
        db.config.save_prompts = Some(true);
        (db, dir)
    }

    async fn ask(db: &Db, prompt: &str) -> String {
        let extra = serde_json::json!({ "prompt": prompt, "transcript_path": transcript(db) });
        handle_hook(db, "claude", "session-init", &claude("s", extra))
            .await
            .unwrap()
    }

    fn transcript(db: &Db) -> PathBuf {
        db.path().with_file_name("chat.jsonl")
    }

    /// Claude Code writes `text` into the transcript of the chat.
    fn write_transcript(db: &Db, role: &str, text: &str) {
        let entry = serde_json::json!({
            "type": role,
            "message": { "role": role, "content": [{ "type": "text", "text": text }] },
            "timestamp": Utc::now(),
        });
        let mut options = fs::OpenOptions::new();
        let mut file = options.create(true).append(true).open(transcript(db));
        writeln!(file.as_mut().unwrap(), "{entry}").unwrap();
    }

    async fn edit(db: &Db, file: &str) {
        let extra = serde_json::json!({ "tool_name": "Edit", "tool_input": { "file_path": file } });
        handle_hook(db, "claude", "file-edit", &claude("s", extra))
            .await
            .unwrap();
    }

    async fn stop(db: &Db, reply: &str) {
        let extra = serde_json::json!({ "last_assistant_message": reply });
        handle_hook(db, "claude", "summarize", &claude("s", extra))
            .await
            .unwrap();
    }

    /// The files, how many events, and the reply of the prompt `id`.
    async fn came_of(db: &Db, id: i64) -> (Vec<String>, usize, Option<String>) {
        let prompt = db.get_prompt(id).await.unwrap().unwrap();
        (prompt.files, prompt.events.len(), prompt.reply)
    }

    /// The same, to compare with.
    fn outcome(files: &[&str], events: usize, reply: &str) -> (Vec<String>, usize, Option<String>) {
        let files = files.iter().map(|file| file.to_string()).collect();
        let reply = Some(reply.to_owned()).filter(|reply| !reply.is_empty());
        (files, events, reply)
    }

    const NOTICE: &str = "<task-notification>\n<status>completed</status>\n</task-notification>";

    #[tokio::test]
    async fn every_prompt_is_saved_with_its_reply_if_the_user_wants_that() {
        let (db, _dir) = saving_db().await;
        ask(&db, "What does this function do?").await;
        let prompt = db.get_prompt(1).await.unwrap().unwrap();
        assert_eq!(prompt.text, "What does this function do?");
        assert_eq!(prompt.reply, None, "saved before the reply is there");
        stop(&db, "It parses the config.").await;
        let prompt = db.get_prompt(1).await.unwrap().unwrap();
        assert_eq!(prompt.reply.as_deref(), Some("It parses the config."));
        assert_eq!(prompt.tool, "claude-code");
        assert_eq!(db.count_events().await.unwrap(), 0, "a chat is no work");

        // Work gets an event as before, and the prompt points to it.
        ask(&db, "Rename it").await;
        edit(&db, "/repo/a.rs").await;
        stop(&db, "Renamed. The tests are still running.").await;
        let event = db.get_recent_events(1).await.unwrap()[0].id.unwrap();
        let prompt = db.get_prompt(2).await.unwrap().unwrap();
        assert_eq!(prompt.files, ["/repo/a.rs"]);
        assert_eq!(prompt.events, [event]);

        // Claude goes on by itself: that is not a new prompt.
        for report in [
            "<agent-message from=\"a\">\nall fine</agent-message>",
            NOTICE,
        ] {
            ask(&db, report).await;
        }
        edit(&db, "/repo/b.rs").await;
        stop(&db, "One test needed the new name.").await;
        ask(&db, NOTICE).await;
        stop(&db, "All pass.").await;
        assert_eq!(db.count_prompts().await.unwrap(), 2);
        let prompt = db.get_prompt(2).await.unwrap().unwrap();
        let reply = "Renamed. The tests are still running.\n\n[later]\nAll pass.";
        assert_eq!(prompt.reply.as_deref(), Some(reply));
        assert_eq!(prompt.files, ["/repo/a.rs", "/repo/b.rs"]);
        assert_eq!(prompt.events, [event, event + 1]);
    }

    /// Grok Build and Copilot run the hooks of Claude Code in a project, too.
    #[tokio::test]
    async fn work_belongs_to_the_tool_that_did_it() {
        let time = serde_json::json!("2026-12-24T05:00:00Z");
        // In a terminal, Grok Build has some names of its own.
        let grok =
            serde_json::json!({ "timestamp": time, "workspaceRoot": "/repo", "sessionId": "s" });
        let app = serde_json::json!({ "cursor_version": "3.9.1" });
        let copilot = serde_json::json!({ "timestamp": time });
        for (who, name, sent) in [
            ("grok-build", "Grok Build", grok.clone()),
            ("cursor", "Grok Build", app),
            ("copilot", "GitHub Copilot", copilot),
            ("claude-code", "Claude Code", serde_json::json!({})),
        ] {
            let (db, dir) = saving_db().await;
            let hook = async |event: &str, more: Value| {
                let mut input = sent.clone();
                let more = more.as_object().unwrap().clone();
                input.as_object_mut().unwrap().extend(more);
                let input = claude("s", input);
                handle_hook(&db, "claude", event, &input).await.unwrap();
            };
            let edit = serde_json::json!({ "tool_input": { "file_path": "/repo/a.rs" } });
            let reply = match who {
                "grok-build" => "lastAssistantMessage",
                _ => "last_assistant_message",
            };
            let reply = serde_json::json!({ reply: "Renamed it." });

            hook("session-init", serde_json::json!({ "prompt": "Rename it" })).await;
            hook("file-edit", edit.clone()).await;
            // Cuby says that Claude Code works on it.
            let is_shown = open_turns(dir.path()).len() == 1;
            assert_eq!(is_shown, who == "claude-code", "{who}");
            hook("summarize", reply.clone()).await;
            let event = db.get_recent_events(1).await.unwrap().remove(0);
            assert_eq!((&*event.tool, &*event.title), (who, "Rename it"));
            assert_eq!(event.summary.as_deref(), Some("Renamed it."), "{who}");
            let prompt = db.get_prompt(1).await.unwrap().unwrap();
            assert_eq!(prompt.tool, who);
            assert_eq!(prompt.reply.as_deref(), Some("Renamed it."), "{who}");

            // The hook with the prompt was not there yet.
            hook("file-edit", edit).await;
            hook("summarize", reply).await;
            let events = db.get_recent_events(5).await.unwrap();
            let title = format!("{name} edited 1 file(s)");
            assert!(events.iter().any(|event| event.title == title), "{title}");
        }

        // It goes on by itself when a workflow has ended, and says of an edit, too,
        // that did not work.
        let (db, _dir) = saving_db().await;
        for (event, more) in [
            (
                "session-init",
                serde_json::json!({ "promptId": "p1", "prompt": "Rename it" }),
            ),
            (
                "session-init",
                serde_json::json!({ "promptId": "workflow-completed-1-2", "prompt": "A background workflow stopped." }),
            ),
            (
                "file-edit",
                serde_json::json!({
                    "tool_input": { "file_path": "/repo/a.rs" },
                    "toolResult": { "type": "SearchReplace", "NoMatchesFound": {} },
                }),
            ),
            ("summarize", serde_json::json!({})),
        ] {
            let mut input = grok.clone();
            let more = more.as_object().unwrap().clone();
            input.as_object_mut().unwrap().extend(more);
            handle_hook(&db, "claude", event, &claude("s", input))
                .await
                .unwrap();
        }
        assert_eq!(db.count_prompts().await.unwrap(), 1);
        assert_eq!(db.count_events().await.unwrap(), 0);

        // What a subagent of Grok Build is asked is not the user's prompt.
        let (db, dir) = saving_db().await;
        let mut sent = grok;
        sent["subagentType"] = serde_json::json!("explore");
        sent["prompt"] = serde_json::json!("Look for the clock");
        sent["tool_input"] = serde_json::json!({ "file_path": "/repo/a.rs" });
        for event in ["session-init", "file-edit", "summarize"] {
            handle_hook(&db, "claude", event, &claude("sub", sent.clone()))
                .await
                .unwrap();
        }
        let kept = (
            db.count_prompts().await.unwrap(),
            db.count_events().await.unwrap(),
        );
        assert_eq!(kept, (0, 0));
        assert_eq!(open_turns(dir.path()), []);
    }

    #[tokio::test]
    async fn a_prompt_gets_what_was_done_after_it() {
        let (db, _dir) = saving_db().await;
        // The second one comes before the first edit: the work is for both.
        ask(&db, "Move the login check into middleware").await;
        ask(&db, "and keep the old tests").await;
        edit(&db, "/repo/a.rs").await;
        stop(&db, "Moved.").await;
        assert_eq!(came_of(&db, 1).await, outcome(&["/repo/a.rs"], 1, ""));
        assert_eq!(came_of(&db, 2).await, outcome(&["/repo/a.rs"], 1, "Moved."));

        // The user stops Claude after an edit, and only asks something.
        ask(&db, "Rewrite the parser").await;
        edit(&db, "/repo/parser.rs").await;
        ask(&db, "What does the lexer return?").await;
        stop(&db, "Tokens.").await;
        assert_eq!(came_of(&db, 3).await, outcome(&["/repo/parser.rs"], 1, ""));
        assert_eq!(came_of(&db, 4).await, outcome(&[], 0, "Tokens."));

        // An agent in the background goes on after the reply.
        ask(&db, "Let an agent port the tests").await;
        stop(&db, "It has started.").await;
        edit(&db, "/repo/one.rs").await;
        ask(&db, "How long does it take?").await;
        edit(&db, "/repo/two.rs").await;
        stop(&db, "A minute.").await;
        let started = outcome(&["/repo/one.rs"], 1, "It has started.");
        assert_eq!(came_of(&db, 5).await, started);
        assert_eq!(
            came_of(&db, 6).await,
            outcome(&["/repo/two.rs"], 1, "A minute.")
        );
        assert_eq!(db.count_events().await.unwrap(), 3);
    }

    #[tokio::test]
    async fn an_event_names_the_saved_prompts_that_it_holds() {
        let (mut db, _dir) = saving_db().await;
        // The question is in the event, although it led to no change.
        ask(&db, "Rewrite the parser").await;
        edit(&db, "/repo/parser.rs").await;
        ask(&db, "What does the lexer return?").await;
        stop(&db, "Tokens.").await;
        // The same words again and again, once without a change.
        for file in [Some("/repo/a.rs"), None, Some("/repo/b.rs")] {
            ask(&db, "continue").await;
            if let Some(file) = file {
                edit(&db, file).await;
            }
            stop(&db, "Done.").await;
        }
        for (id, events) in [(1, &[1][..]), (2, &[1]), (3, &[2]), (4, &[]), (5, &[3])] {
            let found = db.events_with_prompts(Some(&[id])).await.unwrap();
            assert_eq!(found, events, "p{id}");
        }
        assert_eq!(db.events_with_prompts(None).await.unwrap(), [1, 2, 3]);

        db.config.save_prompts = None;
        ask(&db, "continue").await;
        edit(&db, "/repo/c.rs").await;
        stop(&db, "Done.").await;
        let event = &db.get_recent_events(1).await.unwrap()[0];
        let expected = serde_json::json!({ "prompts": ["continue"] });
        assert_eq!(event.metadata.as_ref(), Some(&expected));
    }

    #[tokio::test]
    async fn nothing_more_comes_of_a_prompt_that_was_stopped() {
        let (db, _dir) = saving_db().await;
        write_transcript(&db, "assistant", &"é".repeat(3 << 20));
        ask(&db, "Migrate to Postgres").await;
        write_transcript(&db, "user", "[Request interrupted by user]");
        ask(&db, "Fix the typo in the README").await;
        edit(&db, "/repo/README.md").await;
        write_transcript(&db, "user", "[Request interrupted by user for tool use]");
        ask(&db, "Fix the parser").await;
        edit(&db, "/repo/parser.rs").await;
        // Claude still works on this one when the next one comes.
        for role in ["assistant", "user"] {
            write_transcript(&db, role, "What is [Request interrupted by user]?");
        }
        write_transcript(&db, "assistant", "[Request interrupted by user] is a note.");
        ask(&db, "and the lexer").await;
        edit(&db, "/repo/lexer.rs").await;
        stop(&db, "Both are fixed.").await;
        let parser = ["/repo/parser.rs", "/repo/lexer.rs"];
        for (id, expected) in [
            (1, outcome(&[], 0, "")),
            (2, outcome(&["/repo/README.md"], 1, "")),
            (3, outcome(&parser, 1, "")),
            (4, outcome(&["/repo/lexer.rs"], 1, "Both are fixed.")),
        ] {
            assert_eq!(came_of(&db, id).await, expected, "p{id}");
        }
    }

    /// Wait until a file that changes now gets a later time than all before. On
    /// Windows, that clock has steps of 16 ms.
    async fn later() {
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    /// The file with the turn in the chat of these tests.
    fn open_turn(db: &Db) -> PathBuf {
        let sessions = fs::read_dir(db.path().with_file_name("sessions")).unwrap();
        let mut files = sessions.flatten().map(|file| file.path());
        let is_turn = |file: &PathBuf| file.to_string_lossy().contains(TURN);
        files.find(is_turn).unwrap()
    }

    fn set_time(file: &Path, at: SystemTime) {
        let file = fs::File::options().write(true).open(file).unwrap();
        file.set_modified(at).unwrap();
    }

    #[tokio::test]
    async fn an_open_turn_shows_what_claude_is_doing() {
        let (mut db, dir) = saving_db().await;
        let turns = || open_turns(dir.path());
        let only = || {
            let mut turns = turns();
            assert_eq!(turns.len(), 1, "{turns:?}");
            turns.remove(0)
        };
        assert_eq!(turns(), []);
        // Whether prompts are saved makes no difference.
        for saves in [true, false] {
            db.config.save_prompts = Some(saves);
            write_transcript(&db, "user", "Fix the login");
            ask(&db, "Fix the login").await;
            let turn = only();
            assert_eq!(turn.title.as_deref(), Some("Fix the login"));
            assert!(turn.is_working && turn.files.is_empty());
            edit(&db, "/repo/login.rs").await;
            edit(&db, "/repo/session.rs").await;
            edit(&db, "/repo/login.rs").await;
            assert_eq!(only().files, ["/repo/login.rs", "/repo/session.rs"]);

            write_transcript(&db, "user", "[Request interrupted by user]");
            assert!(!only().is_working, "the user stopped it");
            later().await;
            edit(&db, "/repo/login.rs").await;
            assert!(!only().is_working, "that hook was still running");
            set_time(&open_turn(&db), SystemTime::now() + Duration::from_secs(6));
            assert!(only().is_working, "an agent in the background goes on");
            ask(&db, "And the logout").await;
            assert!(only().is_working, "that was before this prompt");

            stop(&db, "Both work now.").await;
            assert_eq!(turns(), []);
        }

        // An agent in the background goes on after the end of the turn…
        edit(&db, "/repo/logout.rs").await;
        let turn = only();
        assert_eq!((turn.title, turn.is_working), (None, true));
        // …and work in another chat is a turn of its own, here the latest.
        later().await;
        let other = serde_json::json!({ "prompt": "Is Redis up?" });
        handle_hook(&db, "claude", "session-init", &claude("t", other))
            .await
            .unwrap();
        let turns = turns();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].title.as_deref(), Some("Is Redis up?"));
        assert_ne!(turns[0].chat, turns[1].chat);
    }

    #[tokio::test]
    async fn claude_does_not_work_on_when_nothing_is_heard_from_it() {
        let (db, dir) = saving_db().await;
        write_transcript(&db, "user", "Fix the login");
        ask(&db, "Fix the login").await;
        let is_working = || open_turns(dir.path())[0].is_working;
        let age = |file: &Path, minutes: u64| {
            set_time(file, SystemTime::now() - Duration::from_secs(minutes * 60));
        };
        // It thinks, or runs something, without an edit.
        age(&open_turn(&db), 30);
        assert!(is_working());
        age(&transcript(&db), 9);
        assert!(is_working());
        // Its window was closed.
        age(&transcript(&db), 11);
        assert!(!is_working());
    }

    #[tokio::test]
    async fn a_late_reply_does_not_go_to_a_prompt_of_another_chat() {
        let (lost, lost_dir) = saving_db().await;
        ask(&lost, "Run the tests").await;
        stop(&lost, "They run in the background.").await;
        // The database is replaced, and there p1 is a prompt of another chat.
        let (db, dir) = saving_db().await;
        let other = claude("t", serde_json::json!({ "prompt": "Is Redis up?" }));
        handle_hook(&db, "claude", "session-init", &other)
            .await
            .unwrap();
        for file in fs::read_dir(lost_dir.path().join("sessions")).unwrap() {
            let file = file.unwrap();
            let to = dir.path().join("sessions").join(file.file_name());
            fs::copy(file.path(), to).unwrap();
        }
        edit(&db, "/repo/a.rs").await;
        stop(&db, "They pass now.").await;
        assert_eq!(db.count_events().await.unwrap(), 1);
        assert_eq!(came_of(&db, 1).await, outcome(&[], 0, ""));
    }

    #[tokio::test]
    async fn nothing_goes_to_an_older_prompt() {
        let (mut db, _dir) = saving_db().await;
        ask(&db, "One").await;
        stop(&db, "First.").await;
        ask(&db, "Two").await;
        stop(&db, "Second.").await;
        // The latest one is deleted while a task of it still runs.
        db.delete_prompts(Some(&[2])).await.unwrap();
        edit(&db, "/repo/b.rs").await;
        stop(&db, "The task is done.").await;
        assert_eq!(came_of(&db, 1).await, outcome(&[], 0, "First."));

        // The latest one was not saved.
        ask(&db, "Refactor the parser").await;
        edit(&db, "/repo/parser.rs").await;
        db.config.save_prompts = Some(false);
        ask(&db, "Stop, explain it first").await;
        db.config.save_prompts = Some(true);
        stop(&db, "It works like this.").await;
        edit(&db, "/repo/c.rs").await;
        stop(&db, "And this is an example.").await;
        assert_eq!(came_of(&db, 3).await, outcome(&["/repo/parser.rs"], 1, ""));
        assert_eq!(db.count_prompts().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn a_prompt_keeps_the_reply_if_the_event_cannot_be_recorded() {
        let (db, _dir) = saving_db().await;
        ask(&db, "Create it").await;
        let file = format!("/repo/{}.rs", "x".repeat(600));
        edit(&db, &file).await;
        let input = claude(
            "s",
            serde_json::json!({ "last_assistant_message": "Created." }),
        );
        let result = handle_hook(&db, "claude", "summarize", &input).await;
        assert!(result.is_err(), "the hook says what went wrong");
        assert_eq!(db.count_events().await.unwrap(), 0);
        assert_eq!(came_of(&db, 1).await, outcome(&[&file], 0, "Created."));
    }

    #[tokio::test]
    async fn a_finished_turn_leaves_no_text_behind() {
        let (mut db, dir) = saving_db().await;
        let left = || {
            let files = fs::read_dir(dir.path().join("sessions")).unwrap();
            files
                .map(|file| fs::read_to_string(file.unwrap().path()).unwrap())
                .filter(|text| text.contains("\"saved\""))
                .collect::<Vec<_>>()
        };
        ask(&db, "Find the flamingo").await;
        assert!(left()[0].contains("flamingo"));
        stop(&db, "Here it is.").await;
        assert_eq!(left().len(), 1, "for what Claude does by itself");
        assert!(!left()[0].contains("flamingo"), "{:?}", left());

        db.config.save_prompts = None;
        ask(&db, "Find the flamingo again").await;
        stop(&db, "Here it is.").await;
        assert_eq!(left(), [""; 0]);
    }

    #[tokio::test]
    async fn a_prompt_that_claude_never_finished_is_kept() {
        let (db, _dir) = saving_db().await;
        ask(&db, "Try the other parser").await;
        ask(&db, "No, stop, keep this one").await;
        stop(&db, "Kept.").await;
        let prompts = db.prompts("", 10).await.unwrap();
        let prompts: Vec<_> = prompts
            .iter()
            .map(|p| (p.text.as_str(), p.reply.as_deref()))
            .collect();
        assert_eq!(
            prompts,
            [
                ("No, stop, keep this one", Some("Kept.")),
                ("Try the other parser", None)
            ]
        );
    }

    #[tokio::test]
    async fn prompts_are_not_saved_without_a_yes() {
        let (mut db, _dir) = saving_db().await;
        ask(&db, "One").await;
        for setting in [None, Some(false)] {
            db.config.save_prompts = setting;
            ask(&db, "Two").await;
        }
        // Turned on in the middle: this reply is not an answer to "One".
        db.config.save_prompts = Some(true);
        stop(&db, "Done with two.").await;
        assert_eq!(db.count_prompts().await.unwrap(), 1);
        assert_eq!(db.get_prompt(1).await.unwrap().unwrap().reply, None);
    }

    #[tokio::test]
    async fn an_automatic_message_neither_ends_a_turn_nor_gets_history() {
        let (db, _dir) = saving_db().await;
        let earlier = "task-notification: build finished";
        let [tool, kind, title] = ["cli", "note", earlier].map(String::from);
        let event = Event::new(tool, kind, title, None, None, None)
            .with_branch(crate::git::get_current_branch_normalized());
        db.insert_event(&event).await.unwrap();
        let prompt = "task-notification build finished";
        assert!(ask(&db, prompt).await.contains(earlier));

        let notice = "<task-notification> build finished </task-notification>";
        let answer = ask(&db, notice).await;
        assert!(!answer.contains(earlier), "{answer}");
        edit(&db, "/repo/a.rs").await;
        stop(&db, "Done.").await;
        let event = &db.get_recent_events(1).await.unwrap()[0];
        assert_eq!(event.title, prompt);
    }

    #[tokio::test]
    async fn turns_that_an_older_traz_kept_are_cleaned() {
        let key = concat!("AK", "IAIOSFODNN7EXAMPLE");
        let (db, dir) = saving_db().await;
        let sessions = dir.path().join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let old = sessions.join("claude_turn_61.json");
        let text = format!(
            r#"{{"prompts":["use {key}","go on with bluewhale"],"title":"use {key}","files":["a/bluewhale.rs"],"root":null,"saved":[{{"uuid":null,"asked_at":"2026-12-20T10:00:00Z","files":["b/bluewhale.rs"],"ended":false}}]}}"#
        );
        fs::write(&old, &text).unwrap();
        set_time(&old, SystemTime::now() - Duration::from_secs(3 * 24 * 3600));
        let time = fs::metadata(&old).unwrap().modified().unwrap();
        let cut = sessions.join(".claude_turn_62.json.traz-tmp");
        fs::write(&cut, &text[..50]).unwrap();
        let clean = sessions.join("claude_turn_63.json");
        fs::write(&clean, r#"{ "prompts": ["hi"], "files": [] }"#).unwrap();
        let other = sessions.join("6d61696e.json");
        fs::write(&other, key).unwrap();

        let none = ExactTexts::default();
        assert_eq!(clean_open_turns(dir.path(), &none, false).unwrap(), 2);
        assert_eq!(fs::read_to_string(&old).unwrap(), text);
        assert_eq!(clean_open_turns(dir.path(), &none, true).unwrap(), 2);
        for file in [&old, &cut] {
            let text = fs::read_to_string(file).unwrap();
            assert!(!text.contains(key) && text.contains("[REDACTED]"), "{text}");
        }
        let turn: ClaudeTurn = serde_json::from_str(&fs::read_to_string(&old).unwrap()).unwrap();
        assert_eq!(turn.prompts, ["use [REDACTED]", "go on with bluewhale"]);
        assert_eq!(turn.files, ["a/bluewhale.rs"]);
        assert_eq!(turn.saved[0].files, ["b/bluewhale.rs"]);
        // It does not look as if Claude had just worked on it.
        assert_eq!(fs::metadata(&old).unwrap().modified().unwrap(), time);
        // Without a secret, and not a turn.
        assert!(fs::read_to_string(&clean).unwrap().starts_with("{ "));
        assert_eq!(fs::read_to_string(&other).unwrap(), key);

        let exact = ExactTexts::from_lines("bluewhale").unwrap();
        assert_eq!(clean_open_turns(dir.path(), &exact, true).unwrap(), 1);
        let turn = fs::read_to_string(&old).unwrap();
        assert!(!turn.contains("bluewhale"), "{turn}");
        assert_eq!(clean_open_turns(dir.path(), &exact, true).unwrap(), 0);
        let nowhere = dir.path().join("nowhere");
        assert_eq!(clean_open_turns(&nowhere, &none, true).unwrap(), 0);
        drop(db);
    }

    #[tokio::test]
    async fn a_secret_in_a_prompt_is_not_written_anywhere() {
        let (db, dir) = saving_db().await;
        let key = format!("ghp_{}", "a1B2".repeat(9));
        ask(&db, &format!("Use {key} for the upload")).await;
        let files = fs::read_dir(dir.path().join("sessions")).unwrap();
        let mut texts: Vec<String> = files
            .map(|file| fs::read_to_string(file.unwrap().path()).unwrap())
            .collect();
        assert!(texts.iter().any(|t| t.contains("[REDACTED]")), "{texts:?}");
        texts.push(db.get_prompt(1).await.unwrap().unwrap().text);
        assert!(texts.iter().all(|t| !t.contains("ghp_")), "{texts:?}");
    }

    #[tokio::test]
    async fn sessions_are_kept_apart_and_an_unfinished_turn_carries_over() {
        let (db, dir) = setup_test_env("claude_sessions").await;
        let edit = |file: &str| serde_json::json!({ "tool_name": "Write", "tool_input": { "file_path": file, "content": "" } });
        handle_hook(
            &db,
            "claude",
            "session-init",
            &claude("a", serde_json::json!({ "prompt": "Task A" })),
        )
        .await
        .unwrap();
        handle_hook(
            &db,
            "claude",
            "session-init",
            &claude("b", serde_json::json!({ "prompt": "Task B" })),
        )
        .await
        .unwrap();
        handle_hook(&db, "claude", "file-edit", &claude("a", edit("/x/a.rs")))
            .await
            .unwrap();
        handle_hook(&db, "claude", "file-edit", &claude("b", edit("/x/b.rs")))
            .await
            .unwrap();
        // Session a is interrupted (no Stop) and the user carries on.
        handle_hook(
            &db,
            "claude",
            "session-init",
            &claude("a", serde_json::json!({ "prompt": "Also do A2" })),
        )
        .await
        .unwrap();
        handle_hook(&db, "claude", "file-edit", &claude("a", edit("/x/a2.rs")))
            .await
            .unwrap();
        handle_hook(
            &db,
            "claude",
            "summarize",
            &claude("a", serde_json::json!({})),
        )
        .await
        .unwrap();
        handle_hook(
            &db,
            "claude",
            "summarize",
            &claude("b", serde_json::json!({})),
        )
        .await
        .unwrap();

        let mut events = db.get_recent_events(10).await.unwrap();
        events.sort_by_key(|e| e.title.clone());
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].title, "Task A");
        assert_eq!(
            events[0].files.as_ref().unwrap().len(),
            2,
            "both prompts' edits"
        );
        assert_eq!(
            events[0].metadata.as_ref().unwrap()["prompts"][1],
            "Also do A2"
        );
        assert_eq!(events[1].title, "Task B");
        assert_eq!(events[1].files.as_deref().unwrap(), ["/x/b.rs".to_string()]);
        drop(db);
        cleanup_test_env(dir);
    }

    #[test]
    fn paths_are_made_relative_to_the_repository() {
        assert_eq!(relative_to("/repo/src/a.rs", Some("/repo")), "src/a.rs");
        assert_eq!(
            relative_to(r"C:\work\shop\src\a.rs", Some("C:/work/shop")),
            "src/a.rs"
        );
        assert_eq!(
            relative_to("/repository2/a.rs", Some("/repo")),
            "/repository2/a.rs"
        );
        assert_eq!(relative_to("/elsewhere/a.rs", None), "/elsewhere/a.rs");
        assert_eq!(first_line("\n  Fix it  \nmore", 160), "Fix it");
        assert_eq!(first_line(&"x".repeat(200), 10).chars().count(), 10);
    }

    fn git(repo: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Make a repository at `repo`, with the file a.txt in its only commit.
    fn make_repo(repo: &Path) {
        fs::create_dir_all(repo).unwrap();
        fs::write(repo.join("a.txt"), "one\n").unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Dev"],
            &["config", "user.email", "dev@example.com"],
            &["config", "commit.gpgsign", "false"],
            &["add", "a.txt"],
            &["commit", "-q", "-m", "first"],
        ] {
            git(repo, args);
        }
    }

    #[tokio::test]
    async fn work_that_is_done_while_a_turn_is_recorded_is_not_lost() {
        let (db, dir) = saving_db().await;
        let repo = dir.path().join("repo");
        make_repo(&repo);
        // While git makes the diff, this shows what the hook of an agent in the
        // background would find and add to.
        let look = "cat ../sessions/claude_turn_* > ../found; cat";
        git(&repo, &["config", "filter.look.clean", look]);
        fs::write(repo.join(".gitattributes"), "a.txt filter=look\n").unwrap();
        fs::write(repo.join("a.txt"), "two\n").unwrap();

        ask(&db, "Change it").await;
        let tool_input = serde_json::json!({ "file_path": repo.join("a.txt") });
        let mut extra = serde_json::json!({ "cwd": repo, "tool_input": tool_input });
        extra["tool_name"] = "Edit".into();
        handle_hook(&db, "claude", "file-edit", &claude("s", extra))
            .await
            .unwrap();
        stop(&db, "Changed.").await;
        assert_eq!(came_of(&db, 1).await, outcome(&["a.txt"], 1, "Changed."));
        let found = fs::read_to_string(dir.path().join("found")).unwrap();
        let found: ClaudeTurn = serde_json::from_str(&found).unwrap();
        assert!(found.files.is_empty() && found.prompts.is_empty());
        assert_eq!(found.saved.len(), 1);
    }

    #[tokio::test]
    async fn a_turn_diff_includes_new_files_and_ignores_files_outside_the_repo() {
        let (db, dir) = setup_test_env("claude_diff").await;
        let repo = dir.join("repo");
        make_repo(&repo);
        // Claude edits a tracked file, writes a new one, and updates its
        // own plan file outside the repository.
        fs::write(repo.join("a.txt"), "two\n").unwrap();
        fs::write(repo.join("new.rs"), "fn added() {}\n").unwrap();
        let plan = dir.join("plans").join("p.md");
        fs::create_dir_all(plan.parent().unwrap()).unwrap();
        fs::write(&plan, "plan").unwrap();

        let input = |extra: serde_json::Value| {
            let mut v = serde_json::json!({ "session_id": "s-diff", "cwd": repo });
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            v.to_string()
        };
        handle_hook(
            &db,
            "claude",
            "session-init",
            &input(serde_json::json!({ "prompt": "Add it" })),
        )
        .await
        .unwrap();
        for file in [repo.join("a.txt"), repo.join("new.rs"), plan] {
            let edit =
                serde_json::json!({ "tool_name": "Write", "tool_input": { "file_path": file } });
            handle_hook(&db, "claude", "file-edit", &input(edit))
                .await
                .unwrap();
        }
        handle_hook(
            &db,
            "claude",
            "summarize",
            &input(serde_json::json!({ "last_assistant_message": "Done." })),
        )
        .await
        .unwrap();

        let events = db.get_recent_events(5).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].files.as_deref().unwrap(),
            ["a.txt".to_string(), "new.rs".to_string()]
        );
        let diff = events[0].diff.as_deref().unwrap();
        assert!(diff.contains("+two"), "{diff}");
        assert!(
            diff.contains("+fn added() {}"),
            "new files are in the diff: {diff}"
        );
        drop(db);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_through_a_link_or_short_name_are_still_inside_the_repo() {
        let base = std::env::temp_dir().join(format!("traz_rel_{}", uuid::Uuid::new_v4()));
        let repo = base.join("repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/a.rs"), "").unwrap();
        let canonical = fs::canonicalize(&repo).unwrap();
        let root = canonical.to_string_lossy().replace('\\', "/");
        // The edited file named by a spelling of the path that differs
        // from the root's canonical form.
        let file = repo.join("src").join("a.rs");
        assert_eq!(
            relative_in_repo(&file.to_string_lossy(), Some(&root)),
            "src/a.rs"
        );
        let outside = base.join("other.rs");
        fs::write(&outside, "").unwrap();
        assert!(
            Path::new(&relative_in_repo(&outside.to_string_lossy(), Some(&root))).is_absolute()
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn other_tools_keep_one_event_per_edit() {
        let (db, dir) = setup_test_env("cursor_edit").await;
        let payload = r#"{"conversation_id":"c","file_path":"/r/a.rs","edits":[]}"#;
        handle_hook(&db, "cursor", "file-edit", payload)
            .await
            .unwrap();
        let events = db.get_recent_events(5).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Modified file: /r/a.rs");
        drop(db);
        cleanup_test_env(dir);
    }
}
