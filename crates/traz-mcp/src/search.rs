//! `traz_search`: the best matches first, in few tokens. A filter that no event
//! matches is answered with the names that this memory has.

use anyhow::Result;
use serde_json::{Value, json};
use traz_db::{Db, SearchFilters};

use crate::arguments::Arguments;
use crate::server::{FORMATS, output_format, truncate_on_char_boundary};

/// What a search returns when the caller sets no limit or budget. The best
/// matches come first, so a short answer rarely misses the one that matters.
const LIMIT: i64 = 10;
const MAX_TOKENS: i64 = 2000;

/// Most types or tools that an answer names.
const NAMES: usize = 20;

pub(crate) fn definition() -> Value {
    json!({
        "name": "traz_search",
        "description": "Search the traz engineering timeline for events matching a keyword. Searches across titles, summaries, tools, types, and filenames. Returns the best matches first, each with its event ID and a shortened summary: pass the ID to traz_show for the whole event. Use format='dense' for about half the tokens.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "The search term" },
                "tool": { "type": "string", "description": "Filter by tool" },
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

    let filter = |name: &str| args.text(name).filter(|value| !value.trim().is_empty());
    let types = db.count_by_type().await?;
    let event_type = match filter("type").map(|wanted| name_in(&types, wanted)) {
        Some(Err(wanted)) => {
            return Ok(format!(
                "This memory has no events of the type {wanted:?}. Its types: {}.",
                listed(&types)
            ));
        }
        found => found.and_then(Result::ok),
    };
    let tools = db.get_stats().await?;
    let tool = match filter("tool").map(|wanted| name_in(&tools, wanted)) {
        Some(Err(wanted)) => {
            return Ok(format!(
                "This memory has no events from the tool {wanted:?}. Its tools: {}.",
                listed(&tools)
            ));
        }
        found => found.and_then(Result::ok),
    };
    let tag = filter("tag");

    let branch = traz_integrations::git::get_current_branch_normalized()
        .filter(|branch| !branch.trim().is_empty());
    let branches = match &branch {
        Some(branch) => db
            .get_ancestor_branches(branch)
            .await
            .unwrap_or_else(|_| vec!["main".to_owned()]),
        None => Vec::new(),
    };
    let filters = SearchFilters {
        tool,
        event_type,
        tag,
        since: None,
        branch_names: (!branches.is_empty()).then(|| branches.iter().map(String::as_str).collect()),
    };

    // One more than asked for tells whether the limit hides any match.
    let results = db.hybrid_search(query, &filters, limit as u32 + 1).await?;
    if results.is_empty() {
        let filters: Vec<String> = [("type", event_type), ("tool", tool), ("tag", tag)]
            .iter()
            .filter_map(|(name, value)| Some(format!(" with the {name} {:?}", (*value)?)))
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

/// `wanted` as it is written in this memory, or `wanted` itself as the error if
/// no event has it. An empty memory has no names to choose from.
fn name_in<'a>(names: &'a [(String, i64)], wanted: &'a str) -> Result<&'a str, &'a str> {
    let names = || names.iter().map(|(name, _)| name.as_str());
    names()
        .find(|name| *name == wanted)
        .or_else(|| names().find(|name| same_name(name, wanted)))
        .or_else(|| names().next().is_none().then_some(wanted))
        .ok_or(truncate_on_char_boundary(wanted, 40))
}

/// Whether two names differ only in case and separators, as `bugfix` and
/// `Bug-Fix` do from `bug_fix`.
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    let letters = |name: &str| {
        let letters = name.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect::<String>()
    };
    let a = letters(a);
    !a.is_empty() && a == letters(b)
}

/// `commit (46), bug_fix (18)`, the most frequent first.
fn listed(names: &[(String, i64)]) -> String {
    let mut listed: Vec<String> = names
        .iter()
        .take(NAMES)
        .map(|(name, events)| {
            // Stored text can hold line breaks.
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("{} ({events})", truncate_on_char_boundary(&name, 40))
        })
        .collect();
    if names.len() > NAMES {
        listed.push(format!("and {} more", names.len() - NAMES));
    }
    listed.join(", ")
}
