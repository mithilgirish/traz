use crate::database::Db;
use crate::queries::helpers::{MAX_RESULTS, collect_events, read_time, row_to_event};
use anyhow::Result;
use chrono::{DateTime, Utc};
use traz_core::Event;

#[derive(Default, Debug, Clone)]
pub struct SearchFilters<'a> {
    /// Events from any of these tools. Empty means every tool.
    pub tools: Vec<&'a str>,
    /// Events of any of these subagents, by `agent_id`. Empty means every event,
    /// also those of a tool's main agent, which have none.
    pub agents: Vec<&'a str>,
    /// Events of any of these types. Empty means every type.
    pub event_types: Vec<&'a str>,
    pub tag: Option<&'a str>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub branch_names: Option<Vec<&'a str>>,
}

impl<'a> SearchFilters<'a> {
    /// The events that `tool` wrote, or only its subagent `agent_id`. A blank
    /// name counts as not given.
    pub fn written_by(tool: Option<&'a str>, agent_id: Option<&'a str>) -> Self {
        let given = |name: &&str| !name.trim().is_empty();
        Self {
            tools: tool.into_iter().filter(given).collect(),
            agents: agent_id.into_iter().filter(given).collect(),
            ..Default::default()
        }
    }

    /// Whose events pass, as `claude-code/planner`, `claude-code` or
    /// `agent planner`. `None` if everyone's do.
    pub fn whose(&self) -> Option<String> {
        let [tools, agents] = [&self.tools, &self.agents].map(|names| {
            let names = names.iter().map(|name| traz_core::note::one_line(name));
            let mut names: Vec<String> = names.collect();
            names.dedup();
            names.join(" or ")
        });
        match (tools.is_empty(), agents.is_empty()) {
            (true, true) => None,
            (true, false) => Some(format!("agent {agents}")),
            (false, true) => Some(tools),
            (false, false) => Some(format!("{tools}/{agents}")),
        }
    }
}

/// What it takes to count an event, which is much less than the whole of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Headline {
    pub id: i64,
    pub tool: String,
    pub event_type: String,
    /// As it was stored. To show it, read the event, which hides what older
    /// versions did not.
    pub title: String,
    pub timestamp: DateTime<Utc>,
}

/// What [`Db::search`] found.
#[derive(Debug)]
pub struct Found {
    /// The best match first, each with its score.
    pub events: Vec<(Event, f32)>,
    /// Why it only looked for the words although the search by meaning is on, and
    /// what to do about it.
    pub trouble: Option<String>,
}

/// Minimum cosine similarity required for a semantic match to be included in
/// hybrid search results. Values below this are considered noise for the
/// AllMiniLML6V2 model (384-dim). Tune if switching embedding models.
const SEMANTIC_MIN_SIMILARITY: f32 = 0.35;

impl Db {
    /// Get a single event by its ID.
    pub async fn get_event(&self, id: i64) -> Result<Option<Event>> {
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events WHERE id = ?1",
        ).await?;
        let mut rows = stmt.query(libsql::params![id]).await?;
        if let Some(row) = rows.next().await? {
            Ok(Some(row_to_event(&row)?))
        } else {
            Ok(None)
        }
    }

    /// The newest `max` of the events `ids` (ascending, as a preview gives
    /// them), newest first, for showing what an operation would delete. The
    /// second value counts the others and gives their ID range, for example
    /// "… and 37 more (#101 to #137)".
    ///
    /// Events deleted since the preview are left out.
    pub async fn newest_of(&self, ids: &[i64], max: usize) -> Result<(Vec<Event>, Option<String>)> {
        let (others, newest) = ids.split_at(ids.len().saturating_sub(max));
        let mut events = Vec::with_capacity(newest.len());
        for &id in newest.iter().rev() {
            events.extend(self.get_event(id).await?);
        }
        let more = match others {
            [] => None,
            [only] => Some(format!("… and 1 more (#{only})")),
            [first, .., last] => Some(format!("… and {} more (#{first} to #{last})", others.len())),
        };
        Ok((events, more))
    }

    /// The events with these IDs, newest first.
    pub async fn events_with(&self, ids: &[i64]) -> Result<Vec<Event>> {
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events WHERE id IN (SELECT value FROM json_each(?1))
             ORDER BY timestamp DESC, id DESC",
        ).await?;
        let rows = stmt.query([serde_json::to_string(ids)?]).await?;
        collect_events(rows).await
    }

    /// Every event as a [`Headline`], oldest first.
    pub async fn headlines(&self) -> Result<Vec<Headline>> {
        let sql = "SELECT id, tool, type, title, timestamp FROM events ORDER BY timestamp, id";
        let mut rows = self.conn.query(sql, ()).await?;
        let mut headlines = Vec::new();
        while let Some(row) = rows.next().await? {
            headlines.push(Headline {
                id: row.get(0)?,
                tool: row.get(1)?,
                event_type: row.get(2)?,
                title: row.get(3)?,
                timestamp: read_time(&row.get::<String>(4)?),
            });
        }
        Ok(headlines)
    }

    /// Return the `limit` most recent events, newest first.
    pub async fn get_recent_events(&self, limit: u32) -> Result<Vec<Event>> {
        let limit = limit.min(MAX_RESULTS);
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events ORDER BY timestamp DESC LIMIT ?1",
        ).await?;
        let rows = stmt.query(libsql::params![limit]).await?;
        collect_events(rows).await
    }

    /// The `limit` most recent events, newest first, for browsing the whole
    /// timeline: unlike [`Db::get_recent_events`] there is no cap, and events
    /// with the same timestamp come in a fixed order (newest ID first), so
    /// loading a longer list keeps the shorter one as its start.
    pub async fn get_latest_events(&self, limit: u32) -> Result<Vec<Event>> {
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events ORDER BY timestamp DESC, id DESC LIMIT ?1",
        ).await?;
        let rows = stmt.query(libsql::params![limit]).await?;
        collect_events(rows).await
    }

    /// The latest checkpoint on one of these branches, or on any if `branches` is
    /// `None`, and how many events are newer.
    ///
    /// Not those of subagents: they say where a part of the work stopped, and
    /// only their own rollbacks need them.
    pub async fn latest_checkpoint(
        &self,
        branches: Option<&[String]>,
    ) -> Result<Option<(Event, u64)>> {
        let branches = branches.map(serde_json::to_string).transpose()?;
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events
             WHERE COALESCE(is_checkpoint, 0) <> 0 AND TRIM(COALESCE(agent_id, '')) = ''
               AND (?1 IS NULL OR branch_name IN (SELECT value FROM json_each(?1)))
             ORDER BY timestamp DESC, id DESC LIMIT 1",
        ).await?;
        let rows = stmt.query(libsql::params![branches]).await?;
        let Some(checkpoint) = collect_events(rows).await?.pop() else {
            return Ok(None);
        };
        let newer = self.count_newer(checkpoint.id, None).await?;
        Ok(Some((checkpoint, newer)))
    }

    /// The `limit` latest events that say what was done, newest first, and how
    /// many commits are newer than all of them.
    ///
    /// Checkpoints are left out, and so is what the git hooks record: `git log`
    /// shows it, and it would hide the rest. If nobody has saved anything else,
    /// these are the commits.
    pub async fn latest_work(&self, limit: u32) -> Result<(Vec<Event>, u64)> {
        /// Most turns of Claude Code among them, as long as there is something
        /// else. It saves one for each prompt, and few of them matter later.
        const TURNS: usize = 2;
        let saved = "COALESCE(is_checkpoint, 0) = 0
                     AND type NOT IN ('commit', 'branch_switch', 'pre_push', 'task')";
        let turns = "COALESCE(is_checkpoint, 0) = 0 AND type = 'task'";
        let mut work = self.latest_where(saved, limit).await?;
        let turns = self.latest_where(turns, limit).await?;
        let room = (limit as usize).saturating_sub(work.len());
        work.extend(turns.into_iter().take(room.max(TURNS)));
        work.sort_by_key(|event| std::cmp::Reverse((event.timestamp, event.id)));
        work.truncate(limit as usize);
        let Some(newest) = work.first() else {
            return Ok((self.latest_where("type = 'commit'", limit).await?, 0));
        };
        let commits = self.count_newer(newest.id, Some("commit")).await?;
        Ok((work, commits))
    }

    /// The `limit` latest events for which `predicate` holds, newest first. It
    /// must be constant SQL.
    async fn latest_where(&self, predicate: &str, limit: u32) -> Result<Vec<Event>> {
        let sql = format!(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events WHERE {predicate} ORDER BY timestamp DESC, id DESC LIMIT ?1"
        );
        let stmt = self.conn.prepare(&sql).await?;
        let rows = stmt.query(libsql::params![limit]).await?;
        collect_events(rows).await
    }

    /// How many events are newer than the event `id`: all, or those of a type.
    async fn count_newer(&self, id: Option<i64>, event_type: Option<&str>) -> Result<u64> {
        let mut rows = self
            .conn
            .query(
                "SELECT COUNT(*) FROM events
                 WHERE (timestamp, id) > (SELECT timestamp, id FROM events WHERE id = ?1)
                   AND (?2 IS NULL OR type = ?2)",
                libsql::params![id, event_type],
            )
            .await?;
        let count = match rows.next().await? {
            Some(row) => row.get::<i64>(0)?,
            None => 0,
        };
        Ok(count.max(0) as u64)
    }

    /// The event that recorded the commit with full hash `full_hash`, if
    /// any: one whose metadata has that `commit`, or an older `commit`
    /// event that stored only a short hash of it (any length, since git
    /// lengthens short hashes as a repository grows).
    pub async fn find_commit_event(&self, full_hash: &str) -> Result<Option<i64>> {
        if full_hash.is_empty() {
            return Ok(None);
        }
        let mut rows = self
            .conn
            .query(
                "SELECT id FROM events
                 WHERE json_valid(metadata) AND (
                     json_extract(metadata, '$.commit') = ?1
                     OR (type = 'commit'
                         AND length(json_extract(metadata, '$.commit_hash')) >= 7
                         AND substr(?1, 1, length(json_extract(metadata, '$.commit_hash')))
                             = json_extract(metadata, '$.commit_hash'))
                 )
                 LIMIT 1",
                libsql::params![full_hash],
            )
            .await?;
        Ok(match rows.next().await? {
            Some(row) => Some(row.get::<i64>(0)?),
            None => None,
        })
    }

    /// The hashes of the commits that were recorded last, the newest first.
    /// Those in events of old versions are short.
    pub async fn recorded_commits(&self, limit: u32) -> Result<Vec<String>> {
        let mut rows = self
            .conn
            .query(
                "SELECT hash FROM (
                     SELECT id, CASE WHEN json_valid(metadata) THEN
                         COALESCE(json_extract(metadata, '$.commit'),
                                  json_extract(metadata, '$.commit_hash')) END AS hash
                     FROM events WHERE type = 'commit')
                 WHERE typeof(hash) = 'text' AND length(hash) >= 7
                 ORDER BY id DESC LIMIT ?1",
                libsql::params![limit],
            )
            .await?;
        let mut commits = Vec::new();
        while let Some(row) = rows.next().await? {
            commits.push(row.get(0)?);
        }
        Ok(commits)
    }

    /// A number that changes whenever another connection or process commits
    /// to this database (SQLite's `PRAGMA data_version`). It does not change
    /// for this connection's own writes. Lets a viewer notice new events
    /// without re-reading them.
    pub async fn data_version(&self) -> Result<i64> {
        let mut rows = self.conn.query("PRAGMA data_version", ()).await?;
        match rows.next().await? {
            Some(row) => Ok(row.get::<i64>(0)?),
            None => anyhow::bail!("PRAGMA data_version returned no row"),
        }
    }

    /// Return the `limit` most recent events for a specific branch, newest first.
    pub async fn get_recent_events_for_branch(
        &self,
        limit: u32,
        branch_name: &str,
    ) -> Result<Vec<Event>> {
        let limit = limit.min(MAX_RESULTS);
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events 
             WHERE branch_name = ?1
             ORDER BY timestamp DESC LIMIT ?2",
        ).await?;
        let rows = stmt.query(libsql::params![branch_name, limit]).await?;
        collect_events(rows).await
    }

    /// Full-text search using FTS5 virtual table and relevance ranking, with fallback to standard query if search query is empty.
    pub async fn search_events(
        &self,
        query: &str,
        filters: &SearchFilters<'_>,
        limit: u32,
    ) -> Result<Vec<Event>> {
        let limit = limit.min(MAX_RESULTS);
        let fts_query = sanitize_fts5_query(query);

        let mut sql;
        let mut params: Vec<libsql::Value> = Vec::new();
        let mut param_idx = 1;

        if !fts_query.is_empty() {
            sql = String::from(
                "SELECT e.id, e.uuid, e.tool, e.type, e.title, e.summary, e.files, e.metadata, e.tags, e.session_id, e.diff, e.branch_name, e.parent_event_id, e.is_checkpoint, e.agent_id, e.timestamp, e.created_at, e.supersedes
                 FROM events e
                 JOIN events_fts ON e.id = events_fts.rowid
                 WHERE events_fts MATCH ?1"
            );
            params.push(libsql::Value::from(fts_query));
            param_idx += 1;

            append_filter_predicates(&mut sql, &mut params, &mut param_idx, filters, "e");

            sql.push_str(&format!(
                " ORDER BY events_fts.rank ASC, e.timestamp DESC LIMIT ?{}",
                param_idx
            ));
            params.push(libsql::Value::from(limit));
        } else {
            sql = String::from(
                "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
                 FROM events
                 WHERE 1=1"
            );

            append_filter_predicates(&mut sql, &mut params, &mut param_idx, filters, "");

            sql.push_str(&format!(" ORDER BY timestamp DESC LIMIT ?{}", param_idx));
            params.push(libsql::Value::from(limit));
        }

        let stmt = self.conn.prepare(&sql).await?;
        let rows = stmt.query(params).await?;
        collect_events(rows).await
    }

    /// The `limit` most recent events that pass `filters`, newest first.
    pub async fn get_filtered_events(
        &self,
        limit: u32,
        filters: &SearchFilters<'_>,
    ) -> Result<Vec<Event>> {
        self.search_events("", filters, limit).await
    }

    /// Return events ordered chronologically (oldest first).
    pub async fn get_timeline(&self, limit: u32) -> Result<Vec<Event>> {
        let limit = limit.min(MAX_RESULTS);
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events ORDER BY timestamp ASC LIMIT ?1",
        ).await?;
        let rows = stmt.query(libsql::params![limit]).await?;
        collect_events(rows).await
    }

    /// Return every event, oldest first, with no result cap. Used by `traz export`
    /// so backups are never silently truncated at `MAX_RESULTS`.
    pub async fn get_all_events(&self) -> Result<Vec<Event>> {
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events ORDER BY timestamp ASC, id ASC",
        ).await?;
        let rows = stmt.query(()).await?;
        collect_events(rows).await
    }

    /// Get a single event by its UUID.
    pub async fn get_event_by_uuid(&self, uuid: &str) -> Result<Option<Event>> {
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events WHERE uuid = ?1",
        ).await?;
        let mut rows = stmt.query(libsql::params![uuid]).await?;
        if let Some(row) = rows.next().await? {
            Ok(Some(row_to_event(&row)?))
        } else {
            Ok(None)
        }
    }

    /// The event `id`, for a new one that replaces it.
    pub async fn event_to_supersede(&self, id: i64) -> Result<Event> {
        match self.get_event(id).await? {
            Some(event) if !event.uuid.is_empty() => Ok(event),
            _ => anyhow::bail!("Event #{id} not found, so no event can supersede it."),
        }
    }

    /// The event that `event` replaces, and those that replace `event`, oldest
    /// first. The first is `None` as well if that event was deleted.
    pub async fn superseded(&self, event: &Event) -> Result<(Option<Event>, Vec<Event>)> {
        let older = match &event.supersedes {
            Some(uuid) => self.get_event_by_uuid(uuid).await?,
            None => None,
        };
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events WHERE supersedes = ?1 ORDER BY id",
        ).await?;
        let rows = stmt.query([event.uuid.as_str()]).await?;
        Ok((older, collect_events(rows).await?))
    }

    /// Get events for a specific session.
    pub async fn get_session_events(&self, session_id: &str, limit: u32) -> Result<Vec<Event>> {
        let limit = limit.min(MAX_RESULTS);
        let stmt = self.conn.prepare(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes
             FROM events WHERE session_id = ?1 ORDER BY timestamp DESC LIMIT ?2",
        ).await?;
        let rows = stmt.query(libsql::params![session_id, limit]).await?;
        collect_events(rows).await
    }

    /// Retrieve all unique branch names that are ancestors of the latest event on the given branch,
    /// by recursively traversing the `parent_event_id` DAG.
    pub async fn get_ancestor_branches(&self, branch_name: &str) -> Result<Vec<String>> {
        let sql = r#"
            WITH RECURSIVE
              anchor(id, parent_id, branch_name) AS (
                SELECT id, parent_event_id, branch_name
                FROM events
                WHERE id = (
                  SELECT id FROM events WHERE branch_name = ?1
                  ORDER BY timestamp DESC LIMIT 1
                )
              ),
              ancestor_events(id, parent_id, branch_name) AS (
                SELECT id, parent_id, branch_name FROM anchor
                UNION ALL
                SELECT e.id, e.parent_event_id, e.branch_name
                FROM events e
                JOIN ancestor_events a ON e.id = a.parent_id
              )
            SELECT DISTINCT branch_name FROM ancestor_events WHERE branch_name IS NOT NULL;
        "#;

        let stmt = self.conn.prepare(sql).await?;
        let mut rows = stmt.query(libsql::params![branch_name]).await?;
        let mut branches = Vec::new();

        while let Some(row) = rows.next().await? {
            let b: String = row.get(0)?;
            branches.push(b);
        }

        // Include the main branch as a fallback only when it actually has events,
        // preventing phantom branch entries in queries on repos that don't use it.
        // `main` and `master` start from no other: where they hold the releases, what
        // is on `develop` is not on them yet.
        let own = self.config.main_branch.clone();
        let own = own.filter(|_| !["main", "master"].contains(&branch_name));
        let mut check = self
            .conn
            .query(
                "SELECT DISTINCT branch_name FROM events WHERE branch_name IN (?1, 'main', 'master')",
                libsql::params![own],
            )
            .await?;

        while let Some(row) = check.next().await? {
            let b: String = row.get(0)?;
            if !branches.contains(&b) {
                branches.push(b);
            }
        }

        Ok(branches)
    }

    /// Generate a structured context summary for AI agents.
    pub async fn get_context_summary(&self, query: Option<&str>, limit: u32) -> Result<String> {
        // Backward-compatible wrapper: markdown format, unlimited budget, no dedup.
        self.get_context_optimized(
            query,
            limit,
            traz_core::OutputFormat::Markdown,
            None,
            false,
            &SearchFilters::default(),
        )
        .await
    }

    /// Generate a token-optimized context summary for AI agents.
    ///
    /// Supports:
    /// - `format`: Markdown (human-readable) or Dense (AI-optimized, ~50-70% fewer tokens)
    /// - `max_tokens`: Optional token budget — output is truncated to fit
    /// - `deduplicate`: Merge near-duplicate events to save tokens
    /// - `filters`: Only these events. If they are of one tool or agent, the
    ///   summary says so, and leaves out the statistics of all tools.
    pub async fn get_context_optimized(
        &self,
        query: Option<&str>,
        limit: u32,
        format: traz_core::OutputFormat,
        max_tokens: Option<usize>,
        deduplicate: bool,
        filters: &SearchFilters<'_>,
    ) -> Result<String> {
        let total = self.count_events().await?;
        let whose = filters.whose();
        let is_of_one = whose.is_some();
        let stats = match whose {
            Some(_) => Vec::new(),
            None => self.get_stats().await?,
        };

        let mut budget = match max_tokens {
            Some(n) => traz_core::TokenBudget::new(n),
            None => traz_core::TokenBudget::unlimited(),
        };

        let mut ctx = String::new();

        // ── Header ──────────────────────────────────────────────
        let header = match format {
            traz_core::OutputFormat::Markdown => {
                let whose = whose.map_or(String::new(), |whose| format!("**Only:** {whose}\n"));
                format!(
                    "# traz — Engineering Context Summary\n\n**Total events:** {total}\n{whose}\n"
                )
            }
            traz_core::OutputFormat::Dense | traz_core::OutputFormat::Toon => {
                let whose = whose.map_or(String::new(), |whose| format!("only|{whose}\n"));
                format!("traz|events:{total}\n{whose}")
            }
        };
        if budget.would_fit(&header) {
            budget.consume(&header);
            ctx.push_str(&header);
        }

        // ── Tool stats ──────────────────────────────────────────
        if !stats.is_empty() {
            let stats_block = match format {
                traz_core::OutputFormat::Markdown => {
                    let mut s = String::from("## Tools Used\n");
                    for (tool, count) in &stats {
                        s.push_str(&format!("- **{}**: {} events\n", tool, count));
                    }
                    s.push('\n');
                    s
                }
                traz_core::OutputFormat::Dense | traz_core::OutputFormat::Toon => {
                    let tools: Vec<String> = stats
                        .iter()
                        .map(|(tool, count)| format!("{tool}:{count}"))
                        .collect();
                    format!("tools|{}\n", tools.join(","))
                }
            };
            if budget.would_fit(&stats_block) {
                budget.consume(&stats_block);
                ctx.push_str(&stats_block);
            }
        }

        // ── Fetch events ────────────────────────────────────────
        let is_rag = query.is_some();
        let events = if let Some(q) = query {
            let search_results = self.hybrid_search(q, filters, limit).await?;
            search_results.into_iter().map(|(e, _)| e).collect()
        } else {
            self.get_filtered_events(limit, filters).await?
        };

        // ── Build context with optimizations ────────────────────
        let section_header = if is_rag {
            Some(format!(
                "## Relevant Context (RAG, {} results)",
                events.len()
            ))
        } else {
            Some(format!("## Recent Activity (last {})", events.len()))
        };

        let is_empty = events.is_empty();
        let optimized = traz_core::build_optimized_context(
            events,
            format,
            &mut budget,
            deduplicate,
            section_header.as_deref(),
        );

        ctx.push_str(&optimized);
        if is_empty && is_of_one && filters.branch_names.is_some() {
            // They can have worked in another worktree.
            let hint = "Events on other branches are not shown here.\n";
            if budget.would_fit(hint) {
                budget.consume(hint);
                ctx.push_str(hint);
            }
        }

        // ── Budget usage footer (dense/toon only) ────────────────
        if matches!(
            format,
            traz_core::OutputFormat::Dense | traz_core::OutputFormat::Toon
        ) && !budget.is_unlimited()
        {
            let footer = format!(
                "---budget|used:{}|max:{}\n",
                budget.max_tokens - budget.remaining(),
                budget.max_tokens
            );
            ctx.push_str(&footer);
        }

        Ok(ctx)
    }

    /// Optimized semantic search using one-pass join scanning and f32 cosine similarities.
    pub async fn semantic_search(
        &self,
        query: &str,
        filters: &SearchFilters<'_>,
        limit: usize,
    ) -> Result<Vec<(Event, f32)>> {
        // TODO v0.2: use sqlite-vec extension for ANN search

        let text = query.to_string();
        let query_vec =
            match tokio::task::spawn_blocking(move || traz_embeddings::embed_text(&text))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("Task failed: {}", e)))
            {
                Ok(vec) => vec,
                Err(e) => anyhow::bail!(traz_embeddings::explain(&e)),
            };

        let mut top_matches = Vec::new();
        {
            let mut sql = String::from(
                "SELECT ee.event_id, ee.vector \
                 FROM event_embeddings ee \
                 INNER JOIN events e ON e.id = ee.event_id \
                 WHERE 1=1",
            );
            let mut params: Vec<libsql::Value> = Vec::new();
            let mut param_idx = 1usize;

            append_filter_predicates(&mut sql, &mut params, &mut param_idx, filters, "e");

            let stmt = self.conn.prepare(&sql).await?;
            let mut rows = stmt.query(libsql::params_from_iter(params)).await?;

            while let Some(row) = rows.next().await? {
                let event_id: i64 = row.get(0)?;
                let vector_bytes: Vec<u8> = row.get(1)?;
                if !vector_bytes.len().is_multiple_of(4) {
                    tracing::warn!(
                        "Malformed vector blob for event_id {}: length {} is not a multiple of 4 bytes",
                        event_id,
                        vector_bytes.len()
                    );
                }

                let event_vec: Vec<f32> = vector_bytes
                    .chunks(4)
                    .filter(|c| c.len() == 4)
                    .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                    .collect();

                let similarity = traz_embeddings::cosine_similarity(&query_vec, &event_vec);
                let similarity = similarity.clamp(0.0, 1.0);
                top_matches.push((event_id, similarity));
            }
        }

        // Sort by similarity descending
        top_matches.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        // Take top `limit`
        top_matches.truncate(limit);

        if top_matches.is_empty() {
            return Ok(Vec::new());
        }

        let ids: Vec<String> = top_matches.iter().map(|(id, _)| id.to_string()).collect();
        let placeholders = ids.join(",");
        let sql = format!(
            "SELECT id, uuid, tool, type, title, summary, files, metadata, tags, session_id, diff, branch_name, parent_event_id, is_checkpoint, agent_id, timestamp, created_at, supersedes 
             FROM events WHERE id IN ({})",
            placeholders
        );

        let stmt = self.conn.prepare(&sql).await?;
        let mut rows = stmt.query(()).await?;
        let mut events_map = std::collections::HashMap::new();

        while let Some(row) = rows.next().await? {
            let event = row_to_event(&row)?;
            events_map.insert(event.id, event);
        }

        let mut results = Vec::new();
        for (id, similarity) in top_matches {
            if let Some(event) = events_map.remove(&Some(id)) {
                results.push((event, similarity));
            }
        }

        Ok(results)
    }

    /// What [`Self::search`] finds. If the model does not work, only the log says so.
    pub async fn hybrid_search(
        &self,
        query: &str,
        filters: &SearchFilters<'_>,
        limit: u32,
    ) -> Result<Vec<(Event, f32)>> {
        let found = self.search(query, filters, limit).await?;
        if let Some(trouble) = found.trouble {
            tracing::warn!("The search only looked for the words. {trouble}");
        }
        Ok(found.events)
    }

    /// Combines keyword search and semantic search using Reciprocal Rank Fusion (RRF).
    pub async fn search(
        &self,
        query: &str,
        filters: &SearchFilters<'_>,
        limit: u32,
    ) -> Result<Found> {
        let mut trouble = None;
        let mut results = std::collections::HashMap::new();
        let rrf_k = 60.0;
        let fetch_limit = (limit * 3).max(100);

        // 1. Keyword search (Sparse)
        let keyword_events = self.search_events(query, filters, fetch_limit).await?;
        for (rank, event) in (1..).zip(keyword_events) {
            let rrf_score = 1.0 / (rrf_k + rank as f32);
            results.insert(event.id, (event, rrf_score));
        }

        // 2. Semantic search (Dense)
        if self.config.embeddings_enabled {
            let sem_events = self
                .semantic_search(query, filters, fetch_limit as usize)
                .await
                .unwrap_or_else(|e| {
                    trouble = Some(format!("{e:#}"));
                    Vec::new()
                });
            let mut sem_rank = 1;
            for (event, similarity) in sem_events {
                if similarity < SEMANTIC_MIN_SIMILARITY {
                    continue;
                }

                let rrf_score = 1.0 / (rrf_k + sem_rank as f32);
                match results.entry(event.id) {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        e.get_mut().1 += rrf_score;
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert((event, rrf_score));
                    }
                }
                sem_rank += 1;
            }
        }

        let mut all_results: Vec<(Event, f32)> = results.into_values().collect();

        // Sort by blended RRF score descending, then timestamp descending
        all_results.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.0.timestamp.cmp(&a.0.timestamp))
        });

        all_results.truncate(limit as usize);
        Ok(Found {
            events: all_results,
            trouble,
        })
    }

    /// The best matches for a question in a person's words, the best first. If
    /// nothing has all of them, the small words do not count, and if that is not
    /// enough, one of the others will do.
    pub async fn ask(&self, question: &str, limit: u32) -> Result<Vec<Event>> {
        let words = question.split(|c: char| !(c.is_alphanumeric() || "_-./\\".contains(c)));
        let mut words: Vec<&str> = words
            .map(|word| word.trim_matches('.'))
            .filter(|word| !word.is_empty())
            .filter(|word| !SMALL_WORDS.contains(&&*word.to_lowercase()))
            .collect();
        let mut queries = vec![question.to_owned(), words.join(" ")];
        words.sort_by_key(|word| std::cmp::Reverse(word.chars().count()));
        queries.extend(words.into_iter().take(5).map(str::to_owned));
        for query in queries {
            // Without a word it would find everything.
            if sanitize_fts5_query(&query).is_empty() {
                continue;
            }
            let found = self
                .hybrid_search(&query, &SearchFilters::default(), limit)
                .await?;
            if !found.is_empty() {
                return Ok(found.into_iter().map(|(event, _)| event).collect());
            }
        }
        Ok(Vec::new())
    }
}

/// Words of a question that say nothing about what is looked for.
const SMALL_WORDS: &[&str] = &[
    "a", "about", "again", "all", "an", "and", "any", "are", "as", "at", "be", "been", "but", "by",
    "can", "could", "did", "do", "does", "for", "from", "had", "has", "have", "how", "i", "in",
    "is", "it", "its", "me", "my", "not", "of", "on", "or", "our", "should", "so", "that", "the",
    "then", "there", "these", "they", "this", "those", "to", "us", "was", "we", "were", "what",
    "when", "where", "which", "who", "why", "will", "with", "would", "you", "your",
];

fn sanitize_fts5_query(query: &str) -> String {
    let mut fts_query = String::new();
    for word in query.split_whitespace() {
        // Keep alphanumeric, underscore, hyphen, dot, backslash, slash
        let cleaned: String = word
            .chars()
            .filter(|c| {
                c.is_alphanumeric()
                    || *c == '_'
                    || *c == '-'
                    || *c == '/'
                    || *c == '\\'
                    || *c == '.'
            })
            .collect();
        // Only letters and numbers are in the index. A dash between two words is
        // a word that nothing has.
        if cleaned.chars().any(char::is_alphanumeric) {
            if !fts_query.is_empty() {
                fts_query.push_str(" AND ");
            }
            fts_query.push_str(&format!("\"{}\"*", cleaned));
        }
    }
    fts_query
}

fn append_filter_predicates(
    sql: &mut String,
    params: &mut Vec<libsql::Value>,
    param_idx: &mut usize,
    filters: &SearchFilters<'_>,
    table_prefix: &str,
) {
    let pfx = if table_prefix.is_empty() {
        "".to_string()
    } else {
        format!("{}.", table_prefix)
    };

    let branches = filters.branch_names.as_deref().unwrap_or_default();
    for (column, names) in [
        ("tool", filters.tools.as_slice()),
        ("agent_id", &filters.agents),
        ("type", &filters.event_types),
        ("branch_name", branches),
    ] {
        if names.is_empty() {
            continue;
        }
        let ph: Vec<String> = (*param_idx..)
            .take(names.len())
            .map(|i| format!("?{i}"))
            .collect();
        sql.push_str(&format!(" AND {pfx}{column} IN ({})", ph.join(",")));
        params.extend(
            names
                .iter()
                .map(|name| libsql::Value::from(name.to_string())),
        );
        *param_idx += names.len();
    }

    if let Some(tag) = filters.tag {
        // Tags are shown as #auth, and can be written like that, too.
        let escaped = tag
            .trim()
            .trim_start_matches('#')
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        sql.push_str(&format!(
            " AND ({pfx}tags LIKE ?{} ESCAPE '\\' OR {pfx}tags LIKE ?{} ESCAPE '\\')",
            *param_idx,
            *param_idx + 1
        ));
        params.push(libsql::Value::from(format!("%\"{escaped}\"%")));
        params.push(libsql::Value::from(format!("%\"#{escaped}\"%")));
        *param_idx += 2;
    }

    for (time, compared) in [(filters.since, ">="), (filters.until, "<=")] {
        let Some(time) = time else { continue };
        sql.push_str(&format!(
            " AND datetime({pfx}timestamp) {compared} datetime(?{param_idx})"
        ));
        params.push(libsql::Value::from(time.to_rfc3339()));
        *param_idx += 1;
    }
}
