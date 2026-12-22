//! Helpers shared by operations that delete events (rollups, rollbacks).
//!
//! Every event's `parent_event_id` points at an earlier event, forming a DAG.
//! `parent_event_id` has no foreign key, so a delete that leaves a survivor
//! pointing at a removed event would silently dangle. These helpers let a
//! destructive operation select exactly what it removes, re-link survivors to
//! their nearest surviving ancestor, delete, and check it deleted what it
//! selected, all inside the caller's transaction.

use std::collections::HashMap;

use anyhow::Result;
use libsql::Value;

/// Map of every event matching `predicate` to its `parent_event_id`.
///
/// `predicate` is a SQL condition over `events` whose placeholders are bound
/// from `params`. It must only contain trusted, constant SQL.
pub(crate) async fn select_doomed(
    tx: &libsql::Transaction,
    predicate: &str,
    params: &[Value],
) -> Result<HashMap<i64, Option<i64>>> {
    let mut doomed = HashMap::new();
    let mut rows = tx
        .query(
            &format!("SELECT id, parent_event_id FROM events WHERE {predicate}"),
            params.to_vec(),
        )
        .await?;
    while let Some(row) = rows.next().await? {
        doomed.insert(row.get::<i64>(0)?, row.get::<Option<i64>>(1)?);
    }
    Ok(doomed)
}

/// The IDs of `doomed`, ascending. A preview records them, and the operation
/// confirmed from it compares them with what it is about to delete.
pub(crate) fn sorted_ids(doomed: &HashMap<i64, Option<i64>>) -> Vec<i64> {
    let mut ids: Vec<i64> = doomed.keys().copied().collect();
    ids.sort_unstable();
    ids
}

/// Re-link every surviving child of a doomed event to its nearest surviving
/// ancestor (or to no parent), then delete the doomed events and their
/// embeddings.
///
/// Embeddings are deleted explicitly rather than left to `ON DELETE CASCADE`,
/// which only runs on connections with `PRAGMA foreign_keys = ON`.
///
/// `doomed` must be what [`select_doomed`] returned for the same `predicate`
/// and `params` in the same transaction. The delete is checked against it, so
/// a predicate that matches a different set of rows aborts the operation
/// (the caller then rolls the transaction back). Returns
/// `(deleted, relinked)`.
pub(crate) async fn relink_and_delete(
    tx: &libsql::Transaction,
    doomed: &HashMap<i64, Option<i64>>,
    predicate: &str,
    params: &[Value],
) -> Result<(u64, u64)> {
    let relinked = relink_children(tx, doomed, predicate, params).await?;
    tx.execute(
        &format!(
            "DELETE FROM event_embeddings \
             WHERE event_id IN (SELECT id FROM events WHERE {predicate})"
        ),
        params.to_vec(),
    )
    .await?;
    let deleted = tx
        .execute(
            &format!("DELETE FROM events WHERE {predicate}"),
            params.to_vec(),
        )
        .await?;
    anyhow::ensure!(
        deleted == doomed.len() as u64,
        "Aborted: selected {} events but would delete {}",
        doomed.len(),
        deleted
    );
    Ok((deleted, relinked))
}

/// Point every surviving child of a doomed event at its nearest surviving
/// ancestor (or no parent). Returns how many events were re-linked.
///
/// Survivors are selected with `id NOT IN (...)` rather than `NOT (predicate)`:
/// for rows where a compared column is NULL, `column = ?` is NULL and
/// `NOT (NULL)` would wrongly exclude them.
async fn relink_children(
    tx: &libsql::Transaction,
    doomed: &HashMap<i64, Option<i64>>,
    predicate: &str,
    params: &[Value],
) -> Result<u64> {
    let mut children = Vec::new();
    {
        let mut rows = tx
            .query(
                &format!(
                    "SELECT id, parent_event_id FROM events \
                     WHERE parent_event_id IN (SELECT id FROM events WHERE {predicate}) \
                     AND id NOT IN (SELECT id FROM events WHERE {predicate})"
                ),
                params.to_vec(),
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
pub(crate) fn nearest_surviving_ancestor(
    doomed: &HashMap<i64, Option<i64>>,
    start: i64,
) -> Option<i64> {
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

/// Run a `SELECT COUNT(*) ...` and return the count.
pub(crate) async fn count(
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

/// Commit `tx` if `result` is `Ok`, otherwise roll it back explicitly and
/// return the original error.
///
/// Dropping a libsql transaction also rolls it back, but by panicking if the
/// rollback fails; this reports that failure and keeps the original error.
pub(crate) async fn finish<T>(
    tx: libsql::Transaction,
    result: Result<T>,
    operation: &str,
) -> Result<T> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::error!("Failed to roll back {operation} transaction: {rollback_err}");
            }
            Err(err)
        }
    }
}

/// A nullable text parameter.
pub(crate) fn text(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |s| Value::Text(s.to_owned()))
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
