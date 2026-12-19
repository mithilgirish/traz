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

use std::fmt;

use anyhow::Result;
use libsql::Value;
use traz_core::EventOwner;

use crate::database::Db;
use crate::queries::dag::{count, relink_and_delete, select_doomed, text};
use crate::queries::helpers::{MAX_FIELD_LEN, validate_field};

/// The owner's events after its checkpoint, given `?1 = tool`,
/// `?2 = agent_id` (NULL matches only the main agent), `?3 = branch_name`
/// (NULL matches only events with no branch) and `?4 = checkpoint id`.
///
/// No checkpoint can match: `?4` is the owner's latest checkpoint on the
/// branch, so the owner has none after it, and other owners' rows are
/// excluded by `tool` and `agent_id`.
const AFTER_CHECKPOINT: &str = "tool = ?1 AND agent_id IS ?2 AND branch_name IS ?3 AND id > ?4";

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
        validate_field("tool", &owner.tool, MAX_FIELD_LEN)?;
        if let Some(ref agent) = owner.agent_id {
            validate_field("agent_id", agent, MAX_FIELD_LEN)?;
        }
        if let Some(branch) = branch {
            validate_field("branch_name", branch, MAX_FIELD_LEN)?;
        }

        let _write_guard = self.write_lock.lock().await;
        // IMMEDIATE takes SQLite's write lock up front, so no other process
        // can add or remove events between finding the checkpoint and
        // deleting.
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await?;

        let result = rollback_in_tx(self, &tx, owner, branch).await;
        self.finish_delete(tx, result, "rollback", None).await
    }
}

async fn rollback_in_tx(
    db: &Db,
    tx: &libsql::Transaction,
    owner: &EventOwner,
    branch: Option<&str>,
) -> Result<RollbackOutcome> {
    let tool = owner.tool.as_str();
    let agent_id = owner.agent_id.as_deref();

    let checkpoint_id: Option<i64> = {
        let mut rows = tx
            .query(
                "SELECT id FROM events WHERE tool = ?1 AND agent_id IS ?2 AND branch_name IS ?3 \
                 AND COALESCE(is_checkpoint, 0) <> 0 ORDER BY id DESC LIMIT 1",
                vec![Value::from(tool), text(agent_id), text(branch)],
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

    let params = [
        Value::from(tool),
        text(agent_id),
        text(branch),
        Value::from(checkpoint_id),
    ];
    let doomed = select_doomed(tx, AFTER_CHECKPOINT, &params).await?;
    let (deleted_events, relinked_events) = if doomed.is_empty() {
        (0, 0)
    } else {
        db.backup_before_delete("rollback").await?;
        relink_and_delete(tx, &doomed, AFTER_CHECKPOINT, &params).await?
    };

    Ok(RollbackOutcome {
        checkpoint_id,
        deleted_events,
        relinked_events,
    })
}
