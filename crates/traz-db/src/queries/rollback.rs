//! Rolling an owner's memory back to its own latest checkpoint.
//!
//! A rollback is scoped to one owner: the `tool` and `agent_id` that wrote
//! the checkpoint (`agent_id` NULL is its own owner, the client's main agent,
//! not "every agent"). It returns to that owner's latest checkpoint on exactly
//! the given branch (`NULL` included) and deletes only that owner's later,
//! non-checkpoint events there. Other tools, other agents, other branches and
//! all checkpoints are kept. Surviving events whose parent is deleted are
//! re-linked to their nearest surviving ancestor.
//!
//! Everything (finding the checkpoint, re-linking, deleting) runs in one
//! `IMMEDIATE` transaction under the connection's write lock. Embeddings go
//! with their events through `ON DELETE CASCADE` and the full-text index
//! through its triggers, both inside the same transaction, so a failure at any
//! point leaves the database exactly as it was.
//!
//! To show what a rollback would delete first, take a [`RollbackPreview`] with
//! [`Db::preview_rollback`] and pass it to [`Db::rollback_previewed`], which
//! deletes exactly those events or refuses. No lock is held in between.

use std::collections::HashMap;
use std::fmt;

use anyhow::Result;
use libsql::Value;
use traz_core::EventOwner;

use crate::database::Db;
use crate::queries::dag::{count, finish, relink_and_delete, select_doomed, sorted_ids, text};
use crate::queries::helpers::{MAX_FIELD_LEN, validate_field};

/// The owner's events after its checkpoint, given `?1 = tool`,
/// `?2 = agent_id` (NULL matches only the main agent), `?3 = branch_name`
/// (NULL matches only events with no branch) and `?4 = checkpoint id`.
///
/// No checkpoint can match: `?4` is the owner's latest checkpoint on the
/// branch, so the owner has none after it, and other owners' rows are
/// excluded by `tool` and `agent_id`.
const AFTER_CHECKPOINT: &str = "tool = ?1 AND agent_id IS ?2 AND branch_name IS ?3 AND id > ?4";

/// Exactly what a rollback would delete, captured so it can be shown first.
///
/// Pass it to [`Db::rollback_previewed`] once confirmed. That deletes these
/// events and nothing else, or fails with [`RollbackError::SelectionChanged`]
/// if the checkpoint or the events after it have changed since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackPreview {
    owner: EventOwner,
    branch: Option<String>,
    checkpoint_id: i64,
    /// Sorted IDs of the events that would be deleted.
    event_ids: Vec<i64>,
}

impl RollbackPreview {
    /// The checkpoint memory would be rolled back to.
    pub fn checkpoint_id(&self) -> i64 {
        self.checkpoint_id
    }

    /// IDs of the events that would be deleted, in ascending order.
    pub fn event_ids(&self) -> &[i64] {
        &self.event_ids
    }
}

/// What a successful rollback did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackOutcome {
    /// The checkpoint memory was rolled back to.
    pub checkpoint_id: i64,
    /// Number of events deleted.
    pub deleted_events: u64,
    /// Surviving events whose `parent_event_id` pointed at a deleted event
    /// and were re-linked to their nearest surviving ancestor.
    pub relinked_events: u64,
}

/// Rollback failures callers may want to tell apart. Returned inside
/// [`anyhow::Error`]; use `downcast_ref::<RollbackError>()`. In every case the
/// database is left unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackError {
    /// The owner has no checkpoint on the branch. `other_checkpoints` counts
    /// checkpoints on the branch that belong to other owners, which a
    /// rollback never uses.
    NoCheckpoint {
        owner: String,
        branch: Option<String>,
        other_checkpoints: u64,
    },
    /// The owner's latest checkpoint, or the events after it, changed after
    /// the rollback was previewed, so it no longer deletes what was shown.
    SelectionChanged { previewed: u64, now: u64 },
}

impl fmt::Display for RollbackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RollbackError::NoCheckpoint {
                owner,
                branch,
                other_checkpoints,
            } => {
                match branch {
                    Some(branch) => write!(f, "No checkpoint by '{owner}' on branch '{branch}'")?,
                    None => write!(f, "No checkpoint by '{owner}' outside a git branch")?,
                }
                write!(f, "; nothing was deleted")?;
                if *other_checkpoints > 0 {
                    write!(
                        f,
                        ". {other_checkpoints} checkpoint(s) here belong to other tools or \
                         agents; a rollback only returns to its owner's own checkpoint"
                    )?;
                }
                Ok(())
            }
            RollbackError::SelectionChanged { previewed, now } => write!(
                f,
                "Memory changed while the rollback was waiting for confirmation ({previewed} \
                 event(s) to delete then, {now} now); nothing was deleted. Review the new list \
                 and confirm again"
            ),
        }
    }
}

impl std::error::Error for RollbackError {}

impl Db {
    /// Roll `owner`'s memory back to its latest checkpoint on `branch`.
    ///
    /// `branch` is matched exactly: `None` means events with no branch, never
    /// "all branches". Deletes `owner`'s non-checkpoint events created after
    /// that checkpoint on that branch and nothing else; see the module docs.
    /// Fails with [`RollbackError::NoCheckpoint`] if `owner` has no
    /// checkpoint there.
    ///
    /// Everything happens in one transaction: on any error nothing changes.
    pub async fn rollback_to_checkpoint(
        &self,
        owner: &EventOwner,
        branch: Option<&str>,
    ) -> Result<RollbackOutcome> {
        self.rollback(owner, branch, None).await
    }

    /// Record exactly which events [`Db::rollback_to_checkpoint`] would
    /// delete right now, without changing anything. Fails as the rollback
    /// itself would, for example if `owner` has no checkpoint on `branch`.
    pub async fn preview_rollback(
        &self,
        owner: &EventOwner,
        branch: Option<&str>,
    ) -> Result<RollbackPreview> {
        validate_target(owner, branch)?;
        // One transaction, so the checkpoint and the events after it come
        // from the same snapshot.
        let _write_guard = self.write_lock.lock().await;
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Deferred)
            .await?;
        let result = select_rollback(&tx, owner, branch).await;
        let (checkpoint_id, doomed) = finish(tx, result, "rollback preview").await?;
        Ok(RollbackPreview {
            owner: owner.clone(),
            branch: branch.map(str::to_owned),
            checkpoint_id,
            event_ids: sorted_ids(&doomed),
        })
    }

    /// Perform a rollback confirmed from `preview`.
    ///
    /// Deletes exactly the previewed events. If the owner's latest checkpoint
    /// or the events after it have changed since the preview, fails with
    /// [`RollbackError::SelectionChanged`] and deletes nothing: take a new
    /// preview and ask again.
    pub async fn rollback_previewed(&self, preview: &RollbackPreview) -> Result<RollbackOutcome> {
        self.rollback(&preview.owner, preview.branch.as_deref(), Some(preview))
            .await
    }

    async fn rollback(
        &self,
        owner: &EventOwner,
        branch: Option<&str>,
        expected: Option<&RollbackPreview>,
    ) -> Result<RollbackOutcome> {
        validate_target(owner, branch)?;

        let _write_guard = self.write_lock.lock().await;
        // IMMEDIATE takes SQLite's write lock up front, so no other process
        // can add or remove events between finding the checkpoint and
        // deleting.
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await?;

        let result = rollback_in_tx(self, &tx, owner, branch, expected).await;
        self.finish_delete(tx, result, "rollback", None).await
    }
}

fn validate_target(owner: &EventOwner, branch: Option<&str>) -> Result<()> {
    validate_field("tool", &owner.tool, MAX_FIELD_LEN)?;
    if let Some(ref agent) = owner.agent_id {
        validate_field("agent_id", agent, MAX_FIELD_LEN)?;
    }
    if let Some(branch) = branch {
        validate_field("branch_name", branch, MAX_FIELD_LEN)?;
    }
    Ok(())
}

/// The parameters of [`AFTER_CHECKPOINT`].
fn after_checkpoint(owner: &EventOwner, branch: Option<&str>, checkpoint_id: i64) -> [Value; 4] {
    [
        Value::from(owner.tool.as_str()),
        text(owner.agent_id.as_deref()),
        text(branch),
        Value::from(checkpoint_id),
    ]
}

/// `owner`'s latest checkpoint on `branch`, and the events after it that a
/// rollback deletes.
async fn select_rollback(
    tx: &libsql::Transaction,
    owner: &EventOwner,
    branch: Option<&str>,
) -> Result<(i64, HashMap<i64, Option<i64>>)> {
    let checkpoint_id: Option<i64> = {
        let mut rows = tx
            .query(
                "SELECT id FROM events WHERE tool = ?1 AND agent_id IS ?2 AND branch_name IS ?3 \
                 AND COALESCE(is_checkpoint, 0) <> 0 ORDER BY id DESC LIMIT 1",
                vec![
                    Value::from(owner.tool.as_str()),
                    text(owner.agent_id.as_deref()),
                    text(branch),
                ],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Some(row.get::<i64>(0)?),
            None => None,
        }
    };

    let Some(checkpoint_id) = checkpoint_id else {
        let total = count(
            tx,
            "SELECT COUNT(*) FROM events WHERE branch_name IS ?1 \
             AND COALESCE(is_checkpoint, 0) <> 0",
            vec![text(branch)],
        )
        .await?;
        return Err(RollbackError::NoCheckpoint {
            owner: owner.to_string(),
            branch: branch.map(str::to_owned),
            other_checkpoints: total,
        }
        .into());
    };

    let params = after_checkpoint(owner, branch, checkpoint_id);
    let doomed = select_doomed(tx, AFTER_CHECKPOINT, &params).await?;
    Ok((checkpoint_id, doomed))
}

/// The rollback itself. With `expected`, refuses unless it returns to the
/// previewed checkpoint and deletes exactly the previewed events.
async fn rollback_in_tx(
    db: &Db,
    tx: &libsql::Transaction,
    owner: &EventOwner,
    branch: Option<&str>,
    expected: Option<&RollbackPreview>,
) -> Result<RollbackOutcome> {
    let (checkpoint_id, doomed) = select_rollback(tx, owner, branch).await?;
    if let Some(expected) = expected {
        let selected = sorted_ids(&doomed);
        if checkpoint_id != expected.checkpoint_id || selected != expected.event_ids {
            return Err(RollbackError::SelectionChanged {
                previewed: expected.event_ids.len() as u64,
                now: selected.len() as u64,
            }
            .into());
        }
    }
    let (deleted_events, relinked_events) = if doomed.is_empty() {
        (0, 0)
    } else {
        db.backup_before_delete("rollback").await?;
        let params = after_checkpoint(owner, branch, checkpoint_id);
        relink_and_delete(tx, &doomed, AFTER_CHECKPOINT, &params).await?
    };

    Ok(RollbackOutcome {
        checkpoint_id,
        deleted_events,
        relinked_events,
    })
}
