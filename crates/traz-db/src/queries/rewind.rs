//! Rewinding memory to an earlier event.
//!
//! A rewind deletes every event created after an anchor event. By default it
//! is limited to one branch: [`RewindScope::Branch`] matches `branch_name`
//! exactly (`None` matches only events with no branch, never "all
//! branches"), and the anchor must be on that branch, so rewinding
//! `feature-a` never touches `main` or `feature-b`. [`RewindScope::AllBranches`]
//! deletes every later event on every branch, and is only used when the user
//! explicitly asks for it.
//!
//! Unlike a rollback, a rewind is not scoped to an owner: it removes later
//! events from every tool and agent on the branch, checkpoints included.
//! Surviving events (on other branches) whose parent is deleted are re-linked
//! to their nearest surviving ancestor.
//!
//! Everything (checking the anchor, counting, re-linking, deleting) runs in
//! one `IMMEDIATE` transaction under the connection's write lock, so a failure
//! at any point leaves the database exactly as it was.

use std::fmt;

use anyhow::Result;
use libsql::Value;

use crate::database::Db;
use crate::queries::dag::{finish, relink_and_delete, select_doomed, text};
use crate::queries::helpers::{MAX_FIELD_LEN, validate_field};

/// Events after the anchor on one branch, given `?1 = anchor id` and
/// `?2 = branch_name` (NULL matches only events with no branch).
const AFTER_ANCHOR_ON_BRANCH: &str = "id > ?1 AND branch_name IS ?2";

/// Events after the anchor on every branch, given `?1 = anchor id`.
const AFTER_ANCHOR_EVERYWHERE: &str = "id > ?1";

/// Which events a rewind may delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindScope<'a> {
    /// Only events on exactly this branch. `None` means events recorded
    /// outside a git branch. The anchor must be on the same branch.
    Branch(Option<&'a str>),
    /// Every event after the anchor, on every branch.
    AllBranches,
}

impl RewindScope<'_> {
    fn predicate(&self) -> &'static str {
        match self {
            RewindScope::Branch(_) => AFTER_ANCHOR_ON_BRANCH,
            RewindScope::AllBranches => AFTER_ANCHOR_EVERYWHERE,
        }
    }

    fn params(&self, anchor_id: i64) -> Vec<Value> {
        match self {
            RewindScope::Branch(branch) => vec![Value::from(anchor_id), text(*branch)],
            RewindScope::AllBranches => vec![Value::from(anchor_id)],
        }
    }

    fn validate(&self) -> Result<()> {
        if let RewindScope::Branch(Some(branch)) = self {
            validate_field("branch_name", branch, MAX_FIELD_LEN)?;
        }
        Ok(())
    }
}

/// What a successful rewind did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindOutcome {
    /// The event memory was rewound to. It is kept.
    pub anchor_id: i64,
    /// Number of events deleted.
    pub deleted_events: u64,
    /// Surviving events whose `parent_event_id` pointed at a deleted event
    /// and were re-linked to their nearest surviving ancestor.
    pub relinked_events: u64,
}

/// Rewind failures callers may want to tell apart. Returned inside
/// [`anyhow::Error`]; use `downcast_ref::<RewindError>()`. In every case the
/// database is left unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewindError {
    /// No event has the anchor's ID.
    AnchorNotFound { anchor_id: i64 },
    /// The anchor is on a different branch from the one being rewound.
    AnchorOnOtherBranch {
        anchor_id: i64,
        anchor_branch: Option<String>,
        branch: Option<String>,
    },
}

fn describe_branch(branch: Option<&str>) -> String {
    match branch {
        Some(branch) => format!("on branch '{branch}'"),
        None => "outside a git branch".to_string(),
    }
}

impl fmt::Display for RewindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RewindError::AnchorNotFound { anchor_id } => {
                write!(f, "Event #{anchor_id} not found; nothing was deleted")
            }
            RewindError::AnchorOnOtherBranch {
                anchor_id,
                anchor_branch,
                branch,
            } => write!(
                f,
                "Event #{anchor_id} was recorded {}, but this rewind is limited to events {}; \
                 nothing was deleted. Pick an event from this branch, or rewind every branch \
                 explicitly",
                describe_branch(anchor_branch.as_deref()),
                describe_branch(branch.as_deref()),
            ),
        }
    }
}

impl std::error::Error for RewindError {}

impl Db {
    /// Delete the events after `anchor_id` that `scope` covers.
    ///
    /// The anchor itself is kept. With [`RewindScope::Branch`] the anchor must
    /// be on that branch, and only that branch's later events are deleted;
    /// see the module docs. Fails with [`RewindError`] if the anchor does not
    /// exist or is on another branch.
    ///
    /// Everything happens in one transaction: on any error nothing changes.
    pub async fn rewind_to(&self, anchor_id: i64, scope: RewindScope<'_>) -> Result<RewindOutcome> {
        scope.validate()?;

        let _write_guard = self.write_lock.lock().await;
        // IMMEDIATE takes SQLite's write lock up front, so no other process
        // can add or remove events between checking the anchor and deleting.
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await?;

        let result = rewind_in_tx(&tx, anchor_id, scope).await;
        finish(tx, result, "rewind").await
    }

    /// Number of events [`Db::rewind_to`] would delete right now, after the
    /// same anchor checks. For showing in a confirmation prompt; the rewind
    /// itself reports what it actually deleted.
    pub async fn count_rewind(&self, anchor_id: i64, scope: RewindScope<'_>) -> Result<u64> {
        scope.validate()?;
        check_anchor(&self.conn, anchor_id, scope).await?;
        let mut rows = self
            .conn
            .query(
                &format!("SELECT COUNT(*) FROM events WHERE {}", scope.predicate()),
                scope.params(anchor_id),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(row.get::<i64>(0)? as u64),
            None => Ok(0),
        }
    }
}

/// Fail unless the anchor exists and, for a branch rewind, is on that branch.
async fn check_anchor(
    conn: &libsql::Connection,
    anchor_id: i64,
    scope: RewindScope<'_>,
) -> Result<()> {
    let mut rows = conn
        .query(
            "SELECT branch_name FROM events WHERE id = ?1",
            libsql::params![anchor_id],
        )
        .await?;
    let anchor_branch: Option<String> = match rows.next().await? {
        Some(row) => row.get::<Option<String>>(0)?,
        None => return Err(RewindError::AnchorNotFound { anchor_id }.into()),
    };
    if let RewindScope::Branch(branch) = scope
        && anchor_branch.as_deref() != branch
    {
        return Err(RewindError::AnchorOnOtherBranch {
            anchor_id,
            anchor_branch,
            branch: branch.map(str::to_owned),
        }
        .into());
    }
    Ok(())
}

async fn rewind_in_tx(
    tx: &libsql::Transaction,
    anchor_id: i64,
    scope: RewindScope<'_>,
) -> Result<RewindOutcome> {
    check_anchor(tx, anchor_id, scope).await?;

    let predicate = scope.predicate();
    let params = scope.params(anchor_id);
    let doomed = select_doomed(tx, predicate, &params).await?;
    let (deleted_events, relinked_events) = if doomed.is_empty() {
        (0, 0)
    } else {
        relink_and_delete(tx, &doomed, predicate, &params).await?
    };

    Ok(RewindOutcome {
        anchor_id,
        deleted_events,
        relinked_events,
    })
}
