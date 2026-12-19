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
//! Everything (checking the anchor, selecting, re-linking, deleting) runs in
//! one `IMMEDIATE` transaction under the connection's write lock, so a failure
//! at any point leaves the database exactly as it was.
//!
//! A rewind the user confirms interactively goes through a
//! [`RewindPreview`]: [`Db::preview_rewind`] records exactly which events
//! would be deleted, and [`Db::rewind_previewed`] deletes only if that is
//! still exactly the set, so an event written while the user was reading the
//! prompt is never deleted unseen. No lock is held in between.

use std::collections::HashMap;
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

/// Exactly what a rewind would delete, captured for a confirmation prompt.
///
/// Pass it to [`Db::rewind_previewed`] once the user confirms. That deletes
/// these events and nothing else, or fails with
/// [`RewindError::SelectionChanged`] if the set has changed since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPreview {
    anchor_id: i64,
    all_branches: bool,
    branch: Option<String>,
    /// Sorted IDs of the events that would be deleted.
    event_ids: Vec<i64>,
}

impl RewindPreview {
    /// The event to rewind to (kept).
    pub fn anchor_id(&self) -> i64 {
        self.anchor_id
    }

    /// The scope the preview was taken in.
    pub fn scope(&self) -> RewindScope<'_> {
        if self.all_branches {
            RewindScope::AllBranches
        } else {
            RewindScope::Branch(self.branch.as_deref())
        }
    }

    /// Number of events that would be deleted.
    pub fn event_count(&self) -> u64 {
        self.event_ids.len() as u64
    }

    /// IDs of the events that would be deleted, in ascending order.
    pub fn event_ids(&self) -> &[i64] {
        &self.event_ids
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
    /// Events were added to or removed from the rewind's scope after it was
    /// previewed, so it no longer deletes what the user confirmed.
    SelectionChanged {
        anchor_id: i64,
        previewed: u64,
        now: u64,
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
            RewindError::SelectionChanged {
                anchor_id,
                previewed,
                now,
            } => write!(
                f,
                "Memory changed while the rewind to event #{anchor_id} was waiting for \
                 confirmation ({previewed} event(s) to delete then, {now} now); nothing was \
                 deleted. Review the new list and confirm again"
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

        let result = rewind_in_tx(self, &tx, anchor_id, scope, None).await;
        self.finish_delete(tx, result, "rewind", None).await
    }

    /// Record exactly which events [`Db::rewind_to`] would delete right now,
    /// after the same anchor checks, without changing anything. Show
    /// [`RewindPreview::event_count`] in a confirmation prompt, then pass the
    /// preview to [`Db::rewind_previewed`].
    pub async fn preview_rewind(
        &self,
        anchor_id: i64,
        scope: RewindScope<'_>,
    ) -> Result<RewindPreview> {
        scope.validate()?;
        // One transaction, so the anchor check and the selection see the same
        // snapshot. The write lock serialises it with other users of this
        // connection; it is released before the preview is returned, so
        // nothing is held while the user reads the prompt.
        let _write_guard = self.write_lock.lock().await;
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Deferred)
            .await?;
        let result = async {
            check_anchor(&tx, anchor_id, scope).await?;
            let doomed = select_doomed(&tx, scope.predicate(), &scope.params(anchor_id)).await?;
            Ok(sorted_ids(&doomed))
        }
        .await;
        let event_ids = finish(tx, result, "rewind preview").await?;
        let (all_branches, branch) = match scope {
            RewindScope::Branch(branch) => (false, branch.map(str::to_owned)),
            RewindScope::AllBranches => (true, None),
        };
        Ok(RewindPreview {
            anchor_id,
            all_branches,
            branch,
            event_ids,
        })
    }

    /// Perform a rewind the user confirmed from `preview`.
    ///
    /// Deletes exactly the previewed events. If any event was added to or
    /// removed from the rewind's scope since the preview, fails with
    /// [`RewindError::SelectionChanged`] and deletes nothing: take a new
    /// preview and ask again. The anchor checks are repeated, and everything
    /// happens in one transaction, as for [`Db::rewind_to`].
    pub async fn rewind_previewed(&self, preview: &RewindPreview) -> Result<RewindOutcome> {
        let scope = preview.scope();
        scope.validate()?;

        let _write_guard = self.write_lock.lock().await;
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await?;

        let result = rewind_in_tx(
            self,
            &tx,
            preview.anchor_id,
            scope,
            Some(&preview.event_ids),
        )
        .await;
        self.finish_delete(tx, result, "rewind", None).await
    }
}

fn sorted_ids(doomed: &HashMap<i64, Option<i64>>) -> Vec<i64> {
    let mut ids: Vec<i64> = doomed.keys().copied().collect();
    ids.sort_unstable();
    ids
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

/// The rewind itself. With `expected` (a preview's sorted IDs), refuses
/// unless exactly those events are selected.
async fn rewind_in_tx(
    db: &Db,
    tx: &libsql::Transaction,
    anchor_id: i64,
    scope: RewindScope<'_>,
    expected: Option<&[i64]>,
) -> Result<RewindOutcome> {
    check_anchor(tx, anchor_id, scope).await?;

    let predicate = scope.predicate();
    let params = scope.params(anchor_id);
    let doomed = select_doomed(tx, predicate, &params).await?;
    if let Some(expected) = expected {
        // Compare the IDs, not just the count: one event can be removed and
        // another added in between.
        let selected = sorted_ids(&doomed);
        if selected != expected {
            return Err(RewindError::SelectionChanged {
                anchor_id,
                previewed: expected.len() as u64,
                now: selected.len() as u64,
            }
            .into());
        }
    }
    let (deleted_events, relinked_events) = if doomed.is_empty() {
        (0, 0)
    } else {
        db.backup_before_delete("rewind").await?;
        relink_and_delete(tx, &doomed, predicate, &params).await?
    };

    Ok(RewindOutcome {
        anchor_id,
        deleted_events,
        relinked_events,
    })
}
