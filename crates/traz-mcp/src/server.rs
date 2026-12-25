use anyhow::Result;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use traz_core::Event;
use traz_core::note::parse_note_id;
use traz_core::prompt::parse_prompt_id;
use traz_db::Db;
use traz_integrations::boot::{self, Boot};
use traz_integrations::live::Others;

use crate::arguments::{self, Arguments, marks, nothing_changed};
use crate::protocol::{self, refusal};
use crate::session::McpSession;
use crate::{active, notes, prompts, search, show};

#[allow(dead_code)]
const STABLE_TOOLS: &[&str] = &[
    "traz_boot",
    "traz_recent",
    "traz_search",
    "traz_add",
    "traz_context",
    "traz_stats",
    "traz_checkpoint",
    "traz_rollback",
    "traz_rollup",
    "traz_recap",
    "traz_show",
    "traz_diff",
    "traz_notes",
    "traz_save_note",
];

/// Maximum line length accepted from stdin (10 MB).
const MAX_LINE_LEN: usize = 10 * 1024 * 1024;

/// What `format` can be.
pub(crate) const FORMATS: [&str; 3] = ["markdown", "dense", "toon"];

/// The types that agents are told to give their events. Others are allowed.
const EVENT_TYPES: [&str; 8] = [
    "bug_fix", "refactor", "feature", "decision", "debug", "test", "deploy", "revert",
];

/// Run the MCP (Model Context Protocol) stdio server. `notice` is something
/// that the agent should know from the start.
pub async fn run_mcp_server(db: Arc<Db>, notice: Option<String>) -> Result<()> {
    eprintln!("🚀 traz MCP server is running and listening on stdio.");
    eprintln!("   (Note: this mode is for AI clients. Press Ctrl+C to exit.)");

    let experimental = std::env::var("TRAZ_EXPERIMENTAL").unwrap_or_default() == "1";
    let mut session = McpSession::from_env(experimental);
    session.live = active::Live::of(&db.config);
    if experimental {
        eprintln!(
            "[traz] experimental MCP tools enabled (traz_timeline, traz_delete, traz_compress). These may change in v0.2."
        );
    }

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());

    loop {
        let mut line_buf = Vec::new();
        let mut current_len = 0;
        let mut eof = false;

        loop {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                eof = true;
                break;
            }

            let (done, used) = match available.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    line_buf.extend_from_slice(&available[..=i]);
                    (true, i + 1)
                }
                None => {
                    line_buf.extend_from_slice(available);
                    (false, available.len())
                }
            };
            reader.consume(used);
            current_len += used;

            if current_len > MAX_LINE_LEN {
                break;
            }
            if done {
                break;
            }
        }

        if eof && line_buf.is_empty() {
            break;
        }

        if current_len > MAX_LINE_LEN {
            // Discard the rest of the malicious line until newline
            loop {
                let available = reader.fill_buf()?;
                if available.is_empty() {
                    break;
                }
                let (done, used) = match available.iter().position(|&b| b == b'\n') {
                    Some(i) => (true, i + 1),
                    None => (false, available.len()),
                };
                reader.consume(used);
                if done {
                    break;
                }
            }
            let err_resp = refusal(&Value::Null, -32600, "Request too large");
            writeln!(stdout, "{}", serde_json::to_string(&err_resp)?)?;
            stdout.flush()?;
            continue;
        }

        let line = String::from_utf8_lossy(&line_buf);
        if line.trim().is_empty() {
            continue;
        }

        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => protocol::answer(&db, &mut session, notice.as_deref(), &message).await,
            Err(e) => Some(refusal(&Value::Null, -32700, &format!("Parse error: {e}"))),
        };
        if let Some(answer) = answer {
            writeln!(stdout, "{}", serde_json::to_string(&answer)?)?;
            stdout.flush()?;
        }
    }

    Ok(())
}

/// Record the client identity sent in `initialize` and log it to stderr, with the
/// version of MCP that is used from now on.
pub(crate) fn handle_initialize(
    session: &mut McpSession,
    params: Option<&Value>,
    protocol: &'static str,
) {
    let client = session.record_initialize(params).cloned();
    match (client, session.session_tool()) {
        (Some(client), Some(owner)) => tracing::info!(
            client = %client.name,
            version = client.version.as_deref().unwrap_or("?"),
            protocol,
            owner,
            "MCP client connected; events from this session are recorded as '{}'",
            owner
        ),
        (None, Some(owner)) => tracing::info!(
            protocol,
            owner,
            "MCP client sent no clientInfo.name; events from this session are recorded as '{}'",
            owner
        ),
        (_, None) => tracing::warn!(
            protocol,
            "MCP client sent no clientInfo.name; events will use the tool argument or '{}'",
            crate::session::UNKNOWN_TOOL
        ),
    }
}

/// The tools this server offers with the settings of this project.
pub(crate) fn offered_tools(db: &Db, session: &McpSession) -> Value {
    let mut tools = build_tool_definitions(session.experimental, db.config.confirm_above);
    if let Some(tools) = tools.as_array_mut() {
        if session.live.is_some() {
            tools.push(active::definition());
        }
        if db.config.saves_prompts() {
            tools.push(prompts::definition());
        }
        for tool in tools {
            tool["annotations"] = marks(tool["name"].as_str().unwrap_or_default());
        }
    }
    tools
}

/// The tools that do not depend on a setting. `confirm_above` is how many events
/// a call may delete without `confirm: true`.
fn build_tool_definitions(experimental: bool, confirm_above: usize) -> Value {
    let dry_run = json!({
        "type": "boolean",
        "description": "true: only list the events that would be deleted, without deleting them"
    });
    let confirm = json!({
        "type": "boolean",
        "description": format!("Must be true to delete more than {confirm_above} events")
    });
    let mut tools = vec![
        json!({
            "name": "traz_boot",
            "description": "Call this once at the start of a chat, before you change anything. In about 400 tokens it says whether your files are behind the remote branch as of the last fetch, which other coding agents are at work in this project, where the work stopped (the latest checkpoint), what was done last, and how many internal notes are open. It only reads: it never fetches or pulls.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "max_tokens": { "type": "integer", "minimum": 1, "description": "Optional token budget (default 400). What you should check first is always shown." }
                }
            },
            // Claude Code hides the tools of a server until the agent looks for
            // one. This is the call that a chat starts with.
            "_meta": { "anthropic/alwaysLoad": true }
        }),
        json!({
            "name": "traz_recent",
            "description": "Get recent engineering events from the traz local timeline, the newest first. At the start of a chat, call traz_boot first: it also finds a checkpoint that is older than these. Supports token-optimized output: pass format='dense' to get ~50-70% fewer tokens.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "description": "Number of events to retrieve (default 10, max 100)" },
                    "format": { "type": "string", "enum": FORMATS, "description": "Output format: 'markdown' (default, human-readable prose), 'dense' (AI-optimized, ~50-70% fewer tokens), or 'toon' (TOON encoding, maximally token-efficient)" },
                    "max_tokens": { "type": "integer", "minimum": 1, "description": "Optional token budget. Output is truncated to fit within this many tokens." },
                    "deduplicate": { "type": "boolean", "description": "Merge near-duplicate events to save tokens (default false)" },
                    "tool": search::of_tool(),
                    "agent_id": search::of_agent()
                }
            }
        }),
        search::definition(),
        json!({
            "name": "traz_add",
            "description": "Add a new engineering event to the traz timeline. Use this to record bug fixes, refactors, decisions, or any context worth preserving.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool":    { "type": "string", "description": "Name of your AI tool. Optional: traz records the MCP client's own name from initialize, and only uses this when the client sent none." },
                    "type":    { "type": "string", "description": format!("Event category: {}", EVENT_TYPES.join(", ")) },
                    "title":   { "type": "string", "description": "One line under 100 characters saying what was done, e.g. \"Fix token refresh race\". Put details in summary." },
                    "summary": { "type": "string", "description": "1-3 sentences: what changed and why, and anything the next person should know" },
                    "files":   { "type": "array", "items": { "type": "string" }, "description": "The files changed (paths relative to the project root)" },
                    "diff":    { "type": "string", "description": "Unified diff or patch content for this change" },
                    "agent_id": { "type": "string", "description": "Optional identifier for the subagent making the change" },
                    "tags":    { "type": "array", "items": { "type": "string" }, "description": "Short labels to find the event by, e.g. [\"auth\", \"windows\"]. traz_search can filter by one." },
                    "session_id": { "type": "string", "description": "Optional ID of the chat or task that the event belongs to" },
                    "supersedes": { "type": "integer", "minimum": 1, "description": "ID of the earlier event that this one replaces, e.g. a decision that has changed. Both are kept." }
                },
                "required": ["type", "title"]
            }
        }),
        json!({
            "name": "traz_context",
            "description": "Get a structured summary of recent activity, optimized for AI agent consumption. Provide a 'query' to retrieve only relevant context via RAG. Use format='dense' for ~50-70% token savings, and max_tokens to enforce a budget. If you are starting a fresh chat to reset context bloat, use this to instantly regain your bearing without reading old conversation history.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional search query to fetch only context relevant to your current task." },
                    "limit": { "type": "integer", "minimum": 1, "description": "Number of recent events to include (default 10)" },
                    "format": { "type": "string", "enum": FORMATS, "description": "Output format: 'markdown' (default, human-readable prose), 'dense' (AI-optimized, ~50-70% fewer tokens), or 'toon' (TOON encoding, maximally token-efficient)" },
                    "max_tokens": { "type": "integer", "minimum": 1, "description": "Optional token budget. Output is automatically truncated to fit, using progressive detail reduction." },
                    "deduplicate": { "type": "boolean", "description": "Merge near-duplicate events to save tokens (default false). Uses Jaccard similarity on titles." },
                    "tool": search::of_tool(),
                    "agent_id": search::of_agent()
                }
            }
        }),
        json!({
            "name": "traz_stats",
            "description": "Get which memory (database file) is in use, the number of events, and the events of each tool.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "traz_checkpoint",
            "description": "When your AI chat gets too long, context bloats and performance drops. Call this tool to generate a 'Checkpoint' event summarizing all progress and current state. Then ask the user to start a fresh chat and read this checkpoint. This resets your context window.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "A dense summary of what was accomplished, what failed, and exact next steps." },
                    "agent_id": { "type": "string", "description": "Optional identifier for the subagent that owns this checkpoint" }
                },
                "required": ["summary"]
            }
        }),
        json!({
            "name": "traz_rollback",
            "description": "Roll back your own memory to your last checkpoint on the current branch. Use this if you realize you've gone down a wrong path and want to 'forget' recent memory clutter. Only events this client (or the given subagent) wrote after its own latest traz_checkpoint are deleted: other clients' and other agents' events, other branches and all checkpoints are kept.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent_id": {
                        "type": "string",
                        "description": "Optional subagent to roll back, matching the agent_id its traz_checkpoint used. Omit to roll back the main agent."
                    },
                    "dry_run": dry_run,
                    "confirm": confirm
                },
                "required": []
            }
        }),
        json!({
            "name": "traz_rollup",
            "description": "Roll up one of your own subagents' memory into a single summary event, deleting that subagent's granular episodic memory on the current branch to keep the main context window clean. Only this client's subagent is affected: other clients' events, other agents' events, other branches and all checkpoints are kept.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent_id": {
                        "type": "string",
                        "description": "The ID of the subagent to rollup."
                    },
                    "summary": {
                        "type": "string",
                        "description": "A high-level summary of what the subagent accomplished. Required unless dry_run is true."
                    },
                    "dry_run": dry_run,
                    "confirm": confirm
                },
                "required": ["agent_id"]
            }
        }),
        json!({
            "name": "traz_recap",
            "description": "Get a time-bounded summary of recent engineering activity. Perfect for morning standups or quick 'what happened recently?' context. Returns events from the last N hours in a clean, human-readable format. Token-efficient by design.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "hours": { "type": "integer", "minimum": 1, "description": "Number of hours to look back (default 24, max 168=1week)" },
                    "tool": search::of_tool(),
                    "agent_id": search::of_agent(),
                    "format": { "type": "string", "enum": FORMATS, "description": "Output format: 'markdown' (default, human-readable prose), 'dense' (AI-optimized, ~50-70% fewer tokens), or 'toon' (TOON encoding, maximally token-efficient)" }
                }
            }
        }),
    ];
    tools.extend(show::definitions());
    tools.extend(notes::definitions());

    if experimental {
        tools.push(json!({
            "name": "traz_timeline",
            "description": "Get the full chronological timeline of engineering events, oldest first.",
            "inputSchema": { "type": "object", "properties": {} }
        }));
        tools.push(json!({
            "name": "traz_delete",
            "description": "Delete a specific engineering event by its ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "The ID of the event to delete" }
                },
                "required": ["id"]
            }
        }));
        tools.push(json!({
            "name": "traz_compress",
            "description": "Compress older events into a single 'epoch' summary event to save context space. AI agents can use this to keep the timeline manageable. Call it with dry_run first to see which events these are, summarize them, and then pass that summary here. Affects every branch and every tool. The epoch stores your summary followed by a list of the events it replaced, and the database is backed up first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": { "type": "integer", "minimum": 0, "maximum": traz_db::MAX_COMPRESS_DAYS, "description": format!("Number of days old an event must be to be compressed (0 to {})", traz_db::MAX_COMPRESS_DAYS) },
                    "summary": { "type": "string", "maxLength": 5000, "description": "The high-level summary of the events being compressed (not empty, at most 5000 bytes). Required unless dry_run is true." },
                    "dry_run": dry_run,
                    "confirm": confirm
                },
                "required": ["days"]
            }
        }));
    }

    Value::Array(tools)
}

/// The error to return if `args` tries to point a destructive operation at
/// another client's memory through a `tool` or `target_tool` argument, which
/// the model could otherwise set to anything. A blank value, or one that
/// normalizes to this client's own name `tool`, is accepted.
fn reject_foreign_tool_args(
    args: &Arguments,
    tool: &str,
    operation: &str,
    cli_command: &str,
) -> Option<Value> {
    for key in ["tool", "target_tool"] {
        let allowed = match args.raw(key) {
            None => true,
            Some(Value::String(claimed)) => {
                let claimed = claimed.trim();
                claimed.is_empty()
                    || (claimed.len() <= crate::session::MAX_TOOL_ARG_BYTES
                        && crate::session::normalize_client_name(claimed).as_deref() == Some(tool))
            }
            // A number, object, ... cannot name this client.
            Some(_) => false,
        };
        if !allowed {
            return Some(tool_err(&format!(
                "{operation} only affects this client's own memory (client '{tool}'); \
                 the '{key}' argument cannot select another client. Use the traz CLI \
                 (`traz {cli_command} --help`) to act on another client's memory."
            )));
        }
    }
    None
}

/// Most events a dry run lists, so that it cannot flood the agent's context.
const DRY_RUN_LISTED: usize = 50;
/// Most events listed when a large delete is refused.
const REFUSAL_LISTED: usize = 10;
/// Longest title in those lists, in bytes.
const LISTED_TITLE_LEN: usize = 120;

/// How a tool that can delete many events was asked to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeleteMode {
    /// `dry_run: true`: only say what would be deleted. Wins over `confirm`.
    DryRun,
    /// Neither: delete, but no more than `confirm_above` events.
    Unconfirmed,
    /// `confirm: true`: delete however many events there are.
    Confirmed,
}

fn delete_mode(args: &Arguments) -> DeleteMode {
    match (args.flag("dry_run"), args.flag("confirm")) {
        (Some(true), _) => DeleteMode::DryRun,
        (_, Some(true)) => DeleteMode::Confirmed,
        _ => DeleteMode::Unconfirmed,
    }
}

/// The summary that stands for the events a call deletes, or the error to reply
/// with. A dry run is how an agent sees what to summarize, so it needs none.
fn summary_of_deleted(args: &Arguments, mode: DeleteMode) -> Result<&str, Value> {
    match args.text("summary") {
        Some(summary) if summary.trim().is_empty() => Err(tool_err(
            "The summary must not be empty. Nothing was deleted.",
        )),
        Some(summary) => Ok(summary),
        None if mode == DeleteMode::DryRun => Ok(""),
        None => Err(tool_err(
            "Missing required argument: summary. Nothing was deleted. \
             To see the events first, pass dry_run: true.",
        )),
    }
}

/// The reply to give instead of deleting `ids` (ascending), or `None` to go
/// ahead: the list for a dry run, or a refusal if there are more than
/// `confirm_above` events and the call was not confirmed. `which` says which
/// events these are, after "would delete 3 event(s)".
async fn hold_back(
    db: &Db,
    tool: &str,
    mode: DeleteMode,
    ids: &[i64],
    which: &str,
) -> Option<Value> {
    let limit = db.config.confirm_above;
    let needs_confirm = ids.len() > limit;
    let max_listed = match mode {
        DeleteMode::DryRun => DRY_RUN_LISTED,
        DeleteMode::Unconfirmed if needs_confirm => REFUSAL_LISTED,
        DeleteMode::Unconfirmed | DeleteMode::Confirmed => return None,
    };
    let list = match list_events(db, ids, max_listed).await {
        Ok(list) => list,
        Err(e) => return Some(tool_err(&e.to_string())),
    };
    let would = format!("{tool} would delete {} event(s) {which}", ids.len());
    Some(if mode == DeleteMode::DryRun {
        let end = if list.is_empty() { "." } else { ":" };
        let note = if needs_confirm {
            format!("\nMore than {limit} events, so deleting them needs confirm: true.")
        } else {
            String::new()
        };
        tool_ok(&format!(
            "Dry run, nothing was deleted. {would}{end}{list}{note}"
        ))
    } else {
        tool_err(&format!(
            "Nothing was deleted. {would}, and deleting more than {limit} needs confirm: true. \
             The newest:{list}\n\
             Check that all of them should go (dry_run: true lists up to {DRY_RUN_LISTED}), then \
             call {tool} again with confirm: true."
        ))
    })
}

/// The newest `max` events of `ids` (ascending) and how many more there are,
/// one line each, every line starting with a line break and a dash.
async fn list_events(db: &Db, ids: &[i64], max: usize) -> Result<String> {
    let (events, more) = db.newest_of(ids, max).await?;
    let lines = events.iter().map(event_line).chain(more);
    Ok(lines.map(|line| format!("\n- {line}")).collect())
}

/// An event on one line, for example
/// `#15 2026-12-22 [note] Tried Redis sessions (cursor/planner, main)`.
fn event_line(event: &Event) -> String {
    let title = truncate_on_char_boundary(&event.title, LISTED_TITLE_LEN);
    let more = if title.len() < event.title.len() {
        "…"
    } else {
        ""
    };
    let mut origin = traz_core::EventOwner::new(event.tool.as_str())
        .with_agent(event.agent_id.clone())
        .to_string();
    if let Some(branch) = &event.branch_name {
        origin = format!("{origin}, {branch}");
    }
    let line = format!(
        "#{} {} [{}] {title}{more} ({origin})",
        event.id.unwrap_or_default(),
        event.timestamp.format("%Y-%m-%d"),
        event.event_type,
    );
    // Stored text can hold line breaks. An event must not be able to pass for
    // another entry, or for traz's own words.
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Which memory this server works with. A tool that starts it outside of the
/// project gives its agent another memory than the project's, and nothing else
/// shows that.
fn memory_line(path: &Path) -> String {
    let line = format!("Memory: {}", path.display());
    let folder = path.parent().and_then(Path::file_name);
    match std::env::current_dir() {
        Ok(dir) if folder.is_none_or(|folder| folder != ".traz") => format!(
            "{line} (not of a project: traz was started in {})",
            dir.display()
        ),
        _ => line,
    }
}

pub(crate) async fn handle_tool_call(db: &Db, req: &Value, session: &McpSession) -> Value {
    let default_params = json!({});
    let params = req.get("params").unwrap_or(&default_params);
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let tools = offered_tools(db, session);
    let mut tools = tools.as_array().into_iter().flatten();
    let Some(tool) = tools.find(|tool| tool["name"] == name) else {
        return tool_err(&format!("Unknown tool: {}", name));
    };
    // The user says "look at n3" about an internal note, or p12 about a prompt.
    if name == "traz_show"
        && let Some(given) = arguments::given(params)
        && let Some(id) = given["id"].as_str()
    {
        let id = id.trim_start();
        if id.starts_with(['n', 'N'])
            && let Some(id) = parse_note_id(id)
        {
            return answer(notes::show(db, id, session).await);
        }
        if id.starts_with(['p', 'P'])
            && db.config.saves_prompts()
            && let Some(id) = parse_prompt_id(id)
        {
            return answer(prompts::show(db, id).await);
        }
    }
    let args = match Arguments::check(tool, params) {
        Ok(args) => args,
        Err(e) => return tool_err(&format!("{e}{}", nothing_changed(name))),
    };
    let mut reply = call_tool(db, name, &args, session).await;
    // What the agents are doing is in another file.
    if name != "traz_active" {
        add_advice(&mut reply, db.path());
    }
    // First, because a filter that was ignored changes what the answer means.
    if let Some(ignored) = args.ignored()
        && let Some(Value::String(text)) = reply.pointer_mut("/content/0/text")
    {
        text.insert_str(0, &format!("Ignored: {ignored}\n\n"));
    }
    reply
}

/// If a call failed because of the memory itself, say what the user can do about it.
fn add_advice(reply: &mut Value, memory: &std::path::Path) {
    if reply["isError"] == true
        && let Some(Value::String(text)) = reply.pointer_mut("/content/0/text")
        && let Some(advice) = traz_integrations::trouble::advice(text, memory)
    {
        text.push_str("\n\n");
        text.push_str(&advice);
    }
}

/// The `tags` of a call, each once. They are shown as #auth, so an agent can
/// write them like that, too.
fn tags(args: &Arguments) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in args.texts("tags").unwrap_or_default() {
        let tag = tag.trim().trim_start_matches('#').trim_start();
        if !tag.is_empty() && !tags.iter().any(|known| known == tag) {
            tags.push(tag.to_owned());
        }
    }
    tags
}

/// Whose events a call asks for, or the reply if there are none of theirs.
async fn writer(db: &Db, args: &Arguments) -> Result<search::Writer, Value> {
    match search::Writer::wanted(db, args).await {
        Ok(writer) => writer.map_err(|nobody| tool_ok(&nobody)),
        Err(e) => Err(tool_err(&e.to_string())),
    }
}

async fn call_tool(db: &Db, name: &str, args: &Arguments, session: &McpSession) -> Value {
    match name {
        "traz_boot" => {
            let others = match &session.live {
                Some(live) => live.others().await,
                None => Ok(Others::default()),
            };
            let boot = Boot::read(db, Path::new("."), others).await;
            tool_ok(&boot.text(max_tokens(args).unwrap_or(boot::MAX_TOKENS)))
        }
        "traz_recent" => {
            let limit = args.number("limit").unwrap_or(10).clamp(1, 100) as u32;
            let writer = match writer(db, args).await {
                Ok(writer) => writer,
                Err(reply) => return reply,
            };
            let filters = writer.filters();
            match db.get_filtered_events(limit, &filters).await {
                Ok(events) => {
                    let header = match filters.whose() {
                        Some(whose) => format!("Recent Events (only {whose})"),
                        None => "Recent Events".to_owned(),
                    };
                    let mut budget = match max_tokens(args) {
                        Some(n) => traz_core::TokenBudget::new(n),
                        None => traz_core::TokenBudget::unlimited(),
                    };
                    let output = traz_core::build_optimized_context(
                        events,
                        output_format(args),
                        &mut budget,
                        args.flag("deduplicate").unwrap_or(false),
                        Some(&header),
                    );
                    tool_ok(&output)
                }
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_search" => answer(search::search(db, args).await),
        "traz_active" => match &session.live {
            Some(live) => answer(active::active(live).await),
            None => tool_err("traz does not keep what coding agents do in this project."),
        },
        "traz_add" => {
            let resolved = match session.resolve_tool(args.text("tool")) {
                Ok(resolved) => resolved,
                Err(e) => return tool_err(&e.to_string()),
            };
            // One name per type, so that a search for it finds all of them.
            let given_type = args.text("type").unwrap_or_default();
            let known_type = EVENT_TYPES
                .into_iter()
                .find(|known| search::same_name(known, given_type));
            let event_type = known_type.unwrap_or(given_type).to_owned();
            let title = args.text("title").unwrap_or_default().to_owned();
            let summary = args.text("summary").map(str::to_owned);
            let files = args.texts("files");

            let mut event = Event::new(resolved.tool, event_type, title, summary, files, None);
            if let Some(reported) = resolved.reported_tool {
                // Keep the name the caller claimed when it differs from the client's own.
                event = event.with_metadata(json!({ "reported_tool": reported }));
            }
            if let Some(diff) = args.text("diff") {
                event = event.with_diff(diff.to_owned());
            }
            if let Some(agent) = args.words("agent_id") {
                event = event.with_agent(agent.to_owned());
            }
            let tags = tags(args);
            if !tags.is_empty() {
                event = event.with_tags(tags);
            }
            if let Some(session_id) = args.words("session_id") {
                event = event.with_session(session_id.trim().to_owned());
            }
            let mut superseded = String::new();
            if let Some(id) = args.number("supersedes") {
                let older = match db.event_to_supersede(id).await {
                    Ok(older) => older,
                    Err(e) => return tool_err(&format!("{e}{}", nothing_changed(name))),
                };
                // The title shows an agent that it gave the wrong ID.
                superseded = format!(". It supersedes {}", show::reference(&older));
                event = event.with_superseded(&older);
            }
            let branch = traz_integrations::git::get_current_branch_normalized();
            if let Some(b) = branch {
                event = event.with_branch(Some(b));
            } else {
                event = event.with_branch(None);
            }

            match db.insert_event(&event).await {
                Ok(id) if event.event_type != given_type => tool_ok(&format!(
                    "Event created with ID {id} and the type {}{superseded}",
                    event.event_type
                )),
                Ok(id) => tool_ok(&format!("Event created with ID {id}{superseded}")),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_timeline" => match db.get_timeline(500).await {
            Ok(events) => tool_ok(&serde_json::to_string_pretty(&events).unwrap_or_default()),
            Err(e) => tool_err(&e.to_string()),
        },
        "traz_context" => {
            let limit = args.number("limit").unwrap_or(10).clamp(1, 100) as u32;
            let writer = match writer(db, args).await {
                Ok(writer) => writer,
                Err(reply) => return reply,
            };
            // Outside a git repo, events are stored with a NULL branch, so don't
            // filter by branch at all (filtering to "main" would hide them).
            let branch_names: Vec<String> =
                match traz_integrations::git::get_current_branch_normalized() {
                    Some(bn) => db
                        .get_ancestor_branches(&bn)
                        .await
                        .unwrap_or_else(|_| vec![bn.clone()]),
                    None => Vec::new(),
                };
            let branch_refs: Vec<&str> = branch_names.iter().map(|s| s.as_str()).collect();
            let branch_filter = if branch_refs.is_empty() {
                None
            } else {
                Some(branch_refs)
            };

            if args.text("query").is_some() {
                db.catch_up(traz_db::ADDED_BY_A_SEARCH).await;
            }
            match db
                .get_context_optimized(
                    args.text("query"),
                    limit,
                    output_format(args),
                    max_tokens(args),
                    args.flag("deduplicate").unwrap_or(false),
                    &traz_db::SearchFilters {
                        branch_names: branch_filter,
                        ..writer.filters()
                    },
                )
                .await
            {
                Ok(ctx) => tool_ok(&ctx),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_stats" => {
            let count = match db.count_events().await {
                Ok(c) => c,
                Err(e) => return tool_err(&format!("Failed to count events: {}", e)),
            };
            let stats = match db.get_stats().await {
                Ok(s) => s,
                Err(e) => return tool_err(&format!("Failed to get stats: {}", e)),
            };
            let mut summary = format!("{}\nTotal Events: {}\n", memory_line(db.path()), count);
            match db.count_notes().await {
                Ok(notes) if notes.open + notes.done > 0 => summary.push_str(&format!(
                    "Internal Notes: {} open, {} done\n",
                    notes.open, notes.done
                )),
                _ => {}
            }
            summary.push_str("\nBy Tool:\n");
            for (tool, c) in stats {
                summary.push_str(&format!("- {}: {}\n", tool, c));
            }
            tool_ok(&summary)
        }
        "traz_delete" => {
            let id = args.number("id").unwrap_or_default();
            match db.delete_event(id).await {
                Ok(true) => tool_ok(&format!("Event #{} deleted.", id)),
                Ok(false) => tool_err(&format!("Event #{} not found.", id)),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_compress" => {
            let mode = delete_mode(args);
            // The schema allows no other days than the database does.
            let days = args.number("days").unwrap_or_default();
            let days = u32::try_from(days).unwrap_or(u32::MAX);
            let summary = match summary_of_deleted(args, mode) {
                Ok(summary) => summary,
                Err(reply) => return reply,
            };
            if !summary.is_empty()
                && let Err(e) = traz_db::check_compress_summary(summary)
            {
                return tool_err(&e.to_string());
            }

            let result = if mode == DeleteMode::Confirmed {
                db.compress_events(days, summary).await
            } else {
                let preview = match db.preview_compress(days).await {
                    Ok(preview) => preview,
                    Err(e) => return tool_err(&e.to_string()),
                };
                let which = format!("older than {days} days, on every branch and from every tool");
                if let Some(reply) = hold_back(db, name, mode, preview.event_ids(), &which).await {
                    return reply;
                }
                db.compress_previewed(&preview, Some(summary)).await
            };
            match result {
                Ok(outcome) => match outcome.epoch_event_id {
                    Some(epoch) => tool_ok(&format!(
                        "Compressed {} events older than {} days into new Epoch event #{}. {}",
                        outcome.compressed_events,
                        days,
                        epoch,
                        if outcome.backup.is_some() {
                            "A backup was taken first."
                        } else {
                            "Automatic backups are off, so no backup was taken."
                        }
                    )),
                    None => tool_ok(&format!(
                        "No events older than {} days found. Nothing was compressed.",
                        days
                    )),
                },
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_notes" | "traz_save_note" => answer(notes::call(db, name, args, session).await),
        "traz_prompts" => answer(prompts::prompts(db, args).await),
        "traz_show" => {
            let id = args.number("id").unwrap_or_default();
            match db.get_event(id).await {
                Ok(Some(event)) => answer(show::event(db, event).await),
                Ok(None) => tool_err(&format!("Event {} not found.", id)),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_diff" => answer(show::diff(db, args).await),
        "traz_checkpoint" => {
            let summary = args.text("summary").unwrap_or_default();
            let owner = session.owner(args.text("agent_id"));

            let branch = traz_integrations::git::get_current_branch_normalized();
            match db
                .mark_checkpoint(branch.as_deref(), Some(summary.to_string()), &owner)
                .await
            {
                Ok(id) => tool_ok(&format!("Checkpoint created at event #{}", id)),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_rollback" => {
            let mode = delete_mode(args);
            // A rollback deletes memory, so it is scoped to this client's own
            // events and needs a trustworthy client identity.
            let tool = match session.destructive_scope_tool() {
                Ok(tool) => tool,
                Err(e) => return tool_err(&e.to_string()),
            };
            if let Some(err) = reject_foreign_tool_args(args, tool, "traz_rollback", "rollback") {
                return err;
            }
            // An empty agent_id must not silently fall back to rolling back the
            // main agent.
            let agent_id = args.text("agent_id");
            if agent_id.is_some_and(|agent| agent.trim().is_empty()) {
                return tool_err(
                    "Argument 'agent_id' must not be empty; omit it to roll back the main agent. \
                     Nothing was deleted.",
                );
            }

            let owner = traz_core::EventOwner::new(tool).with_agent(agent_id.map(str::to_owned));
            let branch = match traz_integrations::git::branch_for_deletion() {
                Ok(branch) => branch,
                Err(e) => return tool_err(&e.to_string()),
            };
            let result = if mode == DeleteMode::Confirmed {
                db.rollback_to_checkpoint(&owner, branch.as_deref()).await
            } else {
                let preview = match db.preview_rollback(&owner, branch.as_deref()).await {
                    Ok(preview) => preview,
                    Err(e) => return tool_err(&e.to_string()),
                };
                let which = format!(
                    "that '{owner}' wrote after checkpoint #{} {}",
                    preview.checkpoint_id(),
                    traz_db::describe_branch(branch.as_deref())
                );
                if let Some(reply) = hold_back(db, name, mode, preview.event_ids(), &which).await {
                    return reply;
                }
                db.rollback_previewed(&preview).await
            };
            match result {
                Ok(outcome) if outcome.deleted_events > 0 => tool_ok(&format!(
                    "Rolled back to checkpoint #{}: forgot {} event(s) written by '{}' after it. \
                     Other clients' and agents' events, other branches and all checkpoints were kept.",
                    outcome.checkpoint_id, outcome.deleted_events, owner
                )),
                Ok(outcome) => tool_ok(&format!(
                    "Already at checkpoint #{}: '{}' has written nothing since. Nothing was deleted.",
                    outcome.checkpoint_id, owner
                )),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_rollup" => {
            let mode = delete_mode(args);
            let agent_id = args.text("agent_id").unwrap_or_default();
            let summary = match summary_of_deleted(args, mode) {
                Ok(summary) => summary,
                Err(reply) => return reply,
            };
            if !summary.is_empty()
                && let Err(e) = traz_db::check_rollup_summary(summary)
            {
                return tool_err(&e.to_string());
            }

            // A rollup deletes memory, so it is scoped to this client's own
            // subagents and needs a trustworthy client identity.
            let tool = match session.destructive_scope_tool() {
                Ok(tool) => tool,
                Err(e) => return tool_err(&e.to_string()),
            };
            if let Some(err) = reject_foreign_tool_args(args, tool, "traz_rollup", "rollup") {
                return err;
            }

            let branch = match traz_integrations::git::branch_for_deletion() {
                Ok(branch) => branch,
                Err(e) => return tool_err(&e.to_string()),
            };
            let scope = traz_db::RollupScope::Exact { tool, agent_id };
            let author = session.owner(None);
            let result = if mode == DeleteMode::Confirmed {
                db.rollup_agent_memory(scope, branch.as_deref(), summary, &author)
                    .await
            } else {
                let preview = match db.preview_rollup(scope, branch.as_deref(), &author).await {
                    Ok(preview) => preview,
                    Err(e) => return tool_err(&e.to_string()),
                };
                let which = format!(
                    "of subagent '{tool}/{agent_id}' {}",
                    traz_db::describe_branch(branch.as_deref())
                );
                if let Some(reply) = hold_back(db, name, mode, preview.event_ids(), &which).await {
                    return reply;
                }
                db.rollup_previewed(&preview, summary, &author).await
            };
            match result {
                Ok(outcome) => tool_ok(&format!(
                    "Rolled up {} events of subagent '{}' into summary event #{}. Checkpoints were kept.",
                    outcome.rolled_up_events, agent_id, outcome.summary_event_id
                )),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_recap" => {
            let hours = args.number("hours").unwrap_or(24).clamp(1, 168);

            let since = chrono::Utc::now()
                - chrono::Duration::try_hours(hours).unwrap_or(chrono::Duration::zero());

            let writer = match writer(db, args).await {
                Ok(writer) => writer,
                Err(reply) => return reply,
            };
            let filters = traz_db::SearchFilters {
                since: Some(since),
                ..writer.filters()
            };
            match db.get_filtered_events(100, &filters).await {
                Ok(events) if events.is_empty() => tool_ok(&match filters.whose() {
                    Some(whose) => format!("No events of {whose} in the last {hours} hours."),
                    None => {
                        format!("No events in the last {hours} hours. You're starting fresh!")
                    }
                }),
                Ok(events) => {
                    let whose = filters
                        .whose()
                        .map_or(String::new(), |whose| format!(", only {whose}"));
                    let mut output = format!(
                        "Recap — Last {hours} hours ({} events{whose})\n",
                        events.len()
                    );
                    output.push_str("─────────────────────────────────────\n");
                    match output_format(args) {
                        format @ (traz_core::OutputFormat::Dense
                        | traz_core::OutputFormat::Toon) => {
                            let mut budget = traz_core::TokenBudget::unlimited();
                            let dense = traz_core::build_optimized_context(
                                events,
                                format,
                                &mut budget,
                                false,
                                None,
                            );
                            output.push_str(&dense);
                        }
                        traz_core::OutputFormat::Markdown => {
                            for e in &events {
                                output.push_str(&format!(
                                    "• {} [{}·{}]{}\n",
                                    e.title,
                                    e.owner(),
                                    e.event_type,
                                    e.summary
                                        .as_deref()
                                        .map(|s| {
                                            format!(" — {}", truncate_on_char_boundary(s, 80))
                                        })
                                        .unwrap_or_default()
                                ));
                            }
                        }
                    }
                    tool_ok(&output)
                }
                Err(e) => tool_err(&e.to_string()),
            }
        }
        _ => tool_err(&format!("Unknown tool: {}", name)),
    }
}

pub(crate) fn output_format(args: &Arguments) -> traz_core::OutputFormat {
    traz_core::OutputFormat::from_str_opt(args.text("format"))
}

fn max_tokens(args: &Arguments) -> Option<usize> {
    usize::try_from(args.number("max_tokens")?).ok()
}

/// Truncate `s` to at most `max_bytes`, backing off to a UTF-8 char boundary
/// so multi-byte characters (emoji, CJK, em-dashes) never cause a panic.
pub(crate) fn truncate_on_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn answer(result: Result<String>) -> Value {
    match result {
        Ok(text) => tool_ok(&text),
        Err(e) => tool_err(&format!("{e:#}")),
    }
}

fn tool_ok(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

fn tool_err(text: &str) -> Value {
    json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    async fn setup_test_env(test_name: &str) -> (Db, std::path::PathBuf) {
        let ts = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique_dir = std::env::temp_dir().join(format!("traz_mcp_test_{}_{}", test_name, ts));
        let _ = std::fs::create_dir_all(&unique_dir);
        let db_path = unique_dir.join("traz.db");
        let db = Db::open(&db_path).await.unwrap();
        (db, unique_dir)
    }

    fn cleanup_test_env(unique_dir: std::path::PathBuf) {
        let _ = std::fs::remove_dir_all(unique_dir);
    }

    #[test]
    fn an_error_of_the_memory_says_what_to_do() {
        let memory = std::path::Path::new("traz.db");
        let error = "SQLite failure: `file is not a database`";
        let mut reply = tool_err(error);
        add_advice(&mut reply, memory);
        let text = reply["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with(&format!("{error}\n\n")), "{text}");
        assert!(text.contains("`traz restore`"), "{text}");

        // An event can have the same words, and other errors have nothing to do with it.
        let event = json!({ "content": [{ "type": "text", "text": error }] });
        let refusal = format!("Nothing was deleted. The newest:\n- #7 Fix {error}\nCall it again.");
        for other in [event, tool_err(&refusal), tool_err("Event 7 not found.")] {
            let mut reply = other.clone();
            add_advice(&mut reply, memory);
            assert_eq!(reply, other);
        }
    }

    #[test]
    fn test_mcp_build_tool_definitions() {
        let stable_tools = build_tool_definitions(false, 20);
        let stable_arr = stable_tools.as_array().unwrap();

        // Assert that stable tools are returned, but no experimental ones
        assert!(stable_arr.iter().any(|t| t["name"] == "traz_recent"));
        assert!(stable_arr.iter().any(|t| t["name"] == "traz_add"));
        assert!(stable_arr.iter().any(|t| t["name"] == "traz_search"));
        assert!(!stable_arr.iter().any(|t| t["name"] == "traz_timeline"));

        let experimental_tools = build_tool_definitions(true, 20);
        let experimental_arr = experimental_tools.as_array().unwrap();
        assert!(
            experimental_arr
                .iter()
                .any(|t| t["name"] == "traz_timeline")
        );
    }

    #[test]
    fn the_list_of_stable_tools_is_complete() {
        let tools = build_tool_definitions(false, 20);
        let mut names: Vec<_> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        let mut stable = STABLE_TOOLS.to_vec();
        names.sort_unstable();
        stable.sort_unstable();
        assert_eq!(names, stable);
    }

    #[tokio::test]
    async fn a_client_is_told_what_a_call_can_do() {
        let (mut db, test_dir) = setup_test_env("marks").await;
        db.config.save_prompts = Some(true);
        let mut session = experimental_session("codex-mcp-client");
        session.live = active::Live::at(&test_dir.join("live.db"));
        let tools = offered_tools(&db, &session);
        for tool in tools.as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let marks = &tool["annotations"];
            let marks = ["readOnlyHint", "destructiveHint", "openWorldHint"].map(|m| &marks[m]);
            let [yes, no, not_said] = [json!(true), json!(false), Value::Null];
            let expected = match name {
                // Codex calls these without a question, too.
                "traz_add" | "traz_checkpoint" => [&no, &no, &no],
                "traz_save_note" | "traz_rollback" | "traz_rollup" | "traz_delete"
                | "traz_compress" => [&no, &yes, &no],
                _ => {
                    assert!(READING_TOOLS.contains(&name), "{name}");
                    [&yes, &not_said, &no]
                }
            };
            assert_eq!(marks, expected, "{name}");

            // More of them would cost every chat tokens.
            let is_first = name == "traz_boot";
            let meta = is_first.then(|| json!({ "anthropic/alwaysLoad": true }));
            assert_eq!(tool.get("_meta"), meta.as_ref(), "{name}");
        }
        cleanup_test_env(test_dir);
    }

    /// `traz_recent` returns the latest events only, so it does not show this
    /// checkpoint.
    #[tokio::test]
    async fn an_agent_can_ask_where_the_work_stopped() {
        let (db, test_dir) = setup_test_env("boot").await;
        let mut session = initialized_session("claude-code");
        session.live = active::Live::at(&test_dir.join("live.db"));
        add_checkpoint(&db, &session, "Login works, logout does not", None).await;
        for _ in 0..12 {
            add_note(&db, &session, "a note", None).await;
        }
        let ask = async |name: &str, arguments: Value| {
            let res = handle_tool_call(&db, &call(name, arguments), &session).await;
            assert!(!is_error(&res), "{res}");
            text(&res).to_owned()
        };
        let recent = ask("traz_recent", json!({})).await;
        assert!(!recent.contains("Login works"), "{recent}");
        let boot = ask("traz_boot", json!({ "format": "dense" })).await;
        assert!(boot.starts_with("traz · "), "{boot}");
        let stopped = "12 newer events: Login works, logout does not\n";
        assert!(boot.contains(stopped), "{boot}");
        assert!(boot.contains("\nLATEST WORK\n- #13 note, "), "{boot}");
        assert!(!boot.contains("COULD NOT BE READ"), "{boot}");
        let short = ask("traz_boot", json!({ "max_tokens": 1 })).await;
        assert!(short.len() < boot.len(), "{short}");
        assert!(short.starts_with("traz · "), "{short}");
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn internal_notes_can_be_saved_listed_and_shown() {
        let (db, test_dir) = setup_test_env("notes").await;
        let session = McpSession::new(false, Some("codex"));
        let call = async |tool: &str, arguments: Value| {
            let request = json!({ "params": { "name": tool, "arguments": arguments } });
            let reply = handle_tool_call(&db, &request, &session).await;
            let text = reply["content"][0]["text"].as_str().unwrap().to_owned();
            (reply["isError"] == true, text)
        };
        let (_, stats) = call("traz_stats", json!({})).await;
        assert!(!stats.contains("Internal Notes"), "{stats}");

        let (failed, _) = call("traz_save_note", json!({ "title": "Try Redis" })).await;
        assert!(!failed);
        let (_, notes) = call("traz_notes", json!({})).await;
        assert!(notes.contains("- n1 Try Redis (codex, "), "{notes}");
        let (failed, message) = call("traz_notes", json!({ "id": "n2" })).await;
        assert!(failed);
        assert_eq!(message, "There is no internal note n2");

        // "Show me n1" can end up at traz_show, whose IDs are events otherwise.
        for arguments in [json!({ "id": "n1" }), json!("{\"id\": \"n1\"}")] {
            let (failed, note) = call("traz_show", arguments).await;
            assert!(!failed && note.starts_with("n1 Try Redis\n"), "{note}");
        }
        let (failed, message) = call("traz_show", json!({ "id": 1 })).await;
        assert!(failed);
        assert_eq!(message, "Event 1 not found.");

        let (_, stats) = call("traz_stats", json!({})).await;
        assert!(stats.contains("Internal Notes: 1 open, 0 done"), "{stats}");

        // An agent that fills in every argument, for a new note and for the list.
        let new = json!({
            "id": "", "title": "Try Kafka", "text": "", "append": "", "done": "", "pinned": ""
        });
        let (failed, saved) = call("traz_save_note", new).await;
        assert!(!failed, "{saved}");
        assert!(saved.starts_with("Internal note n2 is saved"), "{saved}");
        let blank = json!({ "id": "", "query": "", "state": "" });
        let (_, notes) = call("traz_notes", blank).await;
        assert!(notes.starts_with("2 open notes:"), "{notes}");
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_add_and_recent() {
        let (db, test_dir) = setup_test_env("add_recent").await;

        // 1. Call traz_add
        let add_payload = json!({
            "params": {
                "name": "traz_add",
                "arguments": {
                    "tool": "cursor",
                    "type": "feature",
                    "title": "Implement active synchronization",
                    "summary": "Added active timeline hooks",
                    "files": ["crates/traz-cli/src/main.rs"]
                }
            }
        });

        let res = handle_tool_call(&db, &add_payload, &McpSession::new(false, None)).await;
        assert!(res.get("isError").is_none());
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Event created with ID"));

        // 2. Call traz_recent (format = dense)
        let recent_payload = json!({
            "params": {
                "name": "traz_recent",
                "arguments": {
                    "limit": 10,
                    "format": "dense"
                }
            }
        });
        let res_recent =
            handle_tool_call(&db, &recent_payload, &McpSession::new(false, None)).await;
        let text_recent = res_recent["content"][0]["text"].as_str().unwrap();
        assert!(text_recent.contains("cursor"));
        assert!(text_recent.contains("ft")); // abbreviated type for feature
        assert!(text_recent.contains("Implement active synchronization"));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_search() {
        let (db, test_dir) = setup_test_env("search").await;

        // Seed with event on "main" so it's visible under branch-scoped search
        let event = Event::new(
            "aider".to_string(),
            "bug_fix".to_string(),
            "Resolved panic in parser".to_string(),
            Some("Fixed a crash when input was empty".to_string()),
            None,
            None,
        )
        .with_branch(Some("main".to_string()));
        db.insert_event(&event).await.unwrap();

        let search_payload = json!({
            "params": {
                "name": "traz_search",
                "arguments": {
                    "query": "panic"
                }
            }
        });

        let res = handle_tool_call(&db, &search_payload, &McpSession::new(false, None)).await;
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Resolved panic in parser"));
        assert!(text.contains("aider"));

        cleanup_test_env(test_dir);
    }

    /// The text `traz_search` returns for these arguments.
    async fn search_text(db: &Db, arguments: Value) -> String {
        let req = json!({ "params": { "name": "traz_search", "arguments": arguments } });
        let res = handle_tool_call(db, &req, &McpSession::new(false, None)).await;
        assert!(res.get("isError").is_none(), "{res}");
        res["content"][0]["text"].as_str().unwrap().to_string()
    }

    /// 30 events that match "parser", with summaries far longer than an agent
    /// needs to pick one. Event 7 also matches "tokenizer".
    async fn seed_parser_events(db: &Db) {
        for n in 1..=30 {
            let what = if n == 7 { "tokenizer" } else { "grammar" };
            let event = Event::new(
                "aider".to_string(),
                "bug_fix".to_string(),
                format!("Parser fix {n} in the {what}"),
                Some("The parser dropped the last line of the input. ".repeat(40)),
                Some(vec!["src/parser.rs".to_string()]),
                None,
            )
            .with_branch(Some("main".to_string()));
            assert_eq!(db.insert_event(&event).await.unwrap(), n);
        }
    }

    #[tokio::test]
    async fn search_returns_ten_matches_in_two_thousand_tokens_by_default() {
        let (db, test_dir) = setup_test_env("search_defaults").await;
        seed_parser_events(&db).await;

        let text = search_text(&db, json!({ "query": "parser" })).await;
        assert_eq!(text.matches("### #").count(), 10, "{text}");
        assert!(!text.contains("truncated"), "{text}");
        assert!(text.contains("best 10, more match"), "{text}");
        assert!(traz_core::estimate_tokens(&text) <= 2000, "{text}");

        // Exactly as many matches as the limit: there are no more.
        let text = search_text(&db, json!({ "query": "parser", "limit": 30 })).await;
        assert!(!text.contains("more match"), "{text}");

        // More matches than fit: the budget wins and says so.
        let text = search_text(&db, json!({ "query": "parser", "limit": 100 })).await;
        let shown = text.matches("### #").count();
        assert!(traz_core::estimate_tokens(&text) <= 2000, "{text}");
        assert!(
            shown > 10 && text.contains(&format!("token budget: {} more", 30 - shown)),
            "{text}"
        );

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn search_follows_limit_format_and_max_tokens() {
        let (db, test_dir) = setup_test_env("search_params").await;
        seed_parser_events(&db).await;

        let dense = json!({ "query": "parser", "limit": 3, "format": "dense" });
        let text = search_text(&db, dense).await;
        assert_eq!(text.matches("aider|bf|Parser fix").count(), 3, "{text}");

        let toon = json!({ "query": "tokenizer", "format": "toon" });
        let text = search_text(&db, toon).await;
        assert!(
            text.contains("id: 7") || text.contains("\n  7,"),
            "no event ID for traz_show in {text}"
        );

        // A limit of 0 must not claim that nothing matches.
        let nothing = call("traz_search", json!({ "query": "parser", "limit": 0 }));
        let res = handle_tool_call(&db, &nothing, &McpSession::new(false, None)).await;
        assert!(is_error(&res), "{res}");
        assert!(self::text(&res).contains("from 1 up, not 0."), "{res}");

        for format in ["markdown", "dense", "toon"] {
            for max_tokens in [30, 60, 120] {
                let args = json!({ "query": "parser", "format": format, "max_tokens": max_tokens });
                let text = search_text(&db, args).await;
                assert!(
                    traz_core::estimate_tokens(&text) <= max_tokens,
                    "{format} with {max_tokens} tokens: {text}"
                );
                assert!(text.contains("truncated"), "{format}: {text}");
            }
        }

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn search_keeps_the_best_match_when_the_budget_is_tight() {
        let (db, test_dir) = setup_test_env("search_best").await;
        // Event 12 mentions the parser twice. It is neither the newest nor the oldest.
        for n in 1..=20 {
            let title = if n == 12 {
                "Parser notes for the parser"
            } else {
                "Release notes for the parser"
            };
            let event = Event::new(
                "aider".into(),
                "note".into(),
                title.into(),
                None,
                None,
                None,
            )
            .with_branch(Some("main".to_string()));
            assert_eq!(db.insert_event(&event).await.unwrap(), n);
        }
        let args = json!({ "query": "parser", "limit": 20, "max_tokens": 60 });
        let text = search_text(&db, args).await;
        assert!(text.contains("\n\n### #12 Parser notes"), "{text}");
        assert!(text.contains("token budget: 19 more"), "{text}");
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn search_at_the_highest_limit_does_not_ask_for_a_higher_one() {
        let (db, test_dir) = setup_test_env("search_max_limit").await;
        for n in 1..=101 {
            let title = format!("Parser fix {n}");
            let event = Event::new("aider".into(), "note".into(), title, None, None, None)
                .with_branch(Some("main".to_string()));
            db.insert_event(&event).await.unwrap();
        }
        let text = search_text(&db, json!({ "query": "parser", "limit": 100 })).await;
        assert!(
            text.contains("best 100, more match: narrow the query"),
            "{text}"
        );
        let text = search_text(&db, json!({ "query": "parser", "limit": 99 })).await;
        assert!(text.contains("best 99, more match: raise limit"), "{text}");
        cleanup_test_env(test_dir);
    }

    #[test]
    fn search_schema_describes_limit_format_and_max_tokens() {
        let tools = build_tool_definitions(false, 20);
        let search = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "traz_search")
            .unwrap();
        let schema = &search["inputSchema"];
        for param in ["limit", "format", "max_tokens"] {
            assert!(schema["properties"][param]["type"].is_string(), "{param}");
        }
        assert_eq!(schema["required"], json!(["query"]));
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_stats() {
        let (db, test_dir) = setup_test_env("stats").await;

        let event = Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "T1".to_string(),
            None,
            None,
            None,
        );
        db.insert_event(&event).await.unwrap();

        let stats_payload = json!({
            "params": {
                "name": "traz_stats",
                "arguments": {}
            }
        });

        let res = handle_tool_call(&db, &stats_payload, &McpSession::new(false, None)).await;
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Total Events: 1"));
        let memory = format!("Memory: {}", db.path().display());
        assert!(text.starts_with(&memory), "{text}");

        cleanup_test_env(test_dir);
    }

    #[test]
    fn stats_tell_when_the_memory_is_not_of_a_project() {
        let project = Path::new("my")
            .join("project")
            .join(".traz")
            .join("traz.db");
        assert_eq!(
            memory_line(&project),
            format!("Memory: {}", project.display())
        );
        let shared = Path::new("data").join("traz").join("traz.db");
        assert_eq!(
            memory_line(&shared),
            format!(
                "Memory: {} (not of a project: traz was started in {})",
                shared.display(),
                std::env::current_dir().unwrap().display()
            )
        );
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_checkpoint() {
        let (db, test_dir) = setup_test_env("checkpoint").await;

        let checkpoint_payload = json!({
            "params": {
                "name": "traz_checkpoint",
                "arguments": {
                    "summary": "Completed auth feature. All tests pass."
                }
            }
        });

        let res = handle_tool_call(&db, &checkpoint_payload, &McpSession::new(false, None)).await;
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Checkpoint created at event #"));

        // Verify the database has the checkpoint event
        let events = db.get_recent_events(5).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, "checkpoint");
        assert_eq!(events[0].title, "Completed auth feature. All tests pass.");
        assert_eq!(events[0].summary.as_deref(), None);

        cleanup_test_env(test_dir);
    }

    /// A session as it is after a client named `client` sent `initialize`.
    fn initialized_session(client: &str) -> McpSession {
        let mut session = McpSession::new(false, None);
        handle_initialize(
            &mut session,
            Some(&json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": client, "version": "2.1.0" }
            })),
            "2025-11-25",
        );
        session
    }

    fn call(name: &str, arguments: Value) -> Value {
        json!({ "params": { "name": name, "arguments": arguments } })
    }

    #[tokio::test]
    async fn test_checkpoint_owned_by_initialized_client() {
        let (db, test_dir) = setup_test_env("checkpoint_owner").await;
        let session = initialized_session("claude-code");

        let res = handle_tool_call(
            &db,
            &call("traz_checkpoint", json!({ "summary": "Auth done" })),
            &session,
        )
        .await;
        assert!(res.get("isError").is_none(), "{res}");

        let events = db.get_recent_events(5).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tool, "claude-code");
        assert!(events[0].agent_id.is_none());
        assert_eq!(events[0].is_checkpoint, Some(true));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_checkpoint_explicit_agent_id() {
        let (db, test_dir) = setup_test_env("checkpoint_agent").await;
        let session = initialized_session("claude-code");

        handle_tool_call(
            &db,
            &call(
                "traz_checkpoint",
                json!({ "summary": "Planner checkpoint", "agent_id": "planner" }),
            ),
            &session,
        )
        .await;

        let events = db.get_recent_events(5).await.unwrap();
        assert_eq!(events[0].tool, "claude-code");
        assert_eq!(events[0].agent_id.as_deref(), Some("planner"));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_checkpoint_without_initialize_is_unknown() {
        let (db, test_dir) = setup_test_env("checkpoint_unknown").await;

        handle_tool_call(
            &db,
            &call("traz_checkpoint", json!({ "summary": "No client info" })),
            &McpSession::new(false, None),
        )
        .await;

        let events = db.get_recent_events(5).await.unwrap();
        assert_eq!(events[0].tool, crate::session::UNKNOWN_TOOL);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_traz_add_uses_client_identity_and_keeps_reported_tool() {
        let (db, test_dir) = setup_test_env("add_owner").await;
        let session = initialized_session("claude-code");

        // The model calls itself "claude"; the client says "claude-code".
        handle_tool_call(
            &db,
            &call(
                "traz_add",
                json!({ "tool": "claude", "type": "bug_fix", "title": "Fix login", "agent_id": "fixer" }),
            ),
            &session,
        )
        .await;
        // No tool argument at all: now allowed, falls back to the client name.
        let res = handle_tool_call(
            &db,
            &call(
                "traz_add",
                json!({ "type": "note", "title": "No tool arg" }),
            ),
            &session,
        )
        .await;
        assert!(res.get("isError").is_none(), "{res}");

        let events = db.get_all_events().await.unwrap();
        assert_eq!(events.len(), 2);
        let fix = events.iter().find(|e| e.title == "Fix login").unwrap();
        assert_eq!(fix.tool, "claude-code");
        assert_eq!(fix.agent_id.as_deref(), Some("fixer"));
        assert_eq!(fix.metadata.as_ref().unwrap()["reported_tool"], "claude");

        let note = events.iter().find(|e| e.title == "No tool arg").unwrap();
        assert_eq!(note.tool, "claude-code");
        assert!(note.metadata.is_none());

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_traz_add_without_initialize_keeps_tool_argument() {
        let (db, test_dir) = setup_test_env("add_no_init").await;

        handle_tool_call(
            &db,
            &call(
                "traz_add",
                json!({ "tool": "aider", "type": "note", "title": "Legacy" }),
            ),
            &McpSession::new(false, None),
        )
        .await;

        let events = db.get_all_events().await.unwrap();
        assert_eq!(events[0].tool, "aider");
        assert!(events[0].metadata.is_none());

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn an_event_can_have_tags_a_session_and_replace_another() {
        let (db, test_dir) = setup_test_env("add_supersedes").await;
        let session = initialized_session("cursor");
        let add = |arguments: Value| {
            let (db, session) = (&db, &session);
            async move {
                let mut whole = json!({ "type": "decision" });
                let given = arguments.as_object().unwrap().clone();
                whole.as_object_mut().unwrap().extend(given);
                handle_tool_call(db, &call("traz_add", whole), session).await
            }
        };
        let show = |id: i64| {
            let (db, session) = (&db, &session);
            async move {
                let request = call("traz_show", json!({ "id": id }));
                let shown = handle_tool_call(db, &request, session).await;
                serde_json::from_str::<Value>(text(&shown)).unwrap()
            }
        };

        let res = add(json!({ "title": "Use SQLite" })).await;
        assert_eq!(text(&res), "Event created with ID 1");
        add(json!({ "title": "Add login" })).await;
        let res = add(json!({
            "title": "Use libSQL",
            "tags": ["database", " #database", "", "#Schema"],
            "session_id": " chat-7 ",
            "supersedes": "#1",
        }))
        .await;
        assert_eq!(
            text(&res),
            "Event created with ID 3. It supersedes #1 Use SQLite"
        );

        let new = db.get_event(3).await.unwrap().unwrap();
        assert_eq!(new.tags.as_deref().unwrap(), ["database", "Schema"]);
        assert_eq!(new.session_id.as_deref(), Some("chat-7"));
        assert_eq!(new.parent_event_id, Some(2), "the event before it");

        assert_eq!(show(3).await["supersedes"], "#1 Use SQLite");
        assert_eq!(show(1).await["superseded_by"], json!(["#3 Use libSQL"]));
        for (id, key) in [(1, "supersedes"), (2, "supersedes"), (2, "superseded_by")] {
            assert!(show(id).await.get(key).is_none(), "{id} {key}");
        }

        // What an agent that fills in every argument sends for "none".
        let none = json!({ "title": "Add logout", "tags": [], "session_id": "", "supersedes": "" });
        assert_eq!(text(&add(none).await), "Event created with ID 4");
        let plain = db.get_event(4).await.unwrap().unwrap();
        assert_eq!((plain.tags, plain.session_id), (None, None));
        assert_eq!(plain.supersedes, None);

        for (wrong, problem) in [
            (json!(99), "Event #99 not found"),
            (json!(0), "'supersedes' of traz_add must be"),
            (json!("Use SQLite"), "'supersedes' of traz_add must be"),
            (json!([1]), "'supersedes' of traz_add must be"),
        ] {
            let res = add(json!({ "title": "Wrong", "supersedes": wrong })).await;
            assert!(is_error(&res), "{res}");
            assert!(text(&res).contains(problem), "{}", text(&res));
            assert!(text(&res).ends_with("Nothing was saved."), "{}", text(&res));
        }
        assert_eq!(db.count_events().await.unwrap(), 4);

        let found = handle_tool_call(
            &db,
            &call(
                "traz_search",
                json!({ "query": "libSQL", "tag": "#database" }),
            ),
            &session,
        )
        .await;
        assert!(text(&found).contains("Use libSQL"), "{}", text(&found));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_env_override_wins_over_client_info() {
        let (db, test_dir) = setup_test_env("env_override").await;
        let mut session = McpSession::new(false, Some("claude"));
        handle_initialize(
            &mut session,
            Some(&json!({ "clientInfo": { "name": "claude-code" } })),
            "2025-11-25",
        );

        handle_tool_call(
            &db,
            &call("traz_checkpoint", json!({ "summary": "pinned" })),
            &session,
        )
        .await;

        let events = db.get_recent_events(5).await.unwrap();
        assert_eq!(events[0].tool, "claude");

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_rollup_owned_by_client() {
        let (db, test_dir) = setup_test_env("rollup_owner").await;
        let session = initialized_session("cursor");

        handle_tool_call(
            &db,
            &call(
                "traz_add",
                json!({ "type": "note", "title": "sub work", "agent_id": "explorer" }),
            ),
            &session,
        )
        .await;
        let res = handle_tool_call(
            &db,
            &call(
                "traz_rollup",
                json!({ "agent_id": "explorer", "summary": "Explored" }),
            ),
            &session,
        )
        .await;
        assert!(res.get("isError").is_none(), "{res}");

        let events = db.get_all_events().await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tool, "cursor");
        let meta = events[0].metadata.as_ref().unwrap();
        assert_eq!(meta["rolled_up_agent_id"], "explorer");
        assert_eq!(meta["rolled_up_tool"], "cursor");
        assert_eq!(meta["rolled_up_events"], 1);

        cleanup_test_env(test_dir);
    }

    fn is_error(res: &Value) -> bool {
        res.get("isError").and_then(Value::as_bool) == Some(true)
    }

    fn text(res: &Value) -> &str {
        res["content"][0]["text"].as_str().unwrap_or_default()
    }

    #[tokio::test]
    async fn test_traz_add_reported_tool_bounds() {
        let (db, test_dir) = setup_test_env("reported_bounds").await;
        let session = initialized_session("claude-code");
        let add = |tool: String, title: &'static str| {
            call(
                "traz_add",
                json!({ "tool": tool, "type": "note", "title": title }),
            )
        };

        // Exactly 500 bytes: accepted and preserved.
        let at_limit = "t".repeat(crate::session::MAX_TOOL_ARG_BYTES);
        let res = handle_tool_call(&db, &add(at_limit.clone(), "at limit"), &session).await;
        assert!(!is_error(&res), "{res}");

        // 501 bytes, 251 two-byte characters (502 bytes), and 1 MB: rejected.
        for tool in [
            "t".repeat(crate::session::MAX_TOOL_ARG_BYTES + 1),
            "é".repeat(crate::session::MAX_TOOL_ARG_BYTES / 2 + 1),
            "x".repeat(1_000_000),
        ] {
            let res = handle_tool_call(&db, &add(tool, "too long"), &session).await;
            assert!(is_error(&res), "{res}");
            assert!(text(&res).contains("too long"), "{}", text(&res));
            assert!(text(&res).len() < 200, "error must not echo the input");
        }

        let events = db.get_all_events().await.unwrap();
        assert_eq!(events.len(), 1, "rejected calls inserted nothing");
        assert_eq!(events[0].tool, "claude-code", "session owner unchanged");
        assert_eq!(
            events[0].metadata.as_ref().unwrap()["reported_tool"],
            at_limit
        );

        // Same rule without a client identity.
        let anonymous = McpSession::new(false, None);
        let res = handle_tool_call(&db, &add("t".repeat(501), "anon"), &anonymous).await;
        assert!(is_error(&res));
        assert_eq!(db.get_all_events().await.unwrap().len(), 1);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_rollup_requires_client_identity() {
        let (db, test_dir) = setup_test_env("rollup_no_identity").await;
        let anonymous = McpSession::new(false, None);
        // Writes without an identity still work (recorded as "unknown").
        handle_tool_call(
            &db,
            &call(
                "traz_add",
                json!({ "type": "note", "title": "sub", "agent_id": "planner" }),
            ),
            &anonymous,
        )
        .await;

        let res = handle_tool_call(
            &db,
            &call(
                "traz_rollup",
                json!({ "agent_id": "planner", "summary": "s" }),
            ),
            &anonymous,
        )
        .await;
        assert!(is_error(&res));
        assert!(text(&res).contains("TRAZ_CLIENT_NAME"), "{}", text(&res));
        assert_eq!(
            db.get_all_events().await.unwrap().len(),
            1,
            "nothing deleted"
        );

        // A client literally named "unknown" shares the fallback name: refused too.
        let reserved = initialized_session("unknown");
        let res = handle_tool_call(
            &db,
            &call(
                "traz_rollup",
                json!({ "agent_id": "planner", "summary": "s" }),
            ),
            &reserved,
        )
        .await;
        assert!(is_error(&res));
        assert_eq!(
            db.get_all_events().await.unwrap().len(),
            1,
            "nothing deleted"
        );

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_rollup_cannot_be_redirected_by_tool_argument() {
        let (db, test_dir) = setup_test_env("rollup_redirect").await;
        let cursor = initialized_session("cursor");
        let claude = initialized_session("claude-code");
        for (session, title) in [(&cursor, "cursor sub"), (&claude, "claude sub")] {
            handle_tool_call(
                &db,
                &call(
                    "traz_add",
                    json!({ "type": "note", "title": title, "agent_id": "planner" }),
                ),
                session,
            )
            .await;
        }

        for key in ["tool", "target_tool"] {
            let res = handle_tool_call(
                &db,
                &call(
                    "traz_rollup",
                    json!({ "agent_id": "planner", "summary": "s", key: "claude-code" }),
                ),
                &cursor,
            )
            .await;
            assert!(is_error(&res), "{key}: {res}");
        }
        assert_eq!(
            db.get_all_events().await.unwrap().len(),
            2,
            "nothing deleted"
        );

        // Naming itself (any spelling that normalizes the same) or a blank value is fine.
        let res = handle_tool_call(
            &db,
            &call(
                "traz_rollup",
                json!({ "agent_id": "planner", "summary": "s", "tool": " Cursor ", "target_tool": "  " }),
            ),
            &cursor,
        )
        .await;
        assert!(!is_error(&res), "{res}");
        assert!(text(&res).contains("Rolled up 1 events"), "{}", text(&res));

        let titles: Vec<String> = db
            .get_all_events()
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert!(
            titles.contains(&"claude sub".to_string()),
            "other client's subagent kept: {titles:?}"
        );
        assert!(!titles.contains(&"cursor sub".to_string()));

        cleanup_test_env(test_dir);
    }

    async fn add_note(db: &Db, session: &McpSession, title: &str, agent: Option<&str>) {
        let mut args = json!({ "type": "note", "title": title });
        if let Some(agent) = agent {
            args["agent_id"] = json!(agent);
        }
        let res = handle_tool_call(db, &call("traz_add", args), session).await;
        assert!(!is_error(&res), "{res}");
    }

    async fn add_checkpoint(db: &Db, session: &McpSession, summary: &str, agent: Option<&str>) {
        let mut args = json!({ "summary": summary });
        if let Some(agent) = agent {
            args["agent_id"] = json!(agent);
        }
        let res = handle_tool_call(db, &call("traz_checkpoint", args), session).await;
        assert!(!is_error(&res), "{res}");
    }

    async fn all_titles(db: &Db) -> Vec<String> {
        db.get_all_events()
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.title)
            .collect()
    }

    #[tokio::test]
    async fn test_rollback_only_forgets_this_clients_events() {
        let (db, test_dir) = setup_test_env("rollback_client_scope").await;
        let claude = initialized_session("claude-code");
        let cursor = initialized_session("cursor");
        add_checkpoint(&db, &claude, "claude cp", None).await;
        add_checkpoint(&db, &cursor, "cursor cp", None).await;
        add_note(&db, &claude, "claude wrong path", None).await;
        add_note(&db, &cursor, "cursor work", None).await;

        let res = handle_tool_call(&db, &call("traz_rollback", json!({})), &claude).await;
        assert!(!is_error(&res), "{res}");
        assert!(
            text(&res).contains("forgot 1 event(s) written by 'claude-code'"),
            "{}",
            text(&res)
        );
        let titles = all_titles(&db).await;
        assert!(!titles.contains(&"claude wrong path".to_string()));
        for kept in ["claude cp", "cursor cp", "cursor work"] {
            assert!(titles.contains(&kept.to_string()), "{kept}: {titles:?}");
        }

        // Nothing left to forget: a successful no-op.
        let res = handle_tool_call(&db, &call("traz_rollback", json!({})), &claude).await;
        assert!(!is_error(&res), "{res}");
        assert!(
            text(&res).contains("Already at checkpoint"),
            "{}",
            text(&res)
        );

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_rollback_agent_id_selects_the_subagent() {
        let (db, test_dir) = setup_test_env("rollback_subagent").await;
        let claude = initialized_session("claude-code");
        add_checkpoint(&db, &claude, "main cp", None).await;
        add_checkpoint(&db, &claude, "planner cp", Some("planner")).await;
        add_note(&db, &claude, "main after", None).await;
        add_note(&db, &claude, "planner after", Some("planner")).await;

        let res = handle_tool_call(
            &db,
            &call("traz_rollback", json!({ "agent_id": "planner" })),
            &claude,
        )
        .await;
        assert!(!is_error(&res), "{res}");
        assert!(
            text(&res).contains("'claude-code/planner'"),
            "{}",
            text(&res)
        );
        let titles = all_titles(&db).await;
        assert!(!titles.contains(&"planner after".to_string()));
        assert!(titles.contains(&"main after".to_string()));

        // A subagent with no checkpoint of its own is refused, not rolled
        // back to the main agent's checkpoint.
        add_note(&db, &claude, "coder after", Some("coder")).await;
        let res = handle_tool_call(
            &db,
            &call("traz_rollback", json!({ "agent_id": "coder" })),
            &claude,
        )
        .await;
        assert!(is_error(&res));
        assert!(
            text(&res).contains("No checkpoint by 'claude-code/coder'"),
            "{}",
            text(&res)
        );
        assert!(all_titles(&db).await.contains(&"coder after".to_string()));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_rollback_requires_client_identity() {
        let (db, test_dir) = setup_test_env("rollback_no_identity").await;
        let anonymous = McpSession::new(false, None);
        add_checkpoint(&db, &anonymous, "cp", None).await;
        add_note(&db, &anonymous, "after", None).await;

        for session in [&anonymous, &initialized_session("unknown")] {
            let res = handle_tool_call(&db, &call("traz_rollback", json!({})), session).await;
            assert!(is_error(&res), "{res}");
            assert!(text(&res).contains("TRAZ_CLIENT_NAME"), "{}", text(&res));
        }
        assert_eq!(all_titles(&db).await.len(), 2, "nothing deleted");

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_rollback_rejects_redirects_and_malformed_arguments() {
        let (db, test_dir) = setup_test_env("rollback_bad_args").await;
        let claude = initialized_session("claude-code");
        let cursor = initialized_session("cursor");
        add_checkpoint(&db, &cursor, "cursor cp", None).await;
        add_note(&db, &cursor, "cursor after", None).await;
        add_checkpoint(&db, &claude, "claude cp", None).await;
        add_note(&db, &claude, "claude after", None).await;

        for args in [
            json!({ "tool": "cursor" }),
            json!({ "target_tool": "cursor" }),
            json!({ "tool": 7 }),
            json!({ "agent_id": 7 }),
            json!({ "agent_id": ["planner"] }),
        ] {
            let res = handle_tool_call(&db, &call("traz_rollback", args.clone()), &claude).await;
            assert!(is_error(&res), "{args}: {res}");
        }
        // Non-string tool arguments cannot redirect a rollup either.
        let res = handle_tool_call(
            &db,
            &call(
                "traz_rollup",
                json!({ "agent_id": "planner", "summary": "s", "tool": { "name": "cursor" } }),
            ),
            &claude,
        )
        .await;
        assert!(is_error(&res), "{res}");
        assert_eq!(all_titles(&db).await.len(), 4, "nothing deleted");

        // Naming itself, a blank value or a null agent_id is fine.
        let res = handle_tool_call(
            &db,
            &call(
                "traz_rollback",
                json!({ "tool": " Claude Code ", "target_tool": "", "agent_id": null }),
            ),
            &claude,
        )
        .await;
        assert!(!is_error(&res), "{res}");
        let titles = all_titles(&db).await;
        assert!(!titles.contains(&"claude after".to_string()));
        assert!(titles.contains(&"cursor after".to_string()));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_destructive_tools_reject_malformed_or_unknown_arguments() {
        let (db, test_dir) = setup_test_env("destructive_bad_args").await;
        let claude = initialized_session("claude-code");
        add_checkpoint(&db, &claude, "main cp", None).await;
        add_checkpoint(&db, &claude, "planner cp", Some("planner")).await;
        add_note(&db, &claude, "main after", None).await;
        add_note(&db, &claude, "planner after", Some("planner")).await;
        let raw = |name: &str, arguments: Value| json!({ "params": { "name": name, "arguments": arguments } });

        for (name, arguments, expect) in [
            // A misspelled agent_id would otherwise roll back the main agent.
            (
                "traz_rollback",
                json!({ "agentId": "planner" }),
                "no argument \"agentId\". It takes: agent_id, confirm, dry_run.",
            ),
            (
                "traz_rollback",
                json!({ "agent": "planner" }),
                "no argument \"agent\"",
            ),
            (
                "traz_rollback",
                json!({ "agent_id": "" }),
                "must not be empty",
            ),
            (
                "traz_rollback",
                json!({ "agent_id": "   " }),
                "must not be empty",
            ),
            // A non-object container would otherwise read as "no arguments".
            (
                "traz_rollback",
                json!(["planner"]),
                "must be a JSON object, not [\"planner\"]",
            ),
            ("traz_rollback", json!("planner"), "must be a JSON object"),
            ("traz_rollback", json!(1), "must be a JSON object"),
            ("traz_rollback", json!(true), "must be a JSON object"),
            (
                "traz_rollup",
                json!({ "agent_id": "planner", "summary": "s", "agentID": "x" }),
                "no argument \"agentID\"",
            ),
            (
                "traz_rollup",
                json!(["planner", "s"]),
                "must be a JSON object",
            ),
        ] {
            let res = handle_tool_call(&db, &raw(name, arguments.clone()), &claude).await;
            assert!(is_error(&res), "{name} {arguments}: {res}");
            assert!(
                text(&res).contains(expect),
                "{name} {arguments}: {}",
                text(&res)
            );
            assert!(text(&res).contains("Nothing was deleted"), "{}", text(&res));
        }
        assert_eq!(all_titles(&db).await.len(), 4, "nothing deleted");

        // Many unknown names are listed briefly, with a count of the rest.
        let many: serde_json::Map<String, Value> =
            (0..8).map(|i| (format!("k{i}"), json!(1))).collect();
        let res = handle_tool_call(&db, &raw("traz_rollback", Value::Object(many)), &claude).await;
        assert!(text(&res).contains("and 3 more"), "{}", text(&res));

        // Missing or null arguments mean none were given: the main agent.
        for req in [
            json!({ "params": { "name": "traz_rollback" } }),
            raw("traz_rollback", Value::Null),
        ] {
            let res = handle_tool_call(&db, &req, &claude).await;
            assert!(!is_error(&res), "{req}: {res}");
        }
        let titles = all_titles(&db).await;
        assert!(!titles.contains(&"main after".to_string()));
        assert!(titles.contains(&"planner after".to_string()));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_rollback_without_checkpoint_deletes_nothing() {
        let (db, test_dir) = setup_test_env("rollback_no_cp").await;
        let claude = initialized_session("claude-code");
        let cursor = initialized_session("cursor");
        add_checkpoint(&db, &cursor, "cursor cp", None).await;
        add_note(&db, &claude, "claude note", None).await;

        let res = handle_tool_call(&db, &call("traz_rollback", json!({})), &claude).await;
        assert!(is_error(&res));
        let msg = text(&res);
        assert!(msg.contains("No checkpoint by 'claude-code'"), "{msg}");
        assert!(msg.contains("nothing was deleted"), "{msg}");
        assert!(msg.contains("1 checkpoint(s)"), "{msg}");
        assert_eq!(all_titles(&db).await.len(), 2);

        cleanup_test_env(test_dir);
    }

    // ── dry_run and confirm (#38) ───────────────────────────────────────────

    /// A session that also has the experimental tools (`traz_compress`).
    fn experimental_session(client: &str) -> McpSession {
        let mut session = McpSession::new(true, None);
        handle_initialize(
            &mut session,
            Some(&json!({ "clientInfo": { "name": client, "version": "1" } })),
            "2025-11-25",
        );
        session
    }

    /// A database where each destructive tool has `count` events to delete:
    /// the main agent's since its checkpoint, the subagent `planner`'s, and
    /// events older than 30 days. Returns it with one call per tool.
    async fn db_to_delete_from(
        name: &str,
        count: usize,
    ) -> (
        Db,
        std::path::PathBuf,
        McpSession,
        [(&'static str, Value); 3],
    ) {
        let (mut db, test_dir) = setup_test_env(name).await;
        db.config.confirm_above = traz_core::config::DEFAULT_CONFIRM_ABOVE;
        db.config.backup_keep = 5;
        let session = experimental_session("claude-code");
        for i in 0..count {
            let mut old = Event::new(
                "cursor".into(),
                "bug_fix".into(),
                format!("old {i}"),
                None,
                None,
                None,
            );
            old.timestamp = chrono::Utc::now() - chrono::Duration::days(60);
            db.insert_event(&old).await.unwrap();
        }
        add_checkpoint(&db, &session, "main cp", None).await;
        for i in 0..count {
            add_note(&db, &session, &format!("main {i}"), None).await;
            add_note(&db, &session, &format!("planner {i}"), Some("planner")).await;
        }
        let calls = [
            ("traz_rollback", json!({})),
            (
                "traz_rollup",
                json!({ "agent_id": "planner", "summary": "Planned" }),
            ),
            (
                "traz_compress",
                json!({ "days": 30, "summary": "Old work" }),
            ),
        ];
        (db, test_dir, session, calls)
    }

    /// `arguments` with `extra` added.
    fn with(arguments: &Value, extra: Value) -> Value {
        let mut merged = arguments.clone();
        for (key, value) in extra.as_object().unwrap() {
            merged[key] = value.clone();
        }
        merged
    }

    #[tokio::test]
    async fn test_dry_run_deletes_nothing_and_lists_the_events() {
        let (db, test_dir, session, calls) = db_to_delete_from("dry_run", 2).await;
        let before = all_titles(&db).await;

        for ((name, arguments), listed) in calls.iter().zip(["main", "planner", "old"]) {
            for extra in [
                json!({ "dry_run": true }),
                // A dry run stays one, whatever else is passed.
                json!({ "dry_run": true, "confirm": true }),
            ] {
                let arguments = with(arguments, extra);
                let res = handle_tool_call(&db, &call(name, arguments), &session).await;
                assert!(!is_error(&res), "{name}: {res}");
                let text = text(&res);
                assert!(
                    text.starts_with(&format!(
                        "Dry run, nothing was deleted. {name} would delete 2 event(s) "
                    )),
                    "{text}"
                );
                let lines: Vec<&str> = text.lines().skip(1).collect();
                assert_eq!(lines.len(), 2, "{text}");
                assert!(lines[0].contains(&format!("] {listed} 1 (")), "{text}");
                assert!(lines[1].contains(&format!("] {listed} 0 (")), "{text}");
                assert!(!text.contains("needs confirm"), "{text}");
            }
        }
        assert_eq!(all_titles(&db).await, before, "nothing deleted");
        assert!(db.backups().unwrap().is_empty(), "nothing backed up");

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_dry_run_needs_no_summary_but_a_delete_does() {
        let (db, test_dir, session, _) = db_to_delete_from("dry_run_summary", 1).await;
        let before = all_titles(&db).await;
        for (name, arguments) in [
            ("traz_rollup", json!({ "agent_id": "planner" })),
            ("traz_compress", json!({ "days": 30 })),
        ] {
            let dry_run = with(&arguments, json!({ "dry_run": true }));
            let res = handle_tool_call(&db, &call(name, dry_run), &session).await;
            assert!(!is_error(&res), "{name}: {res}");

            for extra in [json!({}), json!({ "confirm": true })] {
                let arguments = with(&arguments, extra);
                let res = handle_tool_call(&db, &call(name, arguments), &session).await;
                assert!(is_error(&res), "{name}: {res}");
                assert!(text(&res).contains("summary"), "{}", text(&res));
            }
            // A summary the delete would refuse is refused by the dry run too.
            let blank = with(&arguments, json!({ "dry_run": true, "summary": " " }));
            let res = handle_tool_call(&db, &call(name, blank), &session).await;
            assert!(is_error(&res), "{name}: {res}");
        }
        assert_eq!(all_titles(&db).await, before);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_large_delete_without_confirm_is_refused() {
        // One more than the default limit.
        let (db, test_dir, session, calls) = db_to_delete_from("needs_confirm", 21).await;
        let before = all_titles(&db).await;

        for (name, arguments) in &calls {
            for extra in [
                json!({}),
                json!({ "confirm": false }),
                json!({ "confirm": null, "dry_run": false }),
            ] {
                let arguments = with(arguments, extra);
                let res = handle_tool_call(&db, &call(name, arguments), &session).await;
                assert!(is_error(&res), "{name}: {res}");
                let text = text(&res);
                assert!(
                    text.starts_with(&format!(
                        "Nothing was deleted. {name} would delete 21 event(s) "
                    )),
                    "{text}"
                );
                assert!(
                    text.contains("deleting more than 20 needs confirm: true"),
                    "{text}"
                );
                // The newest ten, and how many more.
                assert_eq!(text.matches("\n- #").count(), 10, "{text}");
                assert!(text.contains("\n- … and 11 more (#"), "{text}");
            }
            // The dry run says so beforehand.
            let dry_run = with(arguments, json!({ "dry_run": true }));
            let res = handle_tool_call(&db, &call(name, dry_run), &session).await;
            assert!(
                text(&res).ends_with("More than 20 events, so deleting them needs confirm: true."),
                "{}",
                text(&res)
            );
        }
        assert_eq!(all_titles(&db).await, before, "nothing deleted");
        assert!(db.backups().unwrap().is_empty(), "nothing backed up");

        // Confirmed, each one deletes its own 21 events.
        for ((name, arguments), listed) in calls.iter().zip(["main", "planner", "old"]) {
            let confirmed = with(arguments, json!({ "confirm": true }));
            let res = handle_tool_call(&db, &call(name, confirmed), &session).await;
            assert!(!is_error(&res), "{name}: {res}");
            let titles = all_titles(&db).await;
            for i in 0..21 {
                let title = format!("{listed} {i}");
                assert!(!titles.contains(&title), "{name} kept '{title}'");
            }
        }
        assert_eq!(db.backups().unwrap().len(), 3);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_deletes_up_to_the_limit_need_no_confirm() {
        let (db, test_dir, session, calls) = db_to_delete_from("within_limit", 20).await;
        for (name, arguments) in &calls {
            let res = handle_tool_call(&db, &call(name, arguments.clone()), &session).await;
            assert!(!is_error(&res), "{name}: {res}");
            assert!(text(&res).contains("20 event"), "{}", text(&res));
        }
        // Only the checkpoint and the two summaries are left.
        assert_eq!(all_titles(&db).await.len(), 3);
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_confirm_limit_follows_the_setting() {
        let (mut db, test_dir, session, calls) = db_to_delete_from("limit_setting", 1).await;
        db.config.confirm_above = 0;
        for (name, arguments) in &calls {
            let res = handle_tool_call(&db, &call(name, arguments.clone()), &session).await;
            assert!(is_error(&res), "{name}: {res}");
            assert!(text(&res).contains("more than 0 needs"), "{}", text(&res));
        }
        for (name, limit) in [("traz_rollback", 0), ("traz_rollup", 35)] {
            let tools = build_tool_definitions(false, limit);
            let tool = tools.as_array().unwrap().iter().find(|t| t["name"] == name);
            assert_eq!(
                tool.unwrap()["inputSchema"]["properties"]["confirm"]["description"],
                format!("Must be true to delete more than {limit} events")
            );
        }
        cleanup_test_env(test_dir);
    }

    /// Ignoring a flag traz cannot read would delete what was meant to be only
    /// looked at.
    #[tokio::test]
    async fn test_unreadable_dry_run_or_confirm_deletes_nothing() {
        let (db, test_dir, session, calls) = db_to_delete_from("bad_flags", 1).await;
        let before = all_titles(&db).await;
        for (name, arguments) in &calls {
            for (extra, expect) in [
                (json!({ "dry_run": "yes" }), "must be true or false, not"),
                (json!({ "dry_run": 1 }), "must be true or false, not 1."),
                (json!({ "dry_run": "" }), "must be true or false, not"),
                (json!({ "confirm": " " }), "must be true or false, not"),
                (json!({ "confirm": "yes" }), "must be true or false, not"),
                (json!({ "dryRun": true }), "no argument \"dryRun\""),
                (json!({ "dry-run": true }), "no argument \"dry-run\""),
            ] {
                let arguments = with(arguments, extra.clone());
                let res = handle_tool_call(&db, &call(name, arguments), &session).await;
                assert!(is_error(&res), "{name} {extra}: {res}");
                assert!(text(&res).contains(expect), "{name} {extra}: {res}");
                assert!(text(&res).contains("Nothing was deleted"), "{res}");
            }
            // Some clients send every value as text.
            let as_text = with(arguments, json!({ "dry_run": "true", "confirm": "true" }));
            let res = handle_tool_call(&db, &call(name, as_text), &session).await;
            assert!(!is_error(&res), "{name}: {res}");
            assert!(text(&res).contains("would delete 1 event"), "{res}");
        }
        // traz_delete has no dry run, and must not delete when asked for one.
        let id = db.get_last_event_id().await.unwrap().unwrap();
        for extra in [json!({ "dry_run": true }), json!({ "confirm": false })] {
            let arguments = with(&json!({ "id": id }), extra);
            let res = handle_tool_call(&db, &call("traz_delete", arguments), &session).await;
            assert!(is_error(&res), "{res}");
        }
        assert_eq!(all_titles(&db).await, before, "nothing deleted");

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_listed_events_take_one_line_each() {
        let (db, test_dir) = setup_test_env("listed_lines").await;
        let session = initialized_session("claude-code");
        add_checkpoint(&db, &session, "cp", None).await;
        let first = db.get_last_event_id().await.unwrap().unwrap() + 1;
        add_note(&db, &session, "a\n- #1 not an entry\u{2028}Really", None).await;
        add_note(&db, &session, &"é".repeat(200), None).await;
        let ids = [first, first + 1];

        let list = list_events(&db, &ids, 5).await.unwrap();
        let lines: Vec<&str> = list.lines().skip(1).collect();
        assert_eq!(lines.len(), 2, "{list}");
        assert!(
            lines[0].contains(&format!("{}… (", "é".repeat(60))),
            "{list}"
        );
        assert!(
            lines[1].contains("[note] a - #1 not an entry Really (claude-code"),
            "{list}"
        );
        assert!(!list.contains('\u{2028}'));

        // Only the newest are listed; the rest are counted, with their IDs.
        let list = list_events(&db, &ids, 1).await.unwrap();
        assert!(
            list.ends_with(&format!("\n- … and 1 more (#{first})")),
            "{list}"
        );
        let many: Vec<i64> = (1..=9).collect();
        let list = list_events(&db, &many, 0).await.unwrap();
        assert_eq!(list, "\n- … and 9 more (#1 to #9)");
        assert_eq!(list_events(&db, &[], 5).await.unwrap(), "");

        cleanup_test_env(test_dir);
    }

    #[test]
    fn test_traz_rollback_schema_accepts_optional_agent_id() {
        let tools = build_tool_definitions(false, 20);
        let rollback = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "traz_rollback")
            .unwrap();
        assert_eq!(
            rollback["inputSchema"]["properties"]["agent_id"]["type"],
            "string"
        );
        assert_eq!(rollback["inputSchema"]["required"], json!([]));
    }

    #[test]
    fn test_traz_add_tool_argument_is_optional_in_schema() {
        let tools = build_tool_definitions(false, 20);
        let add = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "traz_add")
            .unwrap();
        let required: Vec<&str> = add["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(required, vec!["type", "title"]);
    }

    #[tokio::test]
    async fn test_handle_tool_call_unknown_and_experimental() {
        let (db, test_dir) = setup_test_env("unknown_experimental").await;

        // 1. Unknown tool
        let unknown_payload = json!({
            "params": {
                "name": "traz_unknown_tool",
                "arguments": {}
            }
        });
        let res = handle_tool_call(&db, &unknown_payload, &McpSession::new(false, None)).await;
        assert_eq!(res["isError"], true);

        // 2. Experimental tool with experimental = false
        let exp_payload = json!({
            "params": {
                "name": "traz_timeline",
                "arguments": {}
            }
        });
        let res_exp_false =
            handle_tool_call(&db, &exp_payload, &McpSession::new(false, None)).await;
        assert_eq!(res_exp_false["isError"], true);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_context() {
        let (db, test_dir) = setup_test_env("context").await;

        let event = Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "MCP context testing".to_string(),
            None,
            None,
            None,
        )
        .with_branch(Some("main".to_string()));
        db.insert_event(&event).await.unwrap();

        let context_payload = json!({
            "params": {
                "name": "traz_context",
                "arguments": {
                    "limit": 5,
                    "format": "markdown"
                }
            }
        });

        let res = handle_tool_call(&db, &context_payload, &McpSession::new(false, None)).await;
        assert!(res.get("isError").is_none());
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("MCP context testing"));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_show_and_diff() {
        let (db, test_dir) = setup_test_env("show_diff").await;

        let event = Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Testing show and diff".to_string(),
            None,
            None,
            None,
        )
        .with_diff("--- a/f\n+++ b/f\n+hello".to_string());

        let id = db.insert_event(&event).await.unwrap();

        // 1. traz_show
        let show_payload = json!({
            "params": {
                "name": "traz_show",
                "arguments": {
                    "id": id
                }
            }
        });
        let res_show = handle_tool_call(&db, &show_payload, &McpSession::new(false, None)).await;
        assert!(res_show.get("isError").is_none());
        let text_show = res_show["content"][0]["text"].as_str().unwrap();
        assert!(text_show.contains("Testing show and diff"));

        // 2. traz_diff
        let diff_payload = json!({
            "params": {
                "name": "traz_diff",
                "arguments": {
                    "id": id
                }
            }
        });
        let res_diff = handle_tool_call(&db, &diff_payload, &McpSession::new(false, None)).await;
        assert!(res_diff.get("isError").is_none());
        let text_diff = res_diff["content"][0]["text"].as_str().unwrap();
        assert!(text_diff.contains("+hello"));

        // 3. traz_show missing event -> isError=true
        let show_missing = json!({
            "params": {
                "name": "traz_show",
                "arguments": {
                    "id": 99999
                }
            }
        });
        let res_show_missing =
            handle_tool_call(&db, &show_missing, &McpSession::new(false, None)).await;
        assert_eq!(res_show_missing["isError"], true);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_recap() {
        let (db, test_dir) = setup_test_env("recap").await;

        let event = Event::new(
            "cursor".to_string(),
            "bug_fix".to_string(),
            "Recap item test".to_string(),
            None,
            None,
            None,
        );
        db.insert_event(&event).await.unwrap();

        let recap_payload = json!({
            "params": {
                "name": "traz_recap",
                "arguments": {
                    "hours": 12,
                    "format": "markdown"
                }
            }
        });

        let res = handle_tool_call(&db, &recap_payload, &McpSession::new(false, None)).await;
        assert!(res.get("isError").is_none());
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Recap"));
        assert!(text.contains("Recap item test"));

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_experimental_enabled() {
        let (db, test_dir) = setup_test_env("experimental").await;

        let event = Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Exp event".to_string(),
            None,
            None,
            None,
        );
        let id = db.insert_event(&event).await.unwrap();

        // 1. traz_timeline
        let timeline_payload = json!({
            "params": {
                "name": "traz_timeline",
                "arguments": {}
            }
        });
        let res_timeline =
            handle_tool_call(&db, &timeline_payload, &McpSession::new(true, None)).await;
        assert!(res_timeline.get("isError").is_none());
        assert!(
            res_timeline["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Exp event")
        );

        // 2. traz_delete
        let delete_payload = json!({
            "params": {
                "name": "traz_delete",
                "arguments": {
                    "id": id
                }
            }
        });
        let res_delete = handle_tool_call(&db, &delete_payload, &McpSession::new(true, None)).await;
        assert!(res_delete.get("isError").is_none());
        assert!(
            res_delete["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("deleted")
        );

        // Verify it was deleted
        assert!(db.get_event(id).await.unwrap().is_none());

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_bad_arguments() {
        let (db, test_dir) = setup_test_env("bad_arguments").await;

        // 1. traz_search missing query
        let bad_search = json!({
            "params": {
                "name": "traz_search",
                "arguments": {}
            }
        });
        let res_search = handle_tool_call(&db, &bad_search, &McpSession::new(false, None)).await;
        assert_eq!(res_search["isError"], true);
        assert!(
            res_search["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Missing required argument")
        );

        // 2. traz_show missing id
        let bad_show = json!({
            "params": {
                "name": "traz_show",
                "arguments": {}
            }
        });
        let res_show = handle_tool_call(&db, &bad_show, &McpSession::new(false, None)).await;
        assert_eq!(res_show["isError"], true);

        // 3. traz_diff bad id format
        let bad_diff = json!({
            "params": {
                "name": "traz_diff",
                "arguments": {
                    "id": "not_an_integer"
                }
            }
        });
        let res_diff = handle_tool_call(&db, &bad_diff, &McpSession::new(false, None)).await;
        assert_eq!(res_diff["isError"], true);

        cleanup_test_env(test_dir);
    }

    /// Tools that change nothing, and answer in spite of an unknown argument.
    const READING_TOOLS: [&str; 12] = [
        "traz_boot",
        "traz_active",
        "traz_recent",
        "traz_search",
        "traz_context",
        "traz_stats",
        "traz_recap",
        "traz_show",
        "traz_diff",
        "traz_notes",
        "traz_prompts",
        "traz_timeline",
    ];

    /// Whatever a wrong argument means, every tool says so, and does nothing if
    /// it would save or delete something.
    #[tokio::test]
    async fn every_tool_says_what_is_wrong_with_its_arguments() {
        // The answers can name this folder, so it is not called "wrong" itself.
        let (mut db, test_dir) = setup_test_env("arguments").await;
        db.config.save_prompts = Some(true);
        let mut session = experimental_session("claude-code");
        session.live = active::Live::at(&test_dir.join("live.db"));
        add_checkpoint(&db, &session, "cp", None).await;
        add_note(&db, &session, "a note", None).await;
        let before = all_titles(&db).await;

        let tools = offered_tools(&db, &session);
        for tool in tools.as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let ask = async |arguments: Value| {
                let res = handle_tool_call(&db, &call(name, arguments), &session).await;
                (is_error(&res), text(&res).to_owned())
            };
            let nothing = nothing_changed(name);
            let only_reads = READING_TOOLS.contains(&name);
            assert_eq!(nothing.is_empty(), only_reads, "{name}");
            let hint = &tool["annotations"]["readOnlyHint"];
            assert_eq!(hint, &json!(only_reads), "{name}");

            let properties = tool["inputSchema"]["properties"].as_object().unwrap();
            let required = tool["inputSchema"]["required"].as_array();
            let needs_none = required.is_none_or(Vec::is_empty);
            let (failed, message) = ask(json!({ "wrong": 1 })).await;
            assert_eq!(failed, !(nothing.is_empty() && needs_none), "{message}");
            let mut start = format!("{name} has no argument \"wrong\". It takes: ");
            if properties.is_empty() {
                assert!(!message.contains("wrong"), "{message}");
            } else {
                if !failed {
                    start.insert_str(0, "Ignored: ");
                }
                assert!(message.starts_with(&start), "{message}");
                assert!(message.ends_with(nothing), "{message}");
            }

            for (argument, property) in properties {
                // No type is written in a way that the check does not know.
                let kind = property["type"].as_str().unwrap();
                assert!(
                    ["string", "integer", "boolean", "array"].contains(&kind),
                    "{name} {argument}: {kind}"
                );
                let (failed, message) = ask(json!({ argument: { "a": 1 } })).await;
                assert!(failed, "{name}: {message}");
                let start = format!("Argument '{argument}' of {name} must be ");
                assert!(message.starts_with(&start), "{message}");
                assert!(message.ends_with(nothing), "{message}");
            }
            for argument in required.into_iter().flatten() {
                let mut others = json!({});
                for (other, property) in properties {
                    if other != argument {
                        others[other] = match property["type"].as_str() {
                            Some("integer") => json!(5),
                            Some("boolean") => json!(true),
                            Some("array") => json!([]),
                            _ => property["enum"].get(0).cloned().unwrap_or(json!("x")),
                        };
                    }
                }
                let (failed, message) = ask(others).await;
                let argument = argument.as_str().unwrap();
                let start = format!("Missing required argument: {argument} (");
                assert!(failed && message.starts_with(&start), "{name}: {message}");
                assert!(message.ends_with(nothing), "{message}");
            }
        }
        assert_eq!(all_titles(&db).await, before);
        assert!(db.notes().await.unwrap().is_empty());

        // The instructions ask for this format, whether a tool has one or not.
        for name in ["traz_stats", "traz_recent", "traz_notes", "traz_recap"] {
            let dense = call(name, json!({ "format": "dense" }));
            let res = handle_tool_call(&db, &dense, &session).await;
            assert!(!is_error(&res), "{name}: {res}");
        }
        let json_format = call("traz_recent", json!({ "format": "json" }));
        let res = handle_tool_call(&db, &json_format, &session).await;
        assert_eq!(
            text(&res),
            "Argument 'format' of traz_recent must be one of \"markdown\", \"dense\", \"toon\", \
             not \"json\"."
        );

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn prompts_can_be_read_only_while_they_are_saved() {
        let (mut db, test_dir) = setup_test_env("prompts_setting").await;
        let session = initialized_session("claude-code");
        let prompt = traz_db::NewPrompt {
            tool: "claude-code",
            text: "Why is it slow?",
            ..Default::default()
        };
        db.save_prompt(&prompt).await.unwrap();
        for (setting, readable) in [(None, false), (Some(true), true), (Some(false), false)] {
            db.config.save_prompts = setting;
            for (tool, arguments) in [
                ("traz_prompts", json!({})),
                ("traz_prompts", json!({ "id": "p1" })),
                ("traz_show", json!({ "id": "p1" })),
            ] {
                let res = handle_tool_call(&db, &call(tool, arguments), &session).await;
                assert_eq!(is_error(&res), !readable, "{setting:?} {tool}: {res}");
                assert_eq!(text(&res).contains("Why is it slow?"), readable, "{res}");
            }
        }
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn other_agents_are_shown_only_where_they_are_kept() {
        let (db, test_dir) = setup_test_env("other_agents").await;
        let mut session = initialized_session("claude-code");
        for live in [None, active::Live::at(&test_dir.join("live.db"))] {
            let is_kept = live.is_some();
            session.live = live;
            let tools = offered_tools(&db, &session);
            let mut tools = tools.as_array().unwrap().iter();
            let is_listed = tools.any(|tool| tool["name"] == "traz_active");
            assert_eq!(is_listed, is_kept);
            let res = handle_tool_call(&db, &call("traz_active", json!({})), &session).await;
            assert_eq!(is_error(&res), !is_kept, "{res}");
        }
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn an_event_is_saved_whole_or_not_at_all() {
        let (db, test_dir) = setup_test_env("add_arguments").await;
        let session = initialized_session("claude-code");
        let add = async |arguments: Value| {
            let res = handle_tool_call(&db, &call("traz_add", arguments), &session).await;
            (is_error(&res), text(&res).to_owned())
        };
        for (arguments, message) in [
            (
                json!({ "event_type": "bug_fix", "title": "a" }),
                "traz_add has no argument \"event_type\". It takes: agent_id, diff, files, \
                 session_id, summary, supersedes, tags, title, tool, type. Nothing was saved.",
            ),
            (
                json!({ "type": "bug_fix", "title": "a", "files": "src/a.rs" }),
                "Argument 'files' of traz_add must be a list such as [\"src/a.rs\", \
                 \"src/b.rs\"], not \"src/a.rs\". Nothing was saved.",
            ),
        ] {
            assert_eq!(add(arguments).await, (true, message.to_owned()));
        }
        assert!(db.get_all_events().await.unwrap().is_empty());

        // A list sent as text used to be lost.
        let (failed, message) = add(json!({
            "type": "Bugfix", "title": "a", "files": "[\"src/a.rs\", \"b.rs\"]"
        }))
        .await;
        assert!(!failed, "{message}");
        let event = db.get_all_events().await.unwrap().remove(0);
        assert_eq!(event.files.unwrap(), ["src/a.rs", "b.rs"]);
        assert_eq!(event.event_type, "bug_fix");
        let id = event.id.unwrap();
        assert_eq!(
            message,
            format!("Event created with ID {id} and the type bug_fix")
        );
        // Other types are kept as they are.
        let (_, message) = add(json!({ "type": "Design review", "title": "b" })).await;
        assert_eq!(message, format!("Event created with ID {}", id + 1));
        let event = db.get_event(id + 1).await.unwrap().unwrap();
        assert_eq!(event.event_type, "Design review");

        // Gemini CLI and Antigravity add arguments of their own to every call.
        let (failed, message) = add(json!({
            "type": "decision", "title": "c", "files": "", "wait_for_previous": true,
            "toolAction": "Saving", "toolSummary": "a decision"
        }))
        .await;
        assert!(!failed, "{message}");
        assert_eq!(message, format!("Event created with ID {}", id + 2));
        assert_eq!(db.get_event(id + 2).await.unwrap().unwrap().files, None);

        // An event's ID works as it is written in traz's own answers.
        for id in [json!(id), json!(format!("#{id}")), json!(id.to_string())] {
            let show = call("traz_show", json!({ "id": id }));
            let res = handle_tool_call(&db, &show, &session).await;
            assert!(text(&res).contains("src/a.rs"), "{res}");
        }

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn the_memory_of_one_agent_can_be_read_alone() {
        let (db, test_dir) = setup_test_env("one_agent").await;
        let session = McpSession::new(false, None);
        let ask = |tool: &'static str, filter: Value| {
            let (db, session) = (&db, &session);
            async move {
                let mut arguments = filter;
                if tool == "traz_search" {
                    arguments["query"] = json!("parser");
                }
                let res = handle_tool_call(db, &call(tool, arguments), session).await;
                assert!(!is_error(&res), "{res}");
                text(&res).to_owned()
            }
        };
        let readers = ["traz_recent", "traz_context", "traz_search", "traz_recap"];
        for reader in readers {
            // An empty memory has no names to choose from.
            let answer = ask(reader, json!({ "tool": "cursor" })).await;
            assert!(!answer.contains("Its tools"), "{reader}: {answer}");
            assert_eq!(
                ask(reader, json!({ "agent_id": "planner" })).await,
                "This memory has no events from the agent \"planner\". Its events have no \
                 agent_id."
            );
        }

        let titles = [
            ("claude-code", None, "Parser of the main agent"),
            ("claude-code", Some("planner"), "Parser of its planner"),
            ("cursor", Some("planner"), "Parser of another planner"),
        ];
        for (tool, agent, title) in titles {
            let [tool, kind, title] = [tool, "feature", title].map(String::from);
            let mut event = Event::new(tool, kind, title, None, None, None)
                .with_branch(Some("main".to_owned()));
            event.agent_id = agent.map(str::to_owned);
            db.insert_event(&event).await.unwrap();
        }
        for reader in readers {
            for (filter, wanted) in [
                (json!({}), vec![0, 1, 2]),
                (json!({ "agent_id": "", "tool": " " }), vec![0, 1, 2]),
                (json!({ "agent_id": " planner " }), vec![1, 2]),
                (json!({ "tool": "Claude Code" }), vec![0, 1]),
                (
                    json!({ "tool": "claude-code", "agent_id": "planner" }),
                    vec![1],
                ),
            ] {
                for format in FORMATS {
                    let mut filter = filter.clone();
                    filter["format"] = json!(format);
                    let answer = ask(reader, filter).await;
                    for (index, (_, _, title)) in titles.iter().enumerate() {
                        let is_shown = answer.contains(title);
                        assert_eq!(is_shown, wanted.contains(&index), "{reader}: {answer}");
                    }
                }
            }
            assert_eq!(
                ask(reader, json!({ "agent_id": "Planner" })).await,
                "This memory has no events from the agent \"Planner\". Its agents: planner (2)."
            );
            assert_eq!(
                ask(reader, json!({ "agent_id": "reviewer", "tool": "cursor" })).await,
                "This memory has no events from the agent \"reviewer\" of the tool \"cursor\". \
                 That tool's agents: planner (1)."
            );
            assert_eq!(
                ask(reader, json!({ "tool": "codex" })).await,
                "This memory has no events from the tool \"codex\". Its tools: claude-code (2), \
                 cursor (1). Leave out `tool` for the events of all of them."
            );
        }

        // An ID that somebody saved with blanks, and one that is long.
        let long = format!(
            "reviewer-{}",
            "3f2b8c1e-7d44-4b9a-9c1e-5a6b7c8d9e0f".repeat(2)
        );
        for (agent, title) in [
            (" tester\n1 ", "Lexer of the tester"),
            (long.as_str(), "Lexer of the reviewer"),
        ] {
            let arguments = json!({ "type": "test", "title": title, "agent_id": agent });
            let res = handle_tool_call(&db, &call("traz_add", arguments), &session).await;
            assert!(!is_error(&res), "{res}");
        }
        let answer = ask("traz_recent", json!({ "agent_id": "nobody" })).await;
        for (agent, title) in [
            ("tester 1", "Lexer of the tester"),
            (long.as_str(), "Lexer of the reviewer"),
        ] {
            // What the answer names can be asked for.
            assert!(answer.contains(&format!("{agent} (1)")), "{answer}");
            for agent in [agent.to_owned(), format!(" {agent}\n")] {
                let found = ask("traz_recent", json!({ "agent_id": agent })).await;
                assert!(found.contains(title), "{found}");
                assert_eq!(found.matches("Lexer").count(), 1, "{found}");
            }
        }

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn a_search_filter_without_events_names_the_ones_there_are() {
        let (db, test_dir) = setup_test_env("search_filters").await;
        let ask = async |filter: Value| {
            let mut arguments = filter;
            arguments["query"] = json!("parser");
            search_text(&db, arguments).await
        };
        // There is nothing to name yet.
        let text = ask(json!({ "type": "bugfix", "tag": "x" })).await;
        assert_eq!(
            text,
            "[search] No events found matching \"parser\" with the type \"bugfix\" and with \
             the tag \"x\""
        );

        for (tool, kind, title) in [
            ("git", "commit", "Parser commit"),
            ("git", "commit", "Parser again"),
            ("claude-code", "bug_fix", "Parser fix"),
            // Saved before traz_add knew that this is a bug_fix.
            ("claude-code", "bugfix", "Parser hotfix"),
        ] {
            let [tool, kind, title] = [tool, kind, title].map(String::from);
            let event = Event::new(tool, kind, title, None, None, None);
            db.insert_event(&event).await.unwrap();
        }
        for filter in [
            json!({ "type": "bug_fix" }),
            json!({ "type": "bugfix" }),
            json!({ "type": "Bug-Fix", "tool": "Claude Code" }),
        ] {
            let text = ask(filter).await;
            assert!(text.contains("Parser fix"), "{text}");
            assert!(text.contains("Parser hotfix"), "{text}");
            assert!(!text.contains("Parser commit"), "{text}");
        }
        assert!(ask(json!({ "type": " " })).await.contains("Parser commit"));
        assert_eq!(
            ask(json!({ "type": "fix" })).await,
            "This memory has no events of the type \"fix\". Its types: commit (2), bug_fix (1), \
             bugfix (1)."
        );
        assert_eq!(
            ask(json!({ "tool": "cursor" })).await,
            "This memory has no events from the tool \"cursor\". Its tools: claude-code (2), \
             git (2). Leave out `tool` for the events of all of them."
        );
        assert_eq!(
            ask(json!({ "type": "commit", "tool": "claude-code" })).await,
            "[search] No events found matching \"parser\" with the type \"commit\" and with \
             the tool \"claude-code\""
        );
        cleanup_test_env(test_dir);
    }

    #[test]
    fn test_truncate_on_char_boundary_multibyte() {
        let s = "é".repeat(100); // 200 bytes, 2 bytes per char
        let t = truncate_on_char_boundary(&s, 81);
        assert_eq!(t.len(), 80);
        assert_eq!(truncate_on_char_boundary("abc", 10), "abc");
    }

    #[tokio::test]
    async fn test_handle_tool_call_recap_and_search_multibyte_no_panic() {
        let (db, test_dir) = setup_test_env("multibyte").await;
        let summary = format!("{}—tail", "日本語".repeat(10));
        db.insert_event(&Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Unicode summary".to_string(),
            Some(summary),
            None,
            None,
        ))
        .await
        .unwrap();

        let recap = json!({ "params": { "name": "traz_recap", "arguments": {} } });
        let res = handle_tool_call(&db, &recap, &McpSession::new(false, None)).await;
        assert!(res.get("isError").is_none());

        let long_query = "🚀".repeat(200);
        let search = json!({
            "params": { "name": "traz_search", "arguments": { "query": long_query } }
        });
        let _ = handle_tool_call(&db, &search, &McpSession::new(false, None)).await;

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_recent_toon_format() {
        let (db, test_dir) = setup_test_env("recent_toon").await;

        let event = Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Toon format test event".to_string(),
            Some("Verifying toon routing through build_optimized_context".to_string()),
            None,
            None,
        )
        .with_branch(Some("main".to_string()));
        db.insert_event(&event).await.unwrap();

        let payload = json!({
            "params": {
                "name": "traz_recent",
                "arguments": {
                    "limit": 5,
                    "format": "toon"
                }
            }
        });

        let res = handle_tool_call(&db, &payload, &McpSession::new(false, None)).await;
        // Must not be an error
        assert!(
            res.get("isError").is_none(),
            "traz_recent toon returned error: {:?}",
            res
        );
        let text = res["content"][0]["text"].as_str().unwrap();
        // toon output is non-empty and contains recognisable content
        assert!(!text.trim().is_empty(), "toon output is empty");
        assert!(
            text.contains("Toon format test event"),
            "toon output missing event title: {}",
            text
        );

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_handle_tool_call_traz_recap_toon_format() {
        let (db, test_dir) = setup_test_env("recap_toon").await;

        let event = Event::new(
            "aider".to_string(),
            "bug_fix".to_string(),
            "Recap toon item".to_string(),
            Some("Summary for recap toon test".to_string()),
            None,
            None,
        );
        db.insert_event(&event).await.unwrap();

        let payload = json!({
            "params": {
                "name": "traz_recap",
                "arguments": {
                    "hours": 24,
                    "format": "toon"
                }
            }
        });

        let res = handle_tool_call(&db, &payload, &McpSession::new(false, None)).await;
        assert!(
            res.get("isError").is_none(),
            "traz_recap toon returned error: {:?}",
            res
        );
        let text = res["content"][0]["text"].as_str().unwrap();
        assert!(!text.trim().is_empty(), "toon recap output is empty");
        assert!(
            text.contains("Recap toon item"),
            "toon recap output missing event title: {}",
            text
        );

        cleanup_test_env(test_dir);
    }
}
