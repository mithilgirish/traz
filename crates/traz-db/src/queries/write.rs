use crate::database::Db;
use crate::queries::dag::{relink_and_delete, select_doomed};
use crate::queries::helpers::{MAX_FIELD_LEN, MAX_FILES_COUNT, MAX_SUMMARY_LEN, validate_field};
use anyhow::Result;
use traz_core::Event;

impl Db {
    /// Insert an event and return its auto-generated ID.
    pub async fn insert_event(&self, event: &Event) -> Result<i64> {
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

        let embedding_bytes = if self.config.embeddings_enabled {
            let text = format!(
                "{} {}",
                event.title,
                event.summary.as_deref().unwrap_or_default()
            );
            match tokio::task::spawn_blocking(move || traz_embeddings::embed_text(&text))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("Task failed: {}", e)))
            {
                Ok(vec) => {
                    let bytes: Vec<u8> = vec.iter().flat_map(|f| f.to_le_bytes()).collect();
                    Some(bytes)
                }
                Err(e) => {
                    if !traz_embeddings::is_embedding_model_downloaded() {
                        eprintln!(
                            "Warning: Embedding model is not downloaded. Run `traz init --with-embeddings` to generate semantic vectors."
                        );
                    } else {
                        eprintln!(
                            "Warning: Failed to generate event embedding: {}. Run `traz init --with-embeddings` to re-download if corrupted.",
                            e
                        );
                    }
                    None
                }
            }
        } else {
            None
        };

        let _write_guard = self.write_lock.lock().await;
        let tx = self.conn.transaction().await?;

        // Auto-assign parent_event_id to build the DAG
        let mut final_parent_event_id = event.parent_event_id;
        if let Some(pid) = final_parent_event_id {
            // Validate the provided parent event exists
            let mut stmt = tx.prepare("SELECT 1 FROM events WHERE id = ?1").await?;
            let mut rows = stmt.query(libsql::params![pid]).await?;
            if rows.next().await?.is_none() {
                tx.rollback().await?;
                anyhow::bail!("Provided parent_event_id {} does not exist", pid);
            }
        } else {
            if let Some(branch) = event.branch_name.as_deref() {
                // Try to find the latest event on the same branch
                let mut stmt = tx
                    .prepare(
                        "SELECT id FROM events WHERE branch_name = ?1 ORDER BY timestamp DESC LIMIT 1",
                    )
                    .await?;
                let mut rows = stmt.query(libsql::params![branch]).await?;

                if let Some(row) = rows.next().await? {
                    final_parent_event_id = row.get::<i64>(0).ok();
                } else if branch != "main" && branch != "master" {
                    // Fallback to main branch as ancestor if this is a new branch
                    let mut stmt_main = tx.prepare("SELECT id FROM events WHERE branch_name IN ('main', 'master') ORDER BY timestamp DESC LIMIT 1").await?;
                    let mut rows_main = stmt_main.query(libsql::params![]).await?;
                    if let Some(row) = rows_main.next().await? {
                        final_parent_event_id = row.get::<i64>(0).ok();
                    }
                }
            } else {
                // Unbranched event, look for latest unbranched event
                let mut stmt = tx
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
            "INSERT INTO events (uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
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
            ],
        )
        .await?;

        let event_id = tx.last_insert_rowid();
        tx.commit().await?;

        if let Some(bytes) = embedding_bytes {
            let model_version = "all-MiniLM-L6-v2";
            let created_at = chrono::Utc::now().to_rfc3339();
            if let Err(e) = self
                .conn
                .execute(
                    "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                    libsql::params![event_id, bytes, model_version, created_at],
                )
                .await
            {
                eprintln!("Warning: Failed to insert event embedding: {}", e);
            }
        }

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

    /// Compress older events into a single "epoch" event to save context.
    /// Returns a tuple of (number of events compressed, new epoch event ID).
    ///
    /// The database is backed up first when anything will be compressed.
    /// Everything happens in one transaction: on any error nothing changes.
    pub async fn compress_events(
        &self,
        older_than_days: u32,
        summary: String,
    ) -> Result<(usize, i64)> {
        let _write_guard = self.write_lock.lock().await;
        // IMMEDIATE so no other process can commit between the backup and
        // the delete.
        let tx = self
            .conn
            .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
            .await?;
        let result = self.compress_in_tx(&tx, older_than_days, summary).await;
        self.finish_delete(tx, result, "compress", None).await
    }

    async fn compress_in_tx(
        &self,
        tx: &libsql::Transaction,
        older_than_days: u32,
        summary: String,
    ) -> Result<(usize, i64)> {
        // 1. Find how many events we are compressing.
        let count = {
            let mut rows = tx.query(
                "SELECT COUNT(*) FROM events WHERE datetime(timestamp) < datetime('now', '-' || ?1 || ' days') AND type != 'epoch'",
                libsql::params![older_than_days],
            ).await?;
            if let Some(row) = rows.next().await? {
                row.get::<i64>(0)?
            } else {
                0
            }
        };

        if count == 0 {
            return Ok((0, 0)); // Nothing to compress
        }
        self.backup_before_delete("compress").await?;

        // 2. Delete the old events.
        tx.execute(
            "DELETE FROM events WHERE datetime(timestamp) < datetime('now', '-' || ?1 || ' days') AND type != 'epoch'",
            libsql::params![older_than_days]
        ).await?;

        // 3. Insert the epoch event.
        let now = chrono::Utc::now();
        let title = format!(
            "Compressed {} events (older than {} days)",
            count, older_than_days
        );

        // We use traz_core::Event just to generate a valid UUID without adding a direct dependency
        let dummy = traz_core::Event::new(
            "traz".into(),
            "epoch".into(),
            title.clone(),
            None,
            None,
            None,
        );
        let uuid = dummy.uuid;

        tx.execute(
            "INSERT INTO events (uuid, tool, type, title, summary, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp) 
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            libsql::params![uuid, "traz", "epoch", title, summary, None::<String>, None::<i64>, false, None::<String>, now.to_rfc3339()],
        )
        .await?;

        let epoch_id = {
            let mut rows = tx.query("SELECT last_insert_rowid()", ()).await?;
            if let Some(row) = rows.next().await? {
                row.get::<i64>(0)?
            } else {
                0
            }
        };

        Ok((count as usize, epoch_id))
    }

    pub async fn backfill_missing_embeddings(&self) -> Result<usize> {
        if !self.config.embeddings_enabled {
            anyhow::bail!("Embeddings are not enabled in the configuration");
        }

        let mut missing_ids = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id FROM events 
                 WHERE id NOT IN (SELECT event_id FROM event_embeddings)",
                )
                .await?;
            let mut rows = stmt.query(()).await?;
            while let Some(row) = rows.next().await? {
                let id: i64 = row.get(0)?;
                missing_ids.push(id);
            }
        }

        let mut count = 0;
        let model_version = "all-MiniLM-L6-v2";
        let chunk_size = 100;

        for chunk in missing_ids.chunks(chunk_size) {
            let placeholders = chunk.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let sql = format!(
                "SELECT id, title, summary FROM events WHERE id IN ({})",
                placeholders
            );

            let mut batch = Vec::new();
            {
                let mut stmt = self.conn.prepare(&sql).await?;
                let params: Vec<libsql::Value> =
                    chunk.iter().map(|&id| libsql::Value::from(id)).collect();
                let mut rows = stmt.query(params).await?;
                while let Some(row) = rows.next().await? {
                    let id: i64 = row.get(0)?;
                    let title: String = row.get(1)?;
                    let summary: Option<String> = row.get(2)?;
                    batch.push((id, title, summary));
                }
            }

            let mut embeddings_batch = Vec::new();
            for (id, title, summary) in batch {
                let text = format!("{} {}", title, summary.as_deref().unwrap_or_default());
                match tokio::task::spawn_blocking(move || traz_embeddings::embed_text(&text))
                    .await
                    .unwrap_or_else(|e| Err(anyhow::anyhow!("Task failed: {}", e)))
                {
                    Ok(vec) => {
                        let bytes: Vec<u8> = vec.iter().flat_map(|f| f.to_le_bytes()).collect();
                        embeddings_batch.push((id, bytes));
                    }
                    Err(e) => {
                        eprintln!(
                            "Warning: Failed to generate event embedding for id {}: {}",
                            id, e
                        );
                    }
                }
            }

            if !embeddings_batch.is_empty() {
                let _write_guard = self.write_lock.lock().await;
                let tx = self.conn.transaction().await?;
                let created_at = chrono::Utc::now().to_rfc3339();
                for (id, bytes) in embeddings_batch {
                    if let Err(e) = tx.execute(
                        "INSERT INTO event_embeddings (event_id, vector, model_version, created_at) VALUES (?1, ?2, ?3, ?4)",
                        libsql::params![id, bytes, model_version, created_at.clone()],
                    ).await {
                        eprintln!("Warning: Failed to insert event embedding for id {}: {}", id, e);
                    } else {
                        count += 1;
                    }
                }
                tx.commit().await?;
            }
        }

        Ok(count)
    }
}
