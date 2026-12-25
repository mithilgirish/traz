//! The vectors for the search by meaning: `traz backfill-embeddings`, and those that
//! a server or `traz tui` makes while it runs.

use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use traz_db::Db;

use crate::display::print_success;
use crate::safety_cmd::count;

/// How often a server looks for events without a vector, at least.
const LOOK_EVERY: Duration = Duration::from_secs(30);

/// The longest pause after errors. The first one is short: a lock is gone in seconds.
const LONGEST_PAUSE: Duration = Duration::from_secs(30 * 60);

/// How many events a server takes at once. In between, it looks what is still
/// missing: others make vectors, too.
const AT_ONCE: usize = 64;

/// The pause after these, so that a long list does not keep the processor busy all
/// the time, nor a search waiting.
const PAUSE: Duration = Duration::from_secs(1);

/// Make the vectors of new events in the background from now on. Nothing that saves
/// an event waits for them. A program that is no server passes `false` for
/// `loads_model`: it does so only once a search has loaded the model.
pub fn add_meanwhile(db: &Arc<Db>, loads_model: bool) {
    if !db.config.embeddings_enabled {
        return;
    }
    let db = db.clone();
    let look_every = LOOK_EVERY + offset(std::process::id());
    tokio::spawn(async move {
        let mut work = Work {
            loads_model,
            before: Vec::new(),
            failed: HashSet::new(),
        };
        let mut pause = look_every;
        loop {
            tokio::time::sleep(pause).await;
            pause = match work.look(&db).await {
                Ok(()) => look_every,
                Err(e) => {
                    tracing::warn!("Could not make the vectors for the search by meaning: {e:#}");
                    after_an_error(pause)
                }
            };
        }
    });
}

/// How long to wait after an error, if it was `pause` before it.
fn after_an_error(pause: Duration) -> Duration {
    (pause * 2).min(LONGEST_PAUSE)
}

/// Several servers can use one memory. They should not all look at the same moment
/// and do the same work.
fn offset(process: u32) -> Duration {
    // Windows only gives out multiples of four.
    Duration::from_secs(u64::from(process / 4 % 30))
}

/// The work of one program in the background.
struct Work {
    loads_model: bool,
    /// What was missing at the end of the last look.
    before: Vec<i64>,
    /// The events that the model failed on. It would again.
    failed: HashSet<i64>,
}

impl Work {
    async fn look(&mut self, db: &Db) -> Result<()> {
        // Nobody asked this program to download the model.
        if !traz_embeddings::is_embedding_model_downloaded() {
            return Ok(());
        }
        let mut missing = self.missing(db).await?;
        if self.is_ours(&missing, traz_embeddings::is_loaded()) {
            while !missing.is_empty() {
                let done = db.embed_events(&missing).await?;
                self.failed.extend(done.failed);
                // Others were faster, or the model fails.
                if done.made == 0 {
                    break;
                }
                tokio::time::sleep(PAUSE).await;
                missing = self.missing(db).await?;
            }
        }
        self.before = missing;
        Ok(())
    }

    async fn missing(&self, db: &Db) -> Result<Vec<i64>> {
        let limit = AT_ONCE + self.failed.len();
        let mut missing = db.events_without_vector(Some(limit)).await?;
        missing.retain(|id| !self.failed.contains(id));
        Ok(missing)
    }

    /// Whether this program makes the vectors of the events `missing`. The model takes
    /// memory, so a server that has not loaded it leaves new events to the others for a
    /// while.
    fn is_ours(&self, missing: &[i64], is_loaded: bool) -> bool {
        is_loaded || self.loads_model && missing.iter().any(|id| self.before.contains(id))
    }
}

/// Make the vectors of all events that have none, and show how far it is.
pub async fn backfill(db: &Db) -> Result<()> {
    let is_live = std::io::stderr().is_terminal();
    let mut is_shown = false;
    let made = db.backfill_missing_embeddings(|done, total| {
        if is_live {
            eprint!("\r  {done} of {}", count(total as u64, "event"));
            let _ = std::io::stderr().flush();
            is_shown = true;
        }
    });
    let made = made.await;
    if is_shown {
        eprintln!();
    }
    let done = made?;
    let failed = count(done.failed.len() as u64, "event");
    if let Some(error) = done.error {
        anyhow::bail!("The model for the search by meaning could not read {failed}: {error}");
    }
    print_success(&match done.made {
        0 => "The search by meaning already finds every event.".to_owned(),
        made => {
            let made = count(made as u64, "more event");
            format!("The search by meaning finds {made} now.")
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_loads_the_model_only_if_nobody_else_does_the_work() {
        let work = |loads_model, before: &[i64]| Work {
            loads_model,
            before: before.to_vec(),
            failed: HashSet::new(),
        };
        // It has the model already.
        assert!(work(true, &[]).is_ours(&[7], true));
        // A new event is left to the others, once.
        assert!(!work(true, &[]).is_ours(&[7], false));
        assert!(!work(true, &[7]).is_ours(&[8], false));
        assert!(work(true, &[7]).is_ours(&[8, 7], false));
        assert!(!work(true, &[7]).is_ours(&[], false));
        // `traz tui` never loads it for this.
        assert!(!work(false, &[7]).is_ours(&[7], false));
        assert!(work(false, &[]).is_ours(&[7], true));
    }

    #[test]
    fn a_short_lock_does_not_stop_a_server_for_long() {
        let mut pause = LOOK_EVERY;
        pause = after_an_error(pause);
        assert!(pause <= Duration::from_secs(60));
        for _ in 0..20 {
            pause = after_an_error(pause);
        }
        assert_eq!(pause, LONGEST_PAUSE);
    }

    #[test]
    fn servers_do_not_look_at_the_same_moment() {
        assert_ne!(offset(4000), offset(4004));
        assert!(offset(u32::MAX) < LOOK_EVERY);
    }
}
