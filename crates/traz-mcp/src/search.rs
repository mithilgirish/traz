//! `traz_search`: the best matches first, in few tokens. A filter that no event
//! matches is answered with the names that this memory has.

use anyhow::Result;
use serde_json::{Value, json};
use traz_core::note::one_line;
use traz_core::redact::strip_controls;
use traz_db::{Db, SearchFilters};

use crate::arguments::Arguments;
use crate::server::{FORMATS, output_format, truncate_on_char_boundary};

/// What a search returns when the caller sets no limit or budget. The best
/// matches come first, so a short answer rarely misses the one that matters.
const LIMIT: i64 = 10;
const MAX_TOKENS: i64 = 2000;

/// Most types, tools or agents that an answer names.
const NAMES: usize = 20;

/// Enough bytes of a name to recognize it.
const SHORT: usize = 40;

/// The argument `tool` of a tool that shows events.
pub(crate) fn of_tool() -> Value {
    json!({ "type": "string", "description": "Only events of this tool, such as claude-code. Leave out for the events of all tools." })
}

/// The argument `agent_id` of a tool that shows events.
pub(crate) fn of_agent() -> Value {
    json!({ "type": "string", "description": "Only events of the subagent with this ID" })
}

/// Whose events a call asks for, with `tool` and `agent_id`.
pub(crate) struct Writer {
    /// Every way in which the tool is written in this memory.
    tools: Vec<String>,
    /// And the agent, which can have blanks around it.
    agents: Vec<String>,
}

impl Writer {
    /// The inner error is the answer to a call that asks for a tool or an agent
    /// without events. It names the ones that there are.
    pub(crate) async fn wanted(db: &Db, args: &Arguments) -> Result<Result<Self, String>> {
        let mut tools = Vec::new();
        if let Some(wanted) = args.words("tool") {
            tools = match spellings(db.get_stats().await?, wanted) {
                Ok(tools) => tools,
                Err(in_use) => {
                    return Ok(Err(format!(
                        "This memory has no events from the tool {:?}. Its tools: {in_use}. \
                         Leave out `tool` for the events of all of them.",
                        short(wanted)
                    )));
                }
            };
        }
        let mut agents = Vec::new();
        if let Some(wanted) = args.words("agent_id") {
            // Otherwise only the exact name: `agent-1-1` is not `agent-11`.
            let in_use = db.count_by_agent(&tools).await?;
            let names = in_use.iter().map(|(name, _)| name);
            agents = names
                .filter(|name| one_line(name) == one_line(wanted))
                .cloned()
                .collect();
            if agents.is_empty() {
                let (of_tool, whose) = match args.words("tool") {
                    Some(tool) => (format!(" of the tool {:?}", short(tool)), "That tool's"),
                    None => (String::new(), "Its"),
                };
                let others = if in_use.is_empty() {
                    format!("{whose} events have no agent_id")
                } else {
                    // Whole, because only a whole one can be asked for.
                    format!(
                        "{whose} agents: {}",
                        listed(&in_use, traz_db::MAX_FIELD_LEN)
                    )
                };
                return Ok(Err(format!(
                    "This memory has no events from the agent {:?}{of_tool}. {others}.",
                    short(wanted)
                )));
            }
        }
        Ok(Ok(Self { tools, agents }))
    }

    pub(crate) fn filters(&self) -> SearchFilters<'_> {
        SearchFilters {
            tools: self.tools.iter().map(String::as_str).collect(),
            agents: self.agents.iter().map(String::as_str).collect(),
            ..Default::default()
        }
    }
}

pub(crate) fn definition() -> Value {
    json!({
        "name": "traz_search",
        "description": "Search the traz engineering timeline for events matching a keyword. Searches across titles, summaries, tools, types, and filenames. Returns the best matches first, each with its event ID and a shortened summary: pass the ID to traz_show for the whole event. Use format='dense' for about half the tokens.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "The search term" },
                "tool": of_tool(),
                "agent_id": of_agent(),
                "type": { "type": "string", "description": "Filter by event type, such as bug_fix" },
                "tag": { "type": "string", "description": "Filter by tag" },
                "limit": { "type": "integer", "minimum": 1, "description": format!("Number of matches to return (default {LIMIT}, max 100)") },
                "format": { "type": "string", "enum": FORMATS, "description": "Output format: 'markdown' (default, human-readable prose), 'dense' (one compact line per event, about half the tokens), or 'toon' (TOON encoding)" },
                "max_tokens": { "type": "integer", "minimum": 1, "description": format!("Token budget (default {MAX_TOKENS}). Output is truncated to fit within this many tokens, and says how many matches were left out.") }
            },
            "required": ["query"]
        }
    })
}

pub(crate) async fn search(db: &Db, args: &Arguments) -> Result<String> {
    let query = truncate_on_char_boundary(args.text("query").unwrap_or_default(), 500);
    let limit = args.number("limit").unwrap_or(LIMIT).clamp(1, 100) as usize;
    let max_tokens = usize::try_from(args.number("max_tokens").unwrap_or(MAX_TOKENS))?;

    let mut types = Vec::new();
    if let Some(wanted) = args.words("type") {
        types = match spellings(db.count_by_type().await?, wanted) {
            Ok(types) => types,
            Err(in_use) => {
                return Ok(format!(
                    "This memory has no events of the type {:?}. Its types: {in_use}.",
                    short(wanted)
                ));
            }
        };
    }
    let writer = match Writer::wanted(db, args).await? {
        Ok(writer) => writer,
        Err(nobody) => return Ok(nobody),
    };

    let branch = traz_integrations::git::get_current_branch_normalized()
        .filter(|branch| !branch.trim().is_empty());
    let branches = match &branch {
        Some(branch) => db
            .get_ancestor_branches(branch)
            .await
            .unwrap_or_else(|_| vec![branch.clone()]),
        None => Vec::new(),
    };
    let filters = SearchFilters {
        event_types: types.iter().map(String::as_str).collect(),
        tag: args.words("tag"),
        branch_names: (!branches.is_empty()).then(|| branches.iter().map(String::as_str).collect()),
        ..writer.filters()
    };

    db.catch_up(traz_db::ADDED_BY_A_SEARCH).await;
    // One more than asked for tells whether the limit hides any match.
    let results = db.hybrid_search(query, &filters, limit as u32 + 1).await?;
    if results.is_empty() {
        let filters: Vec<String> = ["type", "tool", "agent_id", "tag"]
            .iter()
            .filter_map(|name| Some(format!(" with the {name} {:?}", short(args.words(name)?))))
            .collect();
        return Ok(format!(
            "[search] No events found matching \"{query}\"{}",
            filters.join(" and")
        ));
    }
    // Results are already ordered by RRF score. Raw RRF values (~0.01–0.03)
    // are not percentages, so only the order is kept.
    let header = if results.len() > limit {
        let advice = if limit < 100 {
            "raise limit"
        } else {
            "narrow the query"
        };
        format!("Search Results (best {limit}, more match: {advice})")
    } else {
        "Search Results (best match first)".to_owned()
    };
    let events = results.into_iter().take(limit).map(|(event, _)| event);
    Ok(traz_core::build_optimized_context(
        events.collect(),
        output_format(args),
        &mut traz_core::TokenBudget::new(max_tokens),
        false,
        Some(&header),
    ))
}

/// Every way in which `wanted` is written in this memory: `bug_fix`, and the
/// `bugfix` of an older event. The error lists the names `in_use` if none is
/// `wanted`. An empty memory has no names to choose from.
fn spellings(in_use: Vec<(String, i64)>, wanted: &str) -> Result<Vec<String>, String> {
    if in_use.is_empty() {
        return Ok(vec![wanted.to_owned()]);
    }
    let (same, others): (Vec<_>, Vec<_>) = in_use
        .into_iter()
        .partition(|(name, _)| same_name(name, wanted));
    if same.is_empty() {
        return Err(listed(&others, SHORT));
    }
    Ok(same.into_iter().map(|(name, _)| name).collect())
}

/// Whether two names differ only in case and separators, as `bugfix` and
/// `Bug-Fix` do from `bug_fix`.
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    let letters = |name: &str| {
        let separator = |c: char| c == '_' || c == '-' || c.is_whitespace();
        let letters = name.chars().filter(|&c| !separator(c));
        letters.flat_map(char::to_lowercase).collect::<String>()
    };
    letters(a) == letters(b)
}

fn short(name: &str) -> &str {
    truncate_on_char_boundary(name, SHORT)
}

/// `commit (46), bug_fix (18)`, the most frequent first, with at most `longest`
/// bytes of each name.
fn listed(names: &[(String, i64)], longest: usize) -> String {
    let mut listed: Vec<String> = names
        .iter()
        .take(NAMES)
        .map(|(name, events)| {
            // Stored text can hold line breaks and terminal codes.
            let name = one_line(&strip_controls(name));
            format!("{} ({events})", truncate_on_char_boundary(&name, longest))
        })
        .collect();
    if names.len() > NAMES {
        listed.push(format!("and {} more", names.len() - NAMES));
    }
    listed.join(", ")
}
