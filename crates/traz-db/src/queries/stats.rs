use crate::database::Db;
use anyhow::Result;

impl Db {
    /// Return aggregate counts grouped by tool.
    pub async fn get_stats(&self) -> Result<Vec<(String, i64)>> {
        let stmt = self
            .conn
            .prepare("SELECT tool, COUNT(*) as cnt FROM events GROUP BY tool ORDER BY cnt DESC")
            .await?;
        let mut rows = stmt.query(()).await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push((row.get::<String>(0)?, row.get::<i64>(1)?));
        }
        Ok(out)
    }

    /// The event types in use with their number of events, the most frequent
    /// first.
    pub async fn count_by_type(&self) -> Result<Vec<(String, i64)>> {
        let sql = "SELECT type, COUNT(*) FROM events GROUP BY type ORDER BY COUNT(*) DESC, type";
        let mut rows = self.conn.query(sql, ()).await?;
        let mut types = Vec::new();
        while let Some(row) = rows.next().await? {
            types.push((row.get(0)?, row.get(1)?));
        }
        Ok(types)
    }

    /// The IDs of the subagents that wrote events, with their number of events,
    /// the most frequent first. `tools` keeps those of these tools, or of every
    /// tool if it is empty.
    pub async fn count_by_agent(&self, tools: &[String]) -> Result<Vec<(String, i64)>> {
        let mut sql = "SELECT agent_id, COUNT(*) FROM events WHERE TRIM(agent_id) <> ''".to_owned();
        if !tools.is_empty() {
            let places = vec!["?"; tools.len()].join(",");
            sql.push_str(&format!(" AND tool IN ({places})"));
        }
        sql.push_str(" GROUP BY agent_id ORDER BY COUNT(*) DESC, agent_id");
        let tools: Vec<libsql::Value> = tools.iter().cloned().map(Into::into).collect();
        let mut rows = self.conn.query(&sql, tools).await?;
        let mut agents = Vec::new();
        while let Some(row) = rows.next().await? {
            agents.push((row.get(0)?, row.get(1)?));
        }
        Ok(agents)
    }

    /// Return the total number of events.
    pub async fn count_events(&self) -> Result<i64> {
        let mut rows = self.conn.query("SELECT COUNT(*) FROM events", ()).await?;
        if let Some(row) = rows.next().await? {
            Ok(row.get::<i64>(0)?)
        } else {
            Ok(0)
        }
    }

    /// Return the ID of the most recently inserted event.
    pub async fn get_last_event_id(&self) -> Result<Option<i64>> {
        let stmt = self
            .conn
            .prepare("SELECT id FROM events ORDER BY id DESC LIMIT 1")
            .await?;
        let mut rows = stmt.query(()).await?;
        if let Some(row) = rows.next().await? {
            Ok(Some(row.get::<i64>(0)?))
        } else {
            Ok(None)
        }
    }

    /// Return distinct session IDs with their event counts.
    pub async fn get_sessions(&self) -> Result<Vec<(String, i64)>> {
        let stmt = self.conn.prepare(
            "SELECT session_id, COUNT(*) as cnt FROM events WHERE session_id IS NOT NULL GROUP BY session_id ORDER BY MAX(timestamp) DESC",
        ).await?;
        let mut rows = stmt.query(()).await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push((row.get::<String>(0)?, row.get::<i64>(1)?));
        }
        Ok(out)
    }
}
