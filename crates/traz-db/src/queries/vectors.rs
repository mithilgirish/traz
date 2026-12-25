//! The vectors with which a search finds events by meaning.
//!
//! The model needs a while to load and to read a text, so nothing that saves an event
//! waits for it. An event without a vector is found by its words at once. It gets its
//! vector from the server that runs ([`Db::add_missing_vectors`]), from the next
//! search, or from `traz backfill-embeddings`.

use std::sync::Arc;

use anyhow::Result;

use crate::database::Db;

/// How many texts the model reads at once. It fills them up to the length of the
/// longest, so large groups do not help: 32 texts took longer for each than 4 did, and
/// three to four times as long if they were not sorted.
const GROUP: usize = 4;

/// How many events are in memory at once, to put those of like length in a group.
const CHUNK: usize = 128;

/// A search makes the vectors of this many events, the newest without one, before it
/// looks, so that it also finds what was saved a moment ago.
pub const ADDED_BY_A_SEARCH: usize = 16;

/// Makes one vector for each text.
type Model = Arc<dyn Fn(&[String]) -> Result<Vec<Vec<f32>>> + Send + Sync>;

/// What the model reads of an event, as it is in the database.
struct Text {
    id: i64,
    title: String,
    summary: Option<String>,
}

impl Text {
    /// Without secrets: an old traz stored them, and a vector tells of its text.
    fn for_the_model(&self) -> String {
        let text = format!(
            "{} {}",
            self.title,
            self.summary.as_deref().unwrap_or_default()
        );
        traz_core::redact::sanitize_text(&text).into_owned()
    }
}

impl Db {
    /// Make the vectors of all events that have none, and tell `progress` how many
    /// are done and how many there are. Returns how many were made.
    pub async fn backfill_missing_embeddings(
        &self,
        progress: impl FnMut(usize, usize),
    ) -> Result<usize> {
        if !self.config.embeddings_enabled {
            anyhow::bail!("Search by meaning is off. `traz init --with-embeddings` turns it on.");
        }
        let missing = self.events_without_vector(None).await?;
        self.embed_with(&missing, model(), progress).await
    }

    /// Make the vectors of the events `ids`, which have none. Returns how many were
    /// made.
    pub async fn embed_events(&self, ids: &[i64]) -> Result<usize> {
        self.embed_with(ids, model(), |_, _| ()).await
    }

    /// Make the vectors of up to `limit` events that have none, the newest first.
    pub async fn add_missing_vectors(&self, limit: usize) -> Result<usize> {
        let missing = self.events_without_vector(Some(limit)).await?;
        self.embed_events(&missing).await
    }

    /// The events without a vector, the newest first.
    pub async fn events_without_vector(&self, limit: Option<usize>) -> Result<Vec<i64>> {
        // A negative limit is none.
        let limit = limit.map_or(-1, |limit| i64::try_from(limit).unwrap_or(i64::MAX));
        let sql = "SELECT id FROM events
                   WHERE id NOT IN (SELECT event_id FROM event_embeddings)
                   ORDER BY id DESC LIMIT ?1";
        let mut rows = self.conn.query(sql, [limit]).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(row.get(0)?);
        }
        Ok(ids)
    }

    async fn embed_with(
        &self,
        ids: &[i64],
        model: Model,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<usize> {
        let (mut done, mut made) = (0, 0);
        for chunk in ids.chunks(CHUNK) {
            let mut texts = self.texts_of(chunk).await?;
            // Deleted meanwhile.
            done += chunk.len() - texts.len();
            texts
                .sort_by_key(|text| text.title.len() + text.summary.as_deref().map_or(0, str::len));
            for group in texts.chunks(GROUP) {
                let read: Vec<String> = group.iter().map(Text::for_the_model).collect();
                let model = model.clone();
                let vectors = tokio::task::spawn_blocking(move || model(&read)).await??;
                anyhow::ensure!(
                    vectors.len() == group.len(),
                    "The embedding model returned {} vectors for {} texts",
                    vectors.len(),
                    group.len()
                );
                made += self.store_vectors(group, &vectors).await?;
                done += group.len();
                progress(done, ids.len());
            }
        }
        Ok(made)
    }

    async fn texts_of(&self, ids: &[i64]) -> Result<Vec<Text>> {
        let places = vec!["?"; ids.len()].join(",");
        let sql = format!("SELECT id, title, summary FROM events WHERE id IN ({places})");
        let ids = ids.iter().map(|&id| libsql::Value::from(id));
        let mut rows = self.conn.query(&sql, libsql::params_from_iter(ids)).await?;
        let mut texts = Vec::new();
        while let Some(row) = rows.next().await? {
            texts.push(Text {
                id: row.get(0)?,
                title: row.get(1)?,
                summary: row.get(2)?,
            });
        }
        Ok(texts)
    }

    /// Store what the model made of `texts`. While it read them, another traz can have
    /// made the same vectors, deleted an event, or taken a secret out of its text. The
    /// vector of an old text must not come back then.
    async fn store_vectors(&self, texts: &[Text], vectors: &[Vec<f32>]) -> Result<usize> {
        let sql = "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
                   SELECT id, ?2, ?3, ?4 FROM events
                   WHERE id = ?1 AND title IS ?5 AND summary IS ?6
                     AND NOT EXISTS (SELECT 1 FROM event_embeddings WHERE event_id = ?1)";
        let now = chrono::Utc::now().to_rfc3339();
        let _write_guard = self.write_lock.lock().await;
        let mut stored = 0;
        for (text, vector) in texts.iter().zip(vectors) {
            let bytes: Vec<u8> = vector.iter().flat_map(|f| f.to_le_bytes()).collect();
            let values = libsql::params![
                text.id,
                bytes,
                traz_embeddings::MODEL_NAME,
                now.as_str(),
                text.title.as_str(),
                text.summary.as_deref()
            ];
            stored += self.conn.execute(sql, values).await?;
        }
        Ok(usize::try_from(stored)?)
    }
}

/// The model that traz uses. Its errors say what to do.
fn model() -> Model {
    Arc::new(|texts| {
        traz_embeddings::embed_texts(texts)
            .map_err(|e| anyhow::anyhow!(traz_embeddings::explain(&e)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use traz_core::Event;

    async fn memory(dir: &tempfile::TempDir) -> Db {
        let mut db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        db.config.embeddings_enabled = true;
        db
    }

    async fn save(db: &Db, title: &str) -> i64 {
        let (tool, kind) = ("cli".to_owned(), "decision".to_owned());
        let event = Event::new(tool, kind, title.to_owned(), None, None, None);
        db.insert_event(&event).await.unwrap()
    }

    /// The events with a vector, and the first number of each.
    async fn vectors(db: &Db) -> Vec<(i64, f32)> {
        let sql = "SELECT event_id, vector FROM event_embeddings ORDER BY event_id";
        let mut rows = db.conn.query(sql, ()).await.unwrap();
        let mut found = Vec::new();
        while let Some(row) = rows.next().await.unwrap() {
            let bytes: Vec<u8> = row.get(1).unwrap();
            let first = f32::from_le_bytes(bytes[..4].try_into().unwrap());
            found.push((row.get(0).unwrap(), first));
        }
        found
    }

    /// Every group that a model has read.
    type Seen = Arc<Mutex<Vec<Vec<String>>>>;

    /// A model that makes the length of a text its vector, and what it has read.
    fn lengths() -> (Model, Seen) {
        let seen = Seen::default();
        let read = seen.clone();
        let model: Model = Arc::new(move |texts| {
            read.lock().unwrap().push(texts.to_vec());
            let vector = |text: &String| vec![text.trim().len() as f32, 0.0];
            Ok(texts.iter().map(vector).collect())
        });
        (model, seen)
    }

    /// Nothing that saves an event waits for the model, which is not there in the
    /// tests: this would try to download it.
    #[tokio::test]
    async fn saving_an_event_leaves_its_vector_for_later() {
        let dir = tempfile::tempdir().unwrap();
        let db = memory(&dir).await;
        let id = save(&db, "Use libSQL").await;
        assert!(vectors(&db).await.is_empty());
        assert_eq!(db.events_without_vector(None).await.unwrap(), [id]);
        let filters = crate::SearchFilters::default();
        let by_words = db.search_events("libsql", &filters, 5).await.unwrap();
        assert_eq!(by_words[0].id, Some(id));
    }

    #[tokio::test]
    async fn the_newest_events_come_first() {
        let dir = tempfile::tempdir().unwrap();
        let db = memory(&dir).await;
        let mut ids = Vec::new();
        for title in ["a", "bb", "ccc"] {
            ids.push(save(&db, title).await);
        }
        ids.reverse();
        assert_eq!(db.events_without_vector(None).await.unwrap(), ids);
        assert_eq!(db.events_without_vector(Some(2)).await.unwrap(), ids[..2]);
    }

    #[tokio::test]
    async fn texts_of_like_length_are_read_together_and_each_event_gets_its_own_vector() {
        let dir = tempfile::tempdir().unwrap();
        let db = memory(&dir).await;
        let mut expected = Vec::new();
        // Long and short ones by turns, more than one chunk of them.
        for n in 0..CHUNK + 5 {
            let title = "x".repeat(if n % 2 == 0 { 200 + n } else { 1 + n });
            expected.push((save(&db, &title).await, title.len() as f32));
        }

        let (model, seen) = lengths();
        let ids = db.events_without_vector(None).await.unwrap();
        let mut steps = Vec::new();
        let made = db.embed_with(&ids, model, |done, total| steps.push((done, total)));
        assert_eq!(made.await.unwrap(), ids.len());
        assert_eq!(vectors(&db).await, expected);
        assert_eq!(steps[0], (GROUP, ids.len()));
        assert_eq!(steps.last(), Some(&(ids.len(), ids.len())));

        let seen = seen.lock().unwrap();
        assert!(seen.iter().all(|group| group.len() <= GROUP));
        let first_chunk = &seen[..CHUNK / GROUP];
        let mixed = |group: &&Vec<String>| {
            let long = group.iter().filter(|text| text.len() > 200).count();
            long > 0 && long < group.len()
        };
        assert!(first_chunk.iter().filter(mixed).count() <= 1);
        assert!(db.events_without_vector(None).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_model_does_not_read_secrets_that_an_old_traz_stored() {
        let dir = tempfile::tempdir().unwrap();
        let db = memory(&dir).await;
        let id = save(&db, "Rotate the key").await;
        let secret = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
        let old = "UPDATE events SET summary = ?1 WHERE id = ?2";
        let values = libsql::params![format!("It was {secret}"), id];
        db.conn.execute(old, values).await.unwrap();

        let (model, seen) = lengths();
        assert_eq!(db.embed_with(&[id], model, |_, _| ()).await.unwrap(), 1);
        let read = seen.lock().unwrap()[0][0].clone();
        assert!(read.starts_with("Rotate the key It was "), "{read}");
        assert!(!read.contains(&secret), "{read}");
    }

    /// Several servers can run at once, beside `traz scrub` and `traz delete`.
    #[tokio::test]
    async fn what_changed_while_the_model_was_reading_is_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let db = memory(&dir).await;
        let mut ids = Vec::new();
        for title in ["stays", "changes", "is deleted", "is done by another"] {
            ids.push(save(&db, title).await);
        }
        let texts = db.texts_of(&ids).await.unwrap();
        assert_eq!(texts.len(), 4);

        let run = |sql: &'static str, id: i64| db.conn.execute(sql, [id]);
        run(
            "UPDATE events SET title = 'without it' WHERE id = ?1",
            ids[1],
        )
        .await
        .unwrap();
        assert!(db.delete_event(ids[2]).await.unwrap());
        run(
            "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
             VALUES (?1, x'0000803f', 'test', '2026-12-26T00:00:00Z')",
            ids[3],
        )
        .await
        .unwrap();

        let made = vec![vec![7.0, 0.0]; 4];
        assert_eq!(db.store_vectors(&texts, &made).await.unwrap(), 1);
        assert_eq!(vectors(&db).await, [(ids[0], 7.0), (ids[3], 1.0)]);
        // The changed one still waits for its new vector.
        assert_eq!(db.events_without_vector(None).await.unwrap(), [ids[1]]);
    }

    #[tokio::test]
    async fn a_model_that_fails_leaves_what_was_done_before() {
        let dir = tempfile::tempdir().unwrap();
        let db = memory(&dir).await;
        for n in 0..GROUP + 1 {
            save(&db, &"x".repeat(n + 1)).await;
        }
        let model: Model = Arc::new(|texts| match texts.len() {
            GROUP => Ok(vec![vec![1.0]; GROUP]),
            _ => anyhow::bail!("out of memory"),
        });
        let ids = db.events_without_vector(None).await.unwrap();
        let error = db.embed_with(&ids, model, |_, _| ()).await.unwrap_err();
        assert_eq!(error.to_string(), "out of memory");
        assert_eq!(vectors(&db).await.len(), GROUP);
        assert_eq!(db.events_without_vector(None).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_backfill_needs_the_search_by_meaning_to_be_on() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = memory(&dir).await;
        assert_eq!(db.backfill_missing_embeddings(|_, _| ()).await.unwrap(), 0);
        db.config.embeddings_enabled = false;
        let error = db.backfill_missing_embeddings(|_, _| ()).await.unwrap_err();
        assert!(error.to_string().contains("traz init --with-embeddings"));
    }
}
