//! What `traz doctor` asks a memory.

use crate::Db;
use anyhow::{Context, Result};

/// The number of the format that this traz gives a memory. Raise it when the tables
/// change. Memories from before v0.1.2 have no number, which SQLite reads as 0.
pub const MEMORY_FORMAT: i64 = 1;

impl Db {
    /// The number of this memory's format. Opening it brings it up to
    /// [`MEMORY_FORMAT`], so a higher one is from a newer traz.
    pub async fn format(&self) -> Result<i64> {
        let mut rows = self.conn.query("PRAGMA user_version", ()).await?;
        let row = rows.next().await?.context("PRAGMA user_version is empty")?;
        Ok(row.get(0)?)
    }

    /// Note that this memory has all that this traz needs.
    pub(crate) async fn note_format(&self) -> Result<()> {
        if self.format().await? < MEMORY_FORMAT {
            let sql = format!("PRAGMA user_version = {MEMORY_FORMAT};");
            self.conn.execute_batch(&sql).await?;
        }
        Ok(())
    }

    /// Fail if nothing can be saved now: another program is writing and does not come
    /// to an end, or this user may not change the file.
    pub async fn check_writable(&self) -> Result<()> {
        let _write_guard = self.write_lock.lock().await;
        let immediate = libsql::TransactionBehavior::Immediate;
        let tx = self.conn.transaction_with_behavior(immediate).await?;
        tx.rollback().await?;
        Ok(())
    }

    /// How many events a search by meaning cannot find, because nobody has made their
    /// vectors yet.
    pub async fn count_events_without_vector(&self) -> Result<u64> {
        let sql = "SELECT COUNT(*) FROM events
                   WHERE id NOT IN (SELECT event_id FROM event_embeddings)";
        let mut rows = self.conn.query(sql, ()).await?;
        let row = rows.next().await?.context("COUNT returned no row")?;
        Ok(row.get::<i64>(0)?.unsigned_abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn memory(dir: &tempfile::TempDir) -> Db {
        let mut db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        db.config.embeddings_enabled = false;
        db
    }

    #[tokio::test]
    async fn a_memory_knows_its_format() {
        let dir = tempfile::tempdir().unwrap();
        let db = memory(&dir).await;
        assert_eq!(db.format().await.unwrap(), MEMORY_FORMAT);

        // One from before v0.1.2.
        let set = |number: i64| format!("PRAGMA user_version = {number};");
        db.conn.execute_batch(&set(0)).await.unwrap();
        drop(db);
        let db = memory(&dir).await;
        assert_eq!(db.format().await.unwrap(), MEMORY_FORMAT);

        // A newer traz knows better.
        let newer = MEMORY_FORMAT + 1;
        db.conn.execute_batch(&set(newer)).await.unwrap();
        drop(db);
        assert_eq!(memory(&dir).await.format().await.unwrap(), newer);
    }

    #[tokio::test]
    async fn a_memory_that_another_program_writes_to_is_locked() {
        let dir = tempfile::tempdir().unwrap();
        let (db, other) = (memory(&dir).await, memory(&dir).await);
        db.check_writable().await.unwrap();

        db.conn.busy_timeout(Duration::from_millis(50)).unwrap();
        let immediate = libsql::TransactionBehavior::Immediate;
        let writing = other
            .conn
            .transaction_with_behavior(immediate)
            .await
            .unwrap();
        let error = format!("{:#}", db.check_writable().await.unwrap_err());
        assert_eq!(error, "SQLite failure: `database is locked`");
        writing.rollback().await.unwrap();
        db.check_writable().await.unwrap();
    }

    #[tokio::test]
    async fn events_without_a_vector_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        let db = memory(&dir).await;
        assert_eq!(db.count_events_without_vector().await.unwrap(), 0);
        let mut last = 0;
        for title in ["Use libSQL", "Add login"] {
            let kind = "decision".to_owned();
            let event = traz_core::Event::new("cli".into(), kind, title.into(), None, None, None);
            last = db.insert_event(&event).await.unwrap();
        }
        assert_eq!(db.count_events_without_vector().await.unwrap(), 2);
        db.conn
            .execute(
                "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
                 VALUES (?1, x'00000000', 'test', '2026-12-26T00:00:00Z')",
                [last],
            )
            .await
            .unwrap();
        assert_eq!(db.count_events_without_vector().await.unwrap(), 1);
    }
}
