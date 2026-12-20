use anyhow::Result;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::sync::Arc;
use traz_core::Event;
use traz_db::Db;

use crate::session::McpSession;

#[allow(dead_code)]
const STABLE_TOOLS: &[&str] = &[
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
];

const EXPERIMENTAL_TOOLS: &[&str] = &["traz_timeline", "traz_delete", "traz_compress"];

/// Maximum line length accepted from stdin (10 MB).
const MAX_LINE_LEN: usize = 10 * 1024 * 1024;

/// Run the MCP (Model Context Protocol) stdio server.
pub async fn run_mcp_server(db: Arc<Db>) -> Result<()> {
    eprintln!("🚀 traz MCP server is running and listening on stdio.");
    eprintln!("   (Note: this mode is for AI clients. Press Ctrl+C to exit.)");

    let experimental = std::env::var("TRAZ_EXPERIMENTAL").unwrap_or_default() == "1";
    let mut session = McpSession::from_env(experimental);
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
            let err_resp = json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32600, "message": "Request too large" }
            });
            writeln!(stdout, "{}", serde_json::to_string(&err_resp)?)?;
            stdout.flush()?;
            continue;
        }

        let line = String::from_utf8_lossy(&line_buf);
        if line.trim().is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                writeln!(stdout, "{}", serde_json::to_string(&err_resp)?)?;
                stdout.flush()?;
                continue;
            }
        };

        let id = match req.get("id") {
            Some(id) => id.clone(),
            None => continue,
        };

        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");

        let response = match method {
            "initialize" => {
                handle_initialize(&mut session, req.get("params"));
                json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "traz",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": format!("You have access to traz, a local-first engineering memory layer. \
                ALWAYS call traz_recent at the start of every new chat to retrieve the latest checkpoint and resume context. \
                Use format='dense' for traz tool calls to save tokens. \
                Use traz_add to log significant decisions, bug fixes, and architectural changes during the session. \
                Use traz_checkpoint before the context window fills up to save progress and enable a clean restart. \
                Use traz_recap for a quick summary of what happened in the last 24h instead of reading the full timeline. \
                {}", traz_core::redact::MEMORY_IS_DATA)
                }
                })
            }

            "notifications/initialized" => continue,

            // MCP spec: servers must answer `ping` with an empty result.
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),

            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": build_tool_definitions(session.experimental) }
            }),

            "tools/call" => {
                let result = handle_tool_call(&db, &req, &session).await;
                json!({ "jsonrpc": "2.0", "id": id, "result": result })
            }

            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {}", method) }
            }),
        };

        writeln!(stdout, "{}", serde_json::to_string(&response)?)?;
        stdout.flush()?;
    }

    Ok(())
}

/// Record the client identity sent in `initialize` and log it to stderr.
fn handle_initialize(session: &mut McpSession, params: Option<&Value>) {
    let client = session.record_initialize(params).cloned();
    match (client, session.session_tool()) {
        (Some(client), Some(owner)) => tracing::info!(
            client = %client.name,
            version = client.version.as_deref().unwrap_or("?"),
            owner,
            "MCP client connected; events from this session are recorded as '{}'",
            owner
        ),
        (None, Some(owner)) => tracing::info!(
            owner,
            "MCP client sent no clientInfo.name; events from this session are recorded as '{}'",
            owner
        ),
        (_, None) => tracing::warn!(
            "MCP client sent no clientInfo.name; events will use the tool argument or '{}'",
            crate::session::UNKNOWN_TOOL
        ),
    }
}

fn build_tool_definitions(experimental: bool) -> Value {
    let mut tools = vec![
        json!({
            "name": "traz_recent",
            "description": "Get recent engineering events from the traz local timeline. If you are starting a fresh chat to reset context bloat, use this to read the latest 'checkpoint' event. Supports token-optimized output: pass format='dense' to get ~50-70% fewer tokens.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "number", "description": "Number of events to retrieve (default 10, max 100)" },
                    "format": { "type": "string", "description": "Output format: 'markdown' (default, human-readable prose), 'dense' (AI-optimized, ~50-70% fewer tokens), or 'toon' (TOON encoding, maximally token-efficient)" },
                    "max_tokens": { "type": "number", "description": "Optional token budget. Output is truncated to fit within this many tokens." },
                    "deduplicate": { "type": "boolean", "description": "Merge near-duplicate events to save tokens (default false)" }
                }
            }
        }),
        json!({
            "name": "traz_search",
            "description": "Search the traz engineering timeline for events matching a keyword. Searches across titles, summaries, tools, types, and filenames.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "The search term" },
                    "tool": { "type": "string", "description": "Filter by tool" },
                    "type": { "type": "string", "description": "Filter by event type" },
                    "tag": { "type": "string", "description": "Filter by tag" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "traz_add",
            "description": "Add a new engineering event to the traz timeline. Use this to record bug fixes, refactors, decisions, or any context worth preserving.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool":    { "type": "string", "description": "Name of your AI tool. Optional: traz records the MCP client's own name from initialize, and only uses this when the client sent none." },
                    "type":    { "type": "string", "description": "Event category: bug_fix, refactor, feature, decision, debug, test, deploy, revert" },
                    "title":   { "type": "string", "description": "One line under 100 characters saying what was done, e.g. \"Fix token refresh race\". Put details in summary." },
                    "summary": { "type": "string", "description": "1-3 sentences: what changed and why, and anything the next person should know" },
                    "files":   { "type": "array", "items": { "type": "string" }, "description": "The files changed (paths relative to the project root)" },
                    "diff":    { "type": "string", "description": "Unified diff or patch content for this change" },
                    "agent_id": { "type": "string", "description": "Optional identifier for the subagent making the change" }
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
                    "limit": { "type": "number", "description": "Number of recent events to include (default 10)" },
                    "format": { "type": "string", "description": "Output format: 'markdown' (default, human-readable prose), 'dense' (AI-optimized, ~50-70% fewer tokens), or 'toon' (TOON encoding, maximally token-efficient)" },
                    "max_tokens": { "type": "number", "description": "Optional token budget. Output is automatically truncated to fit, using progressive detail reduction." },
                    "deduplicate": { "type": "boolean", "description": "Merge near-duplicate events to save tokens (default false). Uses Jaccard similarity on titles." }
                }
            }
        }),
        json!({
            "name": "traz_stats",
            "description": "Get database statistics including total events and event counts per tool.",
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
                    }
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
                        "description": "A high-level summary of what the subagent accomplished."
                    }
                },
                "required": ["agent_id", "summary"]
            }
        }),
        json!({
            "name": "traz_show",
            "description": "Show the full, unabridged details of a specific engineering event by its ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "number", "description": "The ID of the event to view" }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "traz_diff",
            "description": "Show the full code diff (patch) associated with a specific engineering event by its ID, if any.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "number", "description": "The ID of the event" }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "traz_recap",
            "description": "Get a time-bounded summary of recent engineering activity. Perfect for morning standups or quick 'what happened recently?' context. Returns events from the last N hours in a clean, human-readable format. Token-efficient by design.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "hours": { "type": "number", "description": "Number of hours to look back (default 24, max 168=1week)" },
                    "format": { "type": "string", "description": "Output format: 'markdown' (default, human-readable prose), 'dense' (AI-optimized, ~50-70% fewer tokens), or 'toon' (TOON encoding, maximally token-efficient)" }
                }
            }
        }),
    ];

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
                    "id": { "type": "number", "description": "The ID of the event to delete" }
                },
                "required": ["id"]
            }
        }));
        tools.push(json!({
            "name": "traz_compress",
            "description": "Compress older events into a single 'epoch' summary event to save context space. AI agents can use this to keep the timeline manageable. You should fetch events first, summarize them, and then pass that summary here. Affects every branch and every tool. The epoch stores your summary followed by a list of the events it replaced, and the database is backed up first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": { "type": "integer", "minimum": 0, "maximum": 36500, "description": "Number of days old an event must be to be compressed (0 to 36500)" },
                    "summary": { "type": "string", "maxLength": 5000, "description": "The high-level summary of the events being compressed (not empty, at most 5000 bytes)" }
                },
                "required": ["days", "summary"]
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
    args: &Value,
    tool: &str,
    operation: &str,
    cli_command: &str,
) -> Option<Value> {
    for key in ["tool", "target_tool"] {
        let allowed = match args.get(key) {
            None | Some(Value::Null) => true,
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

/// Argument names `traz_rollback` accepts.
const ROLLBACK_ARGUMENTS: &[&str] = &["agent_id", "tool", "target_tool"];
/// Argument names `traz_rollup` accepts.
const ROLLUP_ARGUMENTS: &[&str] = &["agent_id", "summary", "tool", "target_tool"];

/// The error to return if a tool that deletes memory got arguments it would
/// otherwise silently ignore. A non-object `arguments` (an array or string)
/// would read as "no arguments", and an unknown name (a misspelled `agentId`)
/// as "argument omitted", which for `agent_id` targets the main agent.
/// Missing or `null` arguments mean none were given.
fn reject_unexpected_arguments(params: &Value, allowed: &[&str], operation: &str) -> Option<Value> {
    const MAX_LISTED: usize = 5;
    let quoted = |names: &[&str]| {
        names
            .iter()
            .map(|n| format!("'{}'", truncate_on_char_boundary(n, 64)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match params.get("arguments") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => {
            let mut unknown: Vec<&str> = map
                .keys()
                .map(String::as_str)
                .filter(|k| !allowed.contains(k))
                .collect();
            if unknown.is_empty() {
                return None;
            }
            unknown.sort_unstable();
            let more = unknown.len().saturating_sub(MAX_LISTED);
            unknown.truncate(MAX_LISTED);
            let more = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            Some(tool_err(&format!(
                "{operation} does not accept the argument(s) {}{more}; it accepts only {}. \
                 Nothing was deleted.",
                quoted(&unknown),
                quoted(allowed)
            )))
        }
        Some(other) => {
            let kind = match other {
                Value::Array(_) => "an array",
                Value::String(_) => "a string",
                Value::Number(_) => "a number",
                _ => "a boolean",
            };
            Some(tool_err(&format!(
                "{operation} arguments must be a JSON object, not {kind}. Nothing was deleted."
            )))
        }
    }
}

async fn handle_tool_call(db: &Db, req: &Value, session: &McpSession) -> Value {
    let default_params = json!({});
    let params = req.get("params").unwrap_or(&default_params);
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let default_args = json!({});
    let args = params.get("arguments").unwrap_or(&default_args);

    if !session.experimental && EXPERIMENTAL_TOOLS.contains(&name) {
        return tool_err(&format!("Unknown tool: {}", name));
    }

    match name {
        "traz_recent" => {
            let limit = args
                .get("limit")
                .and_then(|l| l.as_u64())
                .unwrap_or(10)
                .min(100) as u32;
            let format =
                traz_core::OutputFormat::from_str_opt(args.get("format").and_then(|f| f.as_str()));
            let max_tokens = args
                .get("max_tokens")
                .and_then(|m| m.as_u64())
                .map(|m| m as usize);
            let deduplicate = args
                .get("deduplicate")
                .and_then(|d| d.as_bool())
                .unwrap_or(false);

            match db.get_recent_events(limit).await {
                Ok(events) => {
                    let mut budget = match max_tokens {
                        Some(n) => traz_core::TokenBudget::new(n),
                        None => traz_core::TokenBudget::unlimited(),
                    };
                    let output = traz_core::build_optimized_context(
                        events,
                        format,
                        &mut budget,
                        deduplicate,
                        Some("Recent Events"),
                    );
                    tool_ok(&output)
                }
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_search" => {
            let query = args.get("query").and_then(|q| q.as_str()).unwrap_or("");
            if query.is_empty() {
                return tool_err("Missing required argument: query");
            }
            let query = truncate_on_char_boundary(query, 500);

            let tool_filter = args.get("tool").and_then(|v| v.as_str());
            let type_filter = args.get("type").and_then(|v| v.as_str());
            let tag_filter = args.get("tag").and_then(|v| v.as_str());

            let search_branch = traz_integrations::git::get_current_branch_normalized()
                .filter(|b| !b.trim().is_empty());
            let branch_names_owned: Vec<String> = if let Some(ref bn) = search_branch {
                db.get_ancestor_branches(bn)
                    .await
                    .unwrap_or_else(|_| vec!["main".to_string()])
            } else {
                Vec::new()
            };
            let branch_refs: Vec<&str> = branch_names_owned.iter().map(|s| s.as_str()).collect();

            let filters = traz_db::SearchFilters {
                tool: tool_filter,
                event_type: type_filter,
                tag: tag_filter,
                since: None,
                branch_names: if branch_refs.is_empty() {
                    None
                } else {
                    Some(branch_refs)
                },
            };

            match db.hybrid_search(query, &filters, 100).await {
                Ok(results) if results.is_empty() => {
                    tool_ok(&format!("[search] No events found matching \"{}\"", query))
                }
                Ok(results) => {
                    let mut output = String::new();
                    output.push_str("[search]\n");
                    // Results are already ordered by RRF score. Raw RRF values (~0.01–0.03)
                    // are not percentages, so only the rank is shown.
                    for (idx, (event, _)) in results.iter().enumerate() {
                        output.push_str(&format!(
                            "{}. {} - {} (tool: {}, type: {})\n",
                            idx + 1,
                            event.title,
                            event.summary.as_deref().unwrap_or_default(),
                            event.tool,
                            event.event_type
                        ));
                    }
                    tool_ok(&output)
                }
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_add" => {
            let resolved = match session.resolve_tool(args.get("tool").and_then(|t| t.as_str())) {
                Ok(resolved) => resolved,
                Err(e) => return tool_err(&e.to_string()),
            };
            let event_type = args
                .get("type")
                .and_then(|t| t.as_str())
                .unwrap_or("misc")
                .to_string();
            let title = args
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("Untitled")
                .to_string();
            let summary = args
                .get("summary")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            let files = args.get("files").and_then(|f| f.as_array()).map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            });

            let diff = args
                .get("diff")
                .and_then(|d| d.as_str())
                .map(|s| s.to_string());

            let agent_id = args
                .get("agent_id")
                .and_then(|a| a.as_str())
                .map(|s| s.to_string());

            let mut event = Event::new(resolved.tool, event_type, title, summary, files, None);
            if let Some(reported) = resolved.reported_tool {
                // Keep the name the caller claimed when it differs from the client's own.
                event = event.with_metadata(json!({ "reported_tool": reported }));
            }
            if let Some(d) = diff {
                event = event.with_diff(d);
            }
            if let Some(a) = agent_id.filter(|s| !s.trim().is_empty()) {
                event = event.with_agent(a);
            }
            let branch = traz_integrations::git::get_current_branch_normalized();
            if let Some(b) = branch {
                event = event.with_branch(Some(b));
            } else {
                event = event.with_branch(None);
            }

            match db.insert_event(&event).await {
                Ok(id) => tool_ok(&format!("Event created with ID {}", id)),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_timeline" => match db.get_timeline(500).await {
            Ok(events) => tool_ok(&serde_json::to_string_pretty(&events).unwrap_or_default()),
            Err(e) => tool_err(&e.to_string()),
        },
        "traz_context" => {
            let limit = args
                .get("limit")
                .and_then(|l| l.as_u64())
                .unwrap_or(10)
                .min(100) as u32;
            let query = args.get("query").and_then(|q| q.as_str());
            let format =
                traz_core::OutputFormat::from_str_opt(args.get("format").and_then(|f| f.as_str()));
            let max_tokens = args
                .get("max_tokens")
                .and_then(|m| m.as_u64())
                .map(|m| m as usize);
            let deduplicate = args
                .get("deduplicate")
                .and_then(|d| d.as_bool())
                .unwrap_or(false);

            // Outside a git repo, events are stored with a NULL branch, so don't
            // filter by branch at all (filtering to "main" would hide them).
            let branch_names: Vec<String> =
                match traz_integrations::git::get_current_branch_normalized() {
                    Some(bn) => db
                        .get_ancestor_branches(&bn)
                        .await
                        .unwrap_or_else(|_| vec!["main".to_string()]),
                    None => Vec::new(),
                };
            let branch_refs: Vec<&str> = branch_names.iter().map(|s| s.as_str()).collect();
            let branch_filter = if branch_refs.is_empty() {
                None
            } else {
                Some(branch_refs)
            };

            match db
                .get_context_optimized(query, limit, format, max_tokens, deduplicate, branch_filter)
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
            let mut summary = format!("Total Events: {}\n\nBy Tool:\n", count);
            for (tool, c) in stats {
                summary.push_str(&format!("- {}: {}\n", tool, c));
            }
            tool_ok(&summary)
        }
        "traz_delete" => {
            if let Some(id) = args.get("id").and_then(|i| i.as_i64()) {
                match db.delete_event(id).await {
                    Ok(true) => tool_ok(&format!("Event #{} deleted.", id)),
                    Ok(false) => tool_err(&format!("Event #{} not found.", id)),
                    Err(e) => tool_err(&e.to_string()),
                }
            } else {
                tool_err("Missing required argument: id")
            }
        }
        "traz_compress" => {
            // Saturate rather than wrap: `as u32` would turn 2^32 + 1 into 1
            // and compress nearly everything. Too large is then refused.
            let days = args
                .get("days")
                .and_then(|d| d.as_u64())
                .map(|d| u32::try_from(d).unwrap_or(u32::MAX));
            let summary = args.get("summary").and_then(|s| s.as_str());

            if let (Some(d), Some(s)) = (days, summary) {
                match db.compress_events(d, s).await {
                    Ok(outcome) => match outcome.epoch_event_id {
                        Some(epoch) => tool_ok(&format!(
                            "Compressed {} events older than {} days into new Epoch event #{}. {}",
                            outcome.compressed_events,
                            d,
                            epoch,
                            if outcome.backup.is_some() {
                                "A backup was taken first."
                            } else {
                                "Automatic backups are off, so no backup was taken."
                            }
                        )),
                        None => tool_ok(&format!(
                            "No events older than {} days found. Nothing was compressed.",
                            d
                        )),
                    },
                    Err(e) => tool_err(&e.to_string()),
                }
            } else if args.get("days").is_some_and(|d| !d.is_u64()) {
                tool_err(&format!(
                    "days must be a whole number of days from 0 to {}",
                    traz_db::MAX_COMPRESS_DAYS
                ))
            } else {
                tool_err("Missing required arguments: days, summary")
            }
        }
        "traz_show" => {
            if let Some(id_val) = args.get("id") {
                if let Some(id) = id_val.as_i64() {
                    match db.get_event(id).await {
                        Ok(Some(event)) => {
                            tool_ok(&serde_json::to_string_pretty(&event).unwrap_or_default())
                        }
                        Ok(None) => tool_err(&format!("Event {} not found.", id)),
                        Err(e) => tool_err(&e.to_string()),
                    }
                } else {
                    tool_err("Argument 'id' must be an integer.")
                }
            } else {
                tool_err("Missing required argument: id")
            }
        }
        "traz_diff" => {
            if let Some(id_val) = args.get("id") {
                if let Some(id) = id_val.as_i64() {
                    match db.get_event(id).await {
                        Ok(Some(event)) => {
                            if let Some(diff) = event.diff {
                                tool_ok(&diff)
                            } else {
                                tool_ok("This event has no associated code diff.")
                            }
                        }
                        Ok(None) => tool_err(&format!("Event {} not found.", id)),
                        Err(e) => tool_err(&e.to_string()),
                    }
                } else {
                    tool_err("Argument 'id' must be an integer.")
                }
            } else {
                tool_err("Missing required argument: id")
            }
        }
        "traz_checkpoint" => {
            let summary = args
                .get("summary")
                .and_then(|s| s.as_str())
                .unwrap_or("No summary provided.");

            let owner = session.owner(args.get("agent_id").and_then(|a| a.as_str()));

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
            if let Some(err) = reject_unexpected_arguments(params, ROLLBACK_ARGUMENTS, name) {
                return err;
            }
            // A rollback deletes memory, so it is scoped to this client's own
            // events and needs a trustworthy client identity.
            let tool = match session.destructive_scope_tool() {
                Ok(tool) => tool,
                Err(e) => return tool_err(&e.to_string()),
            };
            if let Some(err) = reject_foreign_tool_args(args, tool, "traz_rollback", "rollback") {
                return err;
            }
            // A mistyped agent_id must not silently fall back to rolling
            // back the main agent.
            let agent_id = match args.get("agent_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(a)) if a.trim().is_empty() => {
                    return tool_err(
                        "Argument 'agent_id' must not be empty; omit it to roll back the main \
                         agent. Nothing was deleted.",
                    );
                }
                Some(Value::String(a)) => Some(a.as_str()),
                Some(_) => {
                    return tool_err("Argument 'agent_id' must be a string. Nothing was deleted.");
                }
            };

            let owner = traz_core::EventOwner::new(tool).with_agent(agent_id.map(str::to_owned));
            let branch = match traz_integrations::git::branch_for_deletion() {
                Ok(branch) => branch,
                Err(e) => return tool_err(&e.to_string()),
            };
            match db.rollback_to_checkpoint(&owner, branch.as_deref()).await {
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
            if let Some(err) = reject_unexpected_arguments(params, ROLLUP_ARGUMENTS, name) {
                return err;
            }
            let (Some(agent_id), Some(summary)) = (
                args.get("agent_id").and_then(|s| s.as_str()),
                args.get("summary").and_then(|s| s.as_str()),
            ) else {
                return tool_err("Missing required arguments: agent_id, summary");
            };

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
            match db
                .rollup_agent_memory(scope, branch.as_deref(), summary, &author)
                .await
            {
                Ok(outcome) => tool_ok(&format!(
                    "Rolled up {} events of subagent '{}' into summary event #{}. Checkpoints were kept.",
                    outcome.rolled_up_events, agent_id, outcome.summary_event_id
                )),
                Err(e) => tool_err(&e.to_string()),
            }
        }
        "traz_recap" => {
            let hours = args
                .get("hours")
                .and_then(|h| h.as_u64())
                .unwrap_or(24)
                .min(168) as i64;
            let format =
                traz_core::OutputFormat::from_str_opt(args.get("format").and_then(|f| f.as_str()));

            let since = chrono::Utc::now()
                - chrono::Duration::try_hours(hours).unwrap_or(chrono::Duration::zero());

            match db
                .get_filtered_events(100, None, None, Some(since), None)
                .await
            {
                Ok(events) if events.is_empty() => tool_ok(&format!(
                    "No events in the last {} hours. You're starting fresh!",
                    hours
                )),
                Ok(events) => {
                    let mut output =
                        format!("Recap — Last {} hours ({} events)\n", hours, events.len());
                    output.push_str("─────────────────────────────────────\n");
                    match format {
                        traz_core::OutputFormat::Dense | traz_core::OutputFormat::Toon => {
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
                                    e.tool,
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

/// Truncate `s` to at most `max_bytes`, backing off to a UTF-8 char boundary
/// so multi-byte characters (emoji, CJK, em-dashes) never cause a panic.
fn truncate_on_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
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
    fn test_mcp_build_tool_definitions() {
        let stable_tools = build_tool_definitions(false);
        let stable_arr = stable_tools.as_array().unwrap();

        // Assert that stable tools are returned, but no experimental ones
        assert!(stable_arr.iter().any(|t| t["name"] == "traz_recent"));
        assert!(stable_arr.iter().any(|t| t["name"] == "traz_add"));
        assert!(stable_arr.iter().any(|t| t["name"] == "traz_search"));
        assert!(!stable_arr.iter().any(|t| t["name"] == "traz_timeline"));

        let experimental_tools = build_tool_definitions(true);
        let experimental_arr = experimental_tools.as_array().unwrap();
        assert!(
            experimental_arr
                .iter()
                .any(|t| t["name"] == "traz_timeline")
        );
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

        cleanup_test_env(test_dir);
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
    async fn test_env_override_wins_over_client_info() {
        let (db, test_dir) = setup_test_env("env_override").await;
        let mut session = McpSession::new(false, Some("claude"));
        handle_initialize(
            &mut session,
            Some(&json!({ "clientInfo": { "name": "claude-code" } })),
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
                "'agentId'",
            ),
            ("traz_rollback", json!({ "agent": "planner" }), "'agent'"),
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
            ("traz_rollback", json!(["planner"]), "not an array"),
            ("traz_rollback", json!("planner"), "not a string"),
            ("traz_rollback", json!(1), "not a number"),
            ("traz_rollback", json!(true), "not a boolean"),
            (
                "traz_rollup",
                json!({ "agent_id": "planner", "summary": "s", "agentID": "x" }),
                "'agentID'",
            ),
            ("traz_rollup", json!(["planner", "s"]), "not an array"),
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

    #[test]
    fn test_traz_rollback_schema_accepts_optional_agent_id() {
        let tools = build_tool_definitions(false);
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
        let tools = build_tool_definitions(false);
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
