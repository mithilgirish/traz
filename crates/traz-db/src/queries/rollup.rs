//! Rolling a subagent's episodic memory up into one summary event.
//!
//! A rollup is destructive, so its scope is spelled out completely: the
//! subagent's events are matched on `tool`, `agent_id` and the exact branch
//! (`NULL` included), checkpoints are never removed, and the whole operation
//! (finding the target, deleting, re-linking the DAG and writing the summary)
//! runs in one `IMMEDIATE` transaction under the connection's write lock.

use std::collections::HashMap;
use std::fmt;

use anyhow::Result;
use traz_core::EventOwner;

use crate::database::Db;
use crate::queries::helpers::{MAX_FIELD_LEN, MAX_SUMMARY_LEN, validate_field};

/// Matches the events a rollup removes, given `?1 = agent_id`,
/// `?2 = branch_name` (may be NULL: `IS` matches NULL exactly, never "any
/// branch") and `?3 = tool`. Checkpoints are excluded.
const ELIGIBLE: &str = "agent_id = ?1 AND branch_name IS ?2 AND tool = ?3 \
     AND COALESCE(is_checkpoint, 0) = 0";

/// Most tool names listed in an ambiguity error.
const MAX_LISTED_TOOLS: usize = 8;

/// Whose events a rollup removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollupScope<'a> {
    /// The subagent `agent_id` of exactly this `tool`.
    Exact { tool: &'a str, agent_id: &'a str },
    /// The subagent `agent_id` of whichever single tool has eligible events
    /// for it on the branch. Fails with [`RollupError::AmbiguousTarget`],
    /// deleting nothing, if several tools do.
    UniqueTool { agent_id: &'a str },
}

impl<'a> RollupScope<'a> {
    fn agent_id(&self) -> &'a str {
        match *self {
            RollupScope::Exact { agent_id, .. } | RollupScope::UniqueTool { agent_id } => agent_id,
        }
    }
}

/// What a successful rollup did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollupOutcome {
    /// ID of the new summary event.
    pub summary_event_id: i64,
    /// Tool whose subagent was rolled up.
    pub rolled_up_tool: String,
    /// Number of events deleted.
    pub rolled_up_events: u64,
    /// Surviving events whose `parent_event_id` pointed at a deleted event
    /// and were re-linked to their nearest surviving ancestor.
    pub relinked_events: u64,
}

/// Rollup failures callers may want to tell apart. Returned inside
/// [`anyhow::Error`]; use `downcast_ref::<RollupError>()`. In every case the
/// database is left unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollupError {
    /// No events can be rolled up. `checkpoints_kept` counts the target's
    /// checkpoints, which a rollup never removes.
    NoEligibleEvents {
        agent_id: String,
        tool: Option<String>,
        checkpoints_kept: u64,
    },
    /// Several tools have events for this subagent on the branch.
    AmbiguousTarget {
        agent_id: String,
        tools: Vec<String>,
    },
    /// The summary would be owned by the subagent being rolled up, so a later
    /// rollup of that subagent would delete its own summary.
    SelfOwnedSummary { tool: String, agent_id: String },
}

impl fmt::Display for RollupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RollupError::NoEligibleEvents {
                agent_id,
                tool,
                checkpoints_kept,
            } => {
                match tool {
                    Some(tool) => write!(
                        f,
                        "No events to roll up for agent '{agent_id}' of tool '{tool}' on this branch"
                    )?,
                    None => write!(
                        f,
                        "No events to roll up for agent '{agent_id}' on this branch"
                    )?,
                }
                if *checkpoints_kept > 0 {
                    write!(
                        f,
                        " ({checkpoints_kept} checkpoint(s) found; checkpoints are never rolled up)"
                    )?;
                }
                Ok(())
            }
            RollupError::AmbiguousTarget { agent_id, tools } => write!(
                f,
                "Agent '{agent_id}' has events from more than one tool on this branch ({}); \
                 choose the target tool explicitly. Nothing was deleted.",
                tools.join(", ")
            ),
            RollupError::SelfOwnedSummary { tool, agent_id } => write!(
                f,
                "A rollup of '{tool}/{agent_id}' cannot be owned by '{tool}/{agent_id}' itself"
            ),
        }
    }
}

impl std::error::Error for RollupError {}

impl Db {
    /// Roll a subagent's events up into a single summary event.
    ///
    /// Deletes the non-checkpoint events of `scope` on exactly `branch`
    /// (`None` means events with no branch, never "all branches") and writes
    /// one `summary` event owned by `author`, whose metadata records
    /// `rolled_up_agent_id`, `rolled_up_tool` and `rolled_up_events`.
    ///
    /// Checkpoints, other tools' and other agents' events, and events on
    /// other branches are never touched, except that surviving events whose
    /// parent was deleted are re-linked to their nearest surviving ancestor so
    /// the DAG has no dangling references.
    ///
    /// Everything happens in one transaction: on any error nothing changes.
    pub async fn rollup_agent_memory(
        &self,
        scope: RollupScope<'_>,
        branch: Option<&str>,
        summary: &str,
        author: &EventOwner,
    ) -> Result<RollupOutcome> {
        validate_field("agent_id", scope.agent_id(), MAX_FIELD_LEN)?;
        if let RollupScope::Exact { tool, .. } = scope {
            validate_field("target tool", tool, MAX_FIELD_LEN)?;
        }
        if let Some(branch) = branch {
            validate_field("branch_name", branch, MAX_FIELD_LEN)?;
        }
        validate_field("summary", summary, MAX_SUMMARY_LEN)?;
        validate_field("tool", &author.tool, MAX_FIELD_LEN)?;
        if let Some(ref agent) = author.agent_id {
            validate_field("agent_id", agent, MAX_FIELD_LEN)?;
        }

        // Computed before taking the write lock: model inference can take a
        // while and must not block other writers. The deleted-event count is
        // left out of the text because it is only known inside the transaction.
        let embedding = self
            .rollup_embedding(&format!("Subagent Rollup {summary}"))
            .await?;

        let _write_guard = self.write_lock.lock().await;
        // IMMEDIATE takes SQLite's write lock up front, so no other process
        // can change the target between selecting and deleting it.
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await?;

        match rollup_in_tx(&tx, scope, branch, summary, author, embedding).await {
            Ok(outcome) => {
                tx.commit().await?;
                Ok(outcome)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::error!("Failed to roll back rollup transaction: {rollback_err}");
                }
                Err(err)
            }
        }
    }

    async fn rollup_embedding(&self, text: &str) -> Result<Option<Vec<u8>>> {
        if !self.config.embeddings_enabled {
            return Ok(None);
        }
        let text = text.to_owned();
        match tokio::task::spawn_blocking(move || traz_embeddings::embed_text(&text))
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("Task failed: {}", e)))
        {
            Ok(vec) => Ok(Some(vec.iter().flat_map(|f| f.to_le_bytes()).collect())),
            Err(e) if !traz_embeddings::is_embedding_model_downloaded() => Err(anyhow::anyhow!(
                "Embedding model is not downloaded ({e}). Run `traz init --with-embeddings` to generate semantic vectors."
            )),
            Err(e) => Err(anyhow::anyhow!(
                "Failed to generate event embedding: {e}. Run `traz init --with-embeddings` to re-download if corrupted."
            )),
        }
    }
}

async fn rollup_in_tx(
    tx: &libsql::Transaction,
    scope: RollupScope<'_>,
    branch: Option<&str>,
    summary: &str,
    author: &EventOwner,
    embedding: Option<Vec<u8>>,
) -> Result<RollupOutcome> {
    let agent_id = scope.agent_id();
    let target_tool = match scope {
        RollupScope::Exact { tool, .. } => tool.to_owned(),
        RollupScope::UniqueTool { agent_id } => resolve_unique_tool(tx, agent_id, branch).await?,
    };

    if author.tool == target_tool && author.agent_id.as_deref() == Some(agent_id) {
        return Err(RollupError::SelfOwnedSummary {
            tool: target_tool,
            agent_id: agent_id.to_owned(),
        }
        .into());
    }

    // id -> parent_event_id of every event that will be deleted.
    let mut doomed: HashMap<i64, Option<i64>> = HashMap::new();
    {
        let mut rows = tx
            .query(
                &format!("SELECT id, parent_event_id FROM events WHERE {ELIGIBLE}"),
                libsql::params![agent_id, branch, target_tool.as_str()],
            )
            .await?;
        while let Some(row) = rows.next().await? {
            doomed.insert(row.get::<i64>(0)?, row.get::<Option<i64>>(1)?);
        }
    }

    if doomed.is_empty() {
        let checkpoints_kept = count(
            tx,
            "SELECT COUNT(*) FROM events WHERE agent_id = ?1 AND branch_name IS ?2 \
             AND tool = ?3 AND COALESCE(is_checkpoint, 0) <> 0",
            libsql::params![agent_id, branch, target_tool.as_str()],
        )
        .await?;
        return Err(RollupError::NoEligibleEvents {
            agent_id: agent_id.to_owned(),
            tool: Some(target_tool),
            checkpoints_kept,
        }
        .into());
    }

    let relinked_events = relink_children(tx, &doomed, agent_id, branch, &target_tool).await?;

    let deleted = tx
        .execute(
            &format!("DELETE FROM events WHERE {ELIGIBLE}"),
            libsql::params![agent_id, branch, target_tool.as_str()],
        )
        .await?;
    anyhow::ensure!(
        deleted == doomed.len() as u64,
        "Rollup aborted: selected {} events but would delete {}",
        doomed.len(),
        deleted
    );

    let parent_id: Option<i64> = {
        let mut rows = tx
            .query(
                "SELECT id FROM events WHERE branch_name IS ?1 ORDER BY id DESC LIMIT 1",
                libsql::params![branch],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Some(row.get::<i64>(0)?),
            None => None,
        }
    };

    let title = format!("Subagent Rollup (deleted {deleted} events)");
    let metadata = serde_json::json!({
        "rolled_up_agent_id": agent_id,
        "rolled_up_tool": target_tool,
        "rolled_up_events": deleted,
    })
    .to_string();
    // traz-core owns UUID generation for events.
    let uuid = traz_core::Event::new(
        String::new(),
        String::new(),
        String::new(),
        None,
        None,
        None,
    )
    .uuid;

    tx.execute(
        "INSERT INTO events (uuid, tool, type, title, summary, metadata, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp)
         VALUES (?1, ?2, 'summary', ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9)",
        libsql::params![
            uuid,
            author.tool.as_str(),
            title,
            summary,
            metadata,
            branch,
            parent_id,
            author.agent_id.as_deref(),
            chrono::Utc::now().to_rfc3339()
        ],
    )
    .await?;
    let summary_event_id = tx.last_insert_rowid();

    if let Some(bytes) = embedding {
        tx.execute(
            "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            libsql::params![
                summary_event_id,
                bytes,
                "all-MiniLM-L6-v2",
                chrono::Utc::now().to_rfc3339()
            ],
        )
        .await?;
    }

    Ok(RollupOutcome {
        summary_event_id,
        rolled_up_tool: target_tool,
        rolled_up_events: deleted,
        relinked_events,
    })
}

/// The single tool that has eligible events for `agent_id` on `branch`.
async fn resolve_unique_tool(
    tx: &libsql::Transaction,
    agent_id: &str,
    branch: Option<&str>,
) -> Result<String> {
    let mut tools = Vec::new();
    {
        let mut rows = tx
            .query(
                "SELECT DISTINCT tool FROM events WHERE agent_id = ?1 AND branch_name IS ?2 \
                 AND COALESCE(is_checkpoint, 0) = 0 ORDER BY tool LIMIT ?3",
                libsql::params![agent_id, branch, (MAX_LISTED_TOOLS + 1) as i64],
            )
            .await?;
        while let Some(row) = rows.next().await? {
            tools.push(row.get::<String>(0)?);
        }
    }
    match tools.len() {
        1 => Ok(tools.remove(0)),
        0 => {
            let checkpoints_kept = count(
                tx,
                "SELECT COUNT(*) FROM events WHERE agent_id = ?1 AND branch_name IS ?2 \
                 AND COALESCE(is_checkpoint, 0) <> 0",
                libsql::params![agent_id, branch],
            )
            .await?;
            Err(RollupError::NoEligibleEvents {
                agent_id: agent_id.to_owned(),
                tool: None,
                checkpoints_kept,
            }
            .into())
        }
        _ => {
            if tools.len() > MAX_LISTED_TOOLS {
                tools.truncate(MAX_LISTED_TOOLS);
                tools.push("…".to_owned());
            }
            Err(RollupError::AmbiguousTarget {
                agent_id: agent_id.to_owned(),
                tools,
            }
            .into())
        }
    }
}

/// Point every surviving child of a doomed event at its nearest surviving
/// ancestor (or no parent). Returns how many events were re-linked.
///
/// Survivors are selected with `id NOT IN (...)` rather than `NOT (eligible)`:
/// for rows whose `agent_id` is NULL, `agent_id = ?` is NULL and `NOT (NULL)`
/// would wrongly exclude them.
async fn relink_children(
    tx: &libsql::Transaction,
    doomed: &HashMap<i64, Option<i64>>,
    agent_id: &str,
    branch: Option<&str>,
    tool: &str,
) -> Result<u64> {
    let mut children = Vec::new();
    {
        let mut rows = tx
            .query(
                &format!(
                    "SELECT id, parent_event_id FROM events \
                     WHERE parent_event_id IN (SELECT id FROM events WHERE {ELIGIBLE}) \
                     AND id NOT IN (SELECT id FROM events WHERE {ELIGIBLE})"
                ),
                libsql::params![agent_id, branch, tool],
            )
            .await?;
        while let Some(row) = rows.next().await? {
            children.push((row.get::<i64>(0)?, row.get::<i64>(1)?));
        }
    }

    for &(child, parent) in &children {
        let new_parent = nearest_surviving_ancestor(doomed, parent);
        tx.execute(
            "UPDATE events SET parent_event_id = ?1 WHERE id = ?2",
            libsql::params![new_parent, child],
        )
        .await?;
    }
    Ok(children.len() as u64)
}

/// Walk up from `start` (a doomed event) past every doomed event. The step
/// bound guards against a malformed cyclic graph.
fn nearest_surviving_ancestor(doomed: &HashMap<i64, Option<i64>>, start: i64) -> Option<i64> {
    let mut current = start;
    for _ in 0..=doomed.len() {
        match doomed.get(&current) {
            // `current` is doomed: continue with its parent, or stop at the root.
            Some(parent) => current = (*parent)?,
            None => return Some(current),
        }
    }
    None
}

async fn count(
    tx: &libsql::Transaction,
    sql: &str,
    params: impl libsql::params::IntoParams,
) -> Result<u64> {
    let mut rows = tx.query(sql, params).await?;
    match rows.next().await? {
        Some(row) => Ok(row.get::<i64>(0)?.max(0) as u64),
        None => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_surviving_ancestor_walks_past_doomed_chain() {
        // 1 <- 2 <- 3 (2 and 3 doomed): a child of 3 re-links to 1.
        let doomed = HashMap::from([(2, Some(1)), (3, Some(2))]);
        assert_eq!(nearest_surviving_ancestor(&doomed, 3), Some(1));
        assert_eq!(nearest_surviving_ancestor(&doomed, 2), Some(1));
        // Doomed root: no surviving ancestor.
        let doomed = HashMap::from([(5, None), (6, Some(5))]);
        assert_eq!(nearest_surviving_ancestor(&doomed, 6), None);
        // Malformed cycle terminates.
        let doomed = HashMap::from([(7, Some(8)), (8, Some(7))]);
        assert_eq!(nearest_surviving_ancestor(&doomed, 7), None);
    }
}
