//! Compressing old events into one "epoch" event.
//!
//! Compress deletes every non-epoch event older than a cutoff, on every
//! branch and from every tool, and inserts one `epoch` event in their place.
//! The epoch's summary is the caller's text followed by a digest that lists
//! the compressed events (date, type, title, tool and branch), so their gist
//! stays searchable; the full events remain in the backup taken first (see
//! [`crate::backup`]).
//!
//! The cutoff is computed once, in Rust, so the selection and the delete use
//! the same instant. [`Db::preview_compress`] records exactly which events a
//! compress would remove; [`Db::compress_previewed`] removes exactly those or
//! refuses with [`CompressError::SelectionChanged`], so a confirmation dialog
//! never deletes more than it showed.

use std::collections::HashMap;
use std::fmt;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use libsql::Value;

use crate::database::Db;
use crate::queries::dag::{relink_and_delete, select_doomed, sorted_ids};
use crate::queries::helpers::MAX_SUMMARY_LEN;

/// The window `traz compress` and the TUI start with.
pub const DEFAULT_COMPRESS_DAYS: u32 = 14;
/// Upper bound on the window, so the cutoff stays a valid date.
pub const MAX_COMPRESS_DAYS: u32 = 36_500;
/// Longest summary (or TUI note) a compress accepts, in bytes. The rest of
/// the epoch's summary is kept for the digest of what it replaced.
pub const MAX_COMPRESS_SUMMARY: usize = MAX_SUMMARY_LEN / 2;

/// Events older than the cutoff (`?1`), except earlier epochs.
const OLDER_THAN_CUTOFF: &str = "datetime(timestamp) < datetime(?1) AND type != 'epoch'";

/// What [`Db::compress_previewed`] will remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressPreview {
    older_than_days: u32,
    /// `YYYY-MM-DD HH:MM:SS` UTC, fixed when the preview was taken.
    cutoff: String,
    event_ids: Vec<i64>,
    oldest: Option<String>,
    newest: Option<String>,
}

impl CompressPreview {
    pub fn older_than_days(&self) -> u32 {
        self.older_than_days
    }

    pub fn event_count(&self) -> usize {
        self.event_ids.len()
    }

    /// The IDs of the events that will be removed, ascending.
    pub fn event_ids(&self) -> &[i64] {
        &self.event_ids
    }

    /// Times of the oldest and newest event that will be removed, in UTC
    /// (`YYYY-MM-DD HH:MM:SS`).
    pub fn time_range(&self) -> Option<(&str, &str)> {
        Some((self.oldest.as_deref()?, self.newest.as_deref()?))
    }
}

/// Result of a compress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressOutcome {
    pub compressed_events: u64,
    /// The new epoch event, or `None` if nothing was old enough.
    pub epoch_event_id: Option<i64>,
    /// The backup taken first, or `None` if nothing was compressed or
    /// automatic backups are off.
    pub backup: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompressError {
    /// The summary is empty or only whitespace.
    EmptySummary,
    SummaryTooLong {
        len: usize,
    },
    InvalidWindow {
        days: u32,
    },
    /// Events entered or left the window after the preview.
    SelectionChanged {
        previewed: usize,
        now: usize,
    },
}

impl fmt::Display for CompressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySummary => write!(
                f,
                "The compress summary is empty; nothing was compressed. Describe the work \
                 being compressed: it replaces those events"
            ),
            Self::SummaryTooLong { len } => write!(
                f,
                "The compress summary is {len} bytes; at most {MAX_COMPRESS_SUMMARY} are \
                 allowed, so the epoch has room to list the events it replaces. Nothing was \
                 compressed"
            ),
            Self::InvalidWindow { days } => write!(
                f,
                "Cannot compress events older than {days} days: the window must be at most \
                 {MAX_COMPRESS_DAYS} days; nothing was compressed"
            ),
            Self::SelectionChanged { previewed, now } => write!(
                f,
                "Memory changed while the compress was waiting for confirmation, so it would \
                 no longer compress the events shown ({previewed} then, {now} now, not all the \
                 same ones); nothing was compressed. Review and confirm again"
            ),
        }
    }
}

impl std::error::Error for CompressError {}

impl Db {
    /// Compress events older than `older_than_days` into one epoch event
    /// whose summary is `summary` followed by a digest of the events.
    ///
    /// Takes a backup first when anything will be compressed. Everything
    /// happens in one transaction: on any error nothing changes.
    pub async fn compress_events(
        &self,
        older_than_days: u32,
        summary: &str,
    ) -> Result<CompressOutcome> {
        let summary = check_compress_summary(summary)?;
        let cutoff = cutoff(older_than_days)?;
        self.compress(older_than_days, &cutoff, Some(summary), None)
            .await
    }

    /// Record exactly which events a compress of `older_than_days` would
    /// remove right now, without changing anything.
    pub async fn preview_compress(&self, older_than_days: u32) -> Result<CompressPreview> {
        let cutoff = cutoff(older_than_days)?;
        let _write_guard = self.write_lock.lock().await;
        let mut rows = self
            .conn
            .query(
                // datetime() reports in UTC whatever offset was stored.
                &format!(
                    "SELECT id, datetime(timestamp) FROM events WHERE {OLDER_THAN_CUTOFF} \
                     ORDER BY datetime(timestamp), id"
                ),
                [cutoff.as_str()],
            )
            .await?;
        let mut event_ids = Vec::new();
        let (mut oldest, mut newest) = (None, None);
        while let Some(row) = rows.next().await? {
            event_ids.push(row.get::<i64>(0)?);
            let timestamp: String = row.get(1)?;
            oldest.get_or_insert_with(|| timestamp.clone());
            newest = Some(timestamp);
        }
        event_ids.sort_unstable();
        Ok(CompressPreview {
            older_than_days,
            cutoff,
            event_ids,
            oldest,
            newest,
        })
    }

    /// Perform a compress the user confirmed from `preview`, with an optional
    /// note of their own above the digest.
    ///
    /// Removes exactly the previewed events, using the preview's cutoff. If
    /// any event entered or left the window since, fails with
    /// [`CompressError::SelectionChanged`] and changes nothing.
    pub async fn compress_previewed(
        &self,
        preview: &CompressPreview,
        note: Option<&str>,
    ) -> Result<CompressOutcome> {
        let note = match note.map(str::trim).filter(|n| !n.is_empty()) {
            Some(note) => Some(check_compress_summary(note)?),
            None => None,
        };
        self.compress(
            preview.older_than_days,
            &preview.cutoff,
            note,
            Some(&preview.event_ids),
        )
        .await
    }

    async fn compress(
        &self,
        older_than_days: u32,
        cutoff: &str,
        note: Option<&str>,
        expected: Option<&[i64]>,
    ) -> Result<CompressOutcome> {
        let _write_guard = self.write_lock.lock().await;
        // IMMEDIATE so no other process can commit between selecting, the
        // backup and the delete.
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await?;
        let result = self
            .compress_in_tx(&tx, older_than_days, cutoff, note, expected)
            .await;
        self.finish_delete(tx, result, "compress", None).await
    }

    async fn compress_in_tx(
        &self,
        tx: &libsql::Transaction,
        older_than_days: u32,
        cutoff: &str,
        note: Option<&str>,
        expected: Option<&[i64]>,
    ) -> Result<CompressOutcome> {
        let params = [Value::from(cutoff)];
        let doomed: HashMap<i64, Option<i64>> =
            select_doomed(tx, OLDER_THAN_CUTOFF, &params).await?;
        if let Some(expected) = expected {
            let selected = sorted_ids(&doomed);
            if selected != expected {
                return Err(CompressError::SelectionChanged {
                    previewed: expected.len(),
                    now: selected.len(),
                }
                .into());
            }
        }
        if doomed.is_empty() {
            return Ok(CompressOutcome {
                compressed_events: 0,
                epoch_event_id: None,
                backup: None,
            });
        }

        // The note is capped at MAX_COMPRESS_SUMMARY, so the digest always
        // has room for at least its header and "and N more" line.
        let prefix = note.map(|n| format!("{n}\n\n")).unwrap_or_default();
        let digest = digest(tx, cutoff, doomed.len(), MAX_SUMMARY_LEN - prefix.len()).await?;
        // A safety net only: the budget above already fits.
        // The digest lists stored titles, which may predate redaction.
        let summary = truncate(
            &traz_core::redact::sanitize_text(&format!("{prefix}{digest}")),
            MAX_SUMMARY_LEN,
        );

        let backup = self.backup_before_delete("compress").await?.map(|b| b.path);
        let (deleted, _relinked) =
            relink_and_delete(tx, &doomed, OLDER_THAN_CUTOFF, &params).await?;

        let title = format!("Compressed {deleted} events (older than {older_than_days} days)");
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
            "INSERT INTO events (uuid, tool, type, title, summary, branch_name, parent_event_id, \
             is_checkpoint, agent_id, timestamp) \
             VALUES (?1, 'traz', 'epoch', ?2, ?3, NULL, NULL, 0, NULL, ?4)",
            libsql::params![uuid, title, summary, Utc::now().to_rfc3339()],
        )
        .await?;

        Ok(CompressOutcome {
            compressed_events: deleted,
            epoch_event_id: Some(tx.last_insert_rowid()),
            backup,
        })
    }
}

/// The cutoff for "older than `days` days", as SQLite compares it.
fn cutoff(days: u32) -> Result<String> {
    if days > MAX_COMPRESS_DAYS {
        return Err(CompressError::InvalidWindow { days }.into());
    }
    let cutoff: DateTime<Utc> = Utc::now() - Duration::days(i64::from(days));
    Ok(cutoff.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// `summary`, trimmed, if a compress accepts it: not blank and at most
/// [`MAX_COMPRESS_SUMMARY`] bytes. Lets a caller check it before showing a
/// preview.
pub fn check_compress_summary(summary: &str) -> Result<&str> {
    let summary = summary.trim();
    if summary.is_empty() {
        return Err(CompressError::EmptySummary.into());
    }
    if summary.len() > MAX_COMPRESS_SUMMARY {
        return Err(CompressError::SummaryTooLong { len: summary.len() }.into());
    }
    Ok(summary)
}

/// Room kept for the "… and N more" line at the end of a digest.
const MORE_LINE_RESERVE: usize = 128;

/// A list of the events being compressed, oldest first: one line each, as
/// many as fit in `budget` bytes, then how many more there were.
///
/// Dates are UTC (`date()` normalises any stored offset), and line breaks in
/// titles become spaces so each event stays on one line. Rows past the
/// budget are not read.
async fn digest(
    tx: &libsql::Transaction,
    cutoff: &str,
    total: usize,
    budget: usize,
) -> Result<String> {
    let mut rows = tx
        .query(
            &format!(
                "SELECT date(timestamp), type, title, tool, branch_name FROM events \
                 WHERE {OLDER_THAN_CUTOFF} ORDER BY datetime(timestamp), id"
            ),
            [cutoff],
        )
        .await?;
    let one_line = |s: String| -> String {
        s.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect()
    };
    let budget = budget.saturating_sub(MORE_LINE_RESERVE);
    let mut digest = format!("Compressed {total} event(s):");
    let mut listed = 0;
    while let Some(row) = rows.next().await? {
        let date: String = row.get(0)?;
        let event_type = one_line(row.get(1)?);
        let title = one_line(row.get(2)?);
        let tool = one_line(row.get(3)?);
        let place = match row.get::<Option<String>>(4)? {
            Some(branch) => format!("{tool}, {}", one_line(branch)),
            None => tool,
        };
        let line = format!("- {date} [{event_type}] {title} ({place})");
        if digest.len() + 1 + line.len() > budget {
            break;
        }
        digest.push('\n');
        digest.push_str(&line);
        listed += 1;
    }
    if listed < total {
        digest.push_str(&format!(
            "\n… and {} more (the backup taken before compressing has them all)",
            total - listed
        ));
    }
    Ok(digest)
}

/// Cut `text` to at most `max` bytes on a character boundary.
fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(truncate("short", 10), "short");
        let cut = truncate("ééééé", 6);
        assert!(cut.len() <= 6, "{cut}");
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn window_is_bounded() {
        assert!(cutoff(MAX_COMPRESS_DAYS).is_ok());
        let err = cutoff(MAX_COMPRESS_DAYS + 1).unwrap_err();
        assert!(matches!(
            err.downcast_ref(),
            Some(CompressError::InvalidWindow { .. })
        ));
    }

    #[test]
    fn blank_summaries_are_refused() {
        for blank in ["", "   ", "\n\t"] {
            let err = check_compress_summary(blank).unwrap_err();
            assert_eq!(err.downcast_ref(), Some(&CompressError::EmptySummary));
        }
        assert_eq!(check_compress_summary("  work  ").unwrap(), "work");
    }
}
