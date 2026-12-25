use crate::database::Db;
use crate::queries::dag::{relink_and_delete, select_doomed};
use crate::queries::helpers::{
    MAX_FIELD_LEN, MAX_FILES_COUNT, MAX_SUMMARY_LEN, MAX_TAGS_COUNT, validate_field,
};
use anyhow::Result;
use traz_core::Event;

impl Db {
    /// Insert an event and return its auto-generated ID. Its vector for the search by
    /// meaning is made later (see [`Db::add_missing_vectors`]).
    pub async fn insert_event(&self, event: &Event) -> Result<i64> {
        // Secrets and terminal control characters are never stored, from
        // any source (CLI, MCP, hooks, REST, import).
        let mut clean = event.clone();
        traz_core::redact::sanitize_event(&mut clean);
        let event = &clean;

        // Input validation
        validate_field("tool", &event.tool, MAX_FIELD_LEN)?;
        validate_field("event_type", &event.event_type, MAX_FIELD_LEN)?;
        validate_field("title", &event.title, MAX_FIELD_LEN)?;

        if let Some(ref branch) = event.branch_name {
            validate_field("branch_name", branch, MAX_FIELD_LEN)?;
        }
        if let Some(ref agent) = event.agent_id {
            validate_field("agent_id", agent, MAX_FIELD_LEN)?;
        }

        if let Some(ref summary) = event.summary {
            validate_field("summary", summary, MAX_SUMMARY_LEN)?;
        }
        if let Some(ref files) = event.files {
            anyhow::ensure!(
                files.len() <= MAX_FILES_COUNT,
                "Too many files (max {})",
                MAX_FILES_COUNT
            );
            for f in files {
                validate_field("file path", f, MAX_FIELD_LEN)?;
            }
        }

        if let Some(ref tags) = event.tags {
            anyhow::ensure!(
                tags.len() <= MAX_TAGS_COUNT,
                "Too many tags (max {MAX_TAGS_COUNT})"
            );
        }
        // A hook that knows no session records an empty one.
        let labels = event.tags.iter().flatten().map(|tag| ("tag", tag));
        let labels = labels.chain(event.session_id.iter().map(|id| ("session_id", id)));
        for (name, label) in labels.filter(|(_, label)| !label.trim().is_empty()) {
            validate_field(name, label, MAX_FIELD_LEN)?;
        }
        if let Some(ref uuid) = event.supersedes {
            validate_field("supersedes", uuid, MAX_FIELD_LEN)?;
        }

        let files_json = event
            .files
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let metadata_json = event
            .metadata
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let tags_json = event.tags.as_ref().map(serde_json::to_string).transpose()?;

        let _write_guard = self.write_lock.lock().await;
        let tx = self.conn.transaction().await?;

        // Auto-assign parent_event_id to build the DAG
        let mut final_parent_event_id = event.parent_event_id;
        if let Some(pid) = final_parent_event_id {
            // Validate the provided parent event exists
            let stmt = tx.prepare("SELECT 1 FROM events WHERE id = ?1").await?;
            let mut rows = stmt.query(libsql::params![pid]).await?;
            if rows.next().await?.is_none() {
                tx.rollback().await?;
                anyhow::bail!("Provided parent_event_id {} does not exist", pid);
            }
        } else {
            if let Some(branch) = event.branch_name.as_deref() {
                // Try to find the latest event on the same branch
                let stmt = tx
                    .prepare(
                        "SELECT id FROM events WHERE branch_name = ?1 ORDER BY timestamp DESC LIMIT 1",
                    )
                    .await?;
                let mut rows = stmt.query(libsql::params![branch]).await?;

                if let Some(row) = rows.next().await? {
                    final_parent_event_id = row.get::<i64>(0).ok();
                } else if !["main", "master"].contains(&branch)
                    && self.config.main_branch.as_deref() != Some(branch)
                {
                    // Fallback to main branch as ancestor if this is a new branch
                    let stmt_main = tx
                        .prepare(
                            "SELECT id FROM events WHERE branch_name IN (?1, 'main', 'master')
                             ORDER BY branch_name IS ?1 DESC, timestamp DESC LIMIT 1",
                        )
                        .await?;
                    let main_branch = self.config.main_branch.clone();
                    let mut rows_main = stmt_main.query(libsql::params![main_branch]).await?;
                    if let Some(row) = rows_main.next().await? {
                        final_parent_event_id = row.get::<i64>(0).ok();
                    }
                }
            } else {
                // Unbranched event, look for latest unbranched event
                let stmt = tx
                    .prepare(
                        "SELECT id FROM events WHERE branch_name IS NULL ORDER BY timestamp DESC LIMIT 1",
                    )
                    .await?;
                let mut rows = stmt.query(libsql::params![]).await?;
                if let Some(row) = rows.next().await? {
                    final_parent_event_id = row.get::<i64>(0).ok();
                }
            }
        }

        tx.execute(
            "INSERT INTO events (uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, supersedes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            libsql::params![
                event.uuid.clone(),
                event.tool.clone(),
                event.event_type.clone(),
                event.title.clone(),
                event.summary.clone(),
                files_json,
                metadata_json,
                tags_json,
                event.session_id.clone(),
                event.diff.clone(),
                event.branch_name.clone(),
                final_parent_event_id,
                event.is_checkpoint.unwrap_or(false),
                event.agent_id.clone(),
                event.timestamp.to_rfc3339(),
                event.supersedes.clone(),
            ],
        )
        .await?;

        let event_id = tx.last_insert_rowid();
        tx.commit().await?;

        Ok(event_id)
    }

    /// Delete an event by its ID. Returns true if the event existed.
    ///
    /// The database is backed up first, and events whose parent was this one
    /// are re-linked to its parent. Everything happens in one transaction: on
    /// any error nothing changes.
    pub async fn delete_event(&self, id: i64) -> Result<bool> {
        const THIS_EVENT: &str = "id = ?1";
        let _write_guard = self.write_lock.lock().await;
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await?;
        let result = async {
            let params = [libsql::Value::from(id)];
            let doomed = select_doomed(&tx, THIS_EVENT, &params).await?;
            if doomed.is_empty() {
                return Ok(false);
            }
            self.backup_before_delete("delete").await?;
            relink_and_delete(&tx, &doomed, THIS_EVENT, &params).await?;
            Ok(true)
        }
        .await;
        self.finish_delete(tx, result, "delete", None).await
    }

    /// Mark the current state as a checkpoint by inserting a new checkpoint event.
    ///
    /// The checkpoint is recorded as written by `owner`, so later operations
    /// (such as rolling back to it) can tell whose checkpoint it is. `branch`
    /// is `None` outside a git branch, matching how other events are stored.
    pub async fn mark_checkpoint(
        &self,
        branch: Option<&str>,
        message: Option<String>,
        owner: &traz_core::EventOwner,
    ) -> Result<i64> {
        let message = message
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| "Memory Checkpoint".to_string());

        // Short single-line messages become the title. Longer checkpoint summaries
        // (which agents are encouraged to write) keep a truncated first line as the
        // title and store the full text in `summary`, instead of failing title validation.
        let (title, summary) = if message.len() <= MAX_FIELD_LEN && !message.contains('\n') {
            (message, None)
        } else {
            let first_line = message.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            let mut title: String = first_line.trim().chars().take(120).collect();
            if title.len() < first_line.trim().len() {
                title.push('…');
            }
            if title.is_empty() {
                title = "Memory Checkpoint".to_string();
            }
            (title, Some(message))
        };

        let mut event = traz_core::Event::new(
            owner.tool.clone(),
            "checkpoint".into(),
            title,
            summary,
            None,
            None,
        )
        .with_branch(branch.map(str::to_owned));
        event.agent_id = owner.agent_id.clone();
        event.is_checkpoint = Some(true);

        self.insert_event(&event).await
    }
}
