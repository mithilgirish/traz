//! The vectors for the search by meaning: `traz backfill-embeddings`, and those that
//! a server makes while it runs.

use std::io::{IsTerminal, Write};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use traz_db::Db;

use crate::display::print_success;
use crate::safety_cmd::count;

/// How often a server looks for events without a vector, at least.
const LOOK_EVERY: Duration = Duration::from_secs(30);

/// How long it waits after an error, which will hardly be gone in seconds.
const AFTER_AN_ERROR: Duration = Duration::from_secs(30 * 60);

/// How many events a server takes at once. In between, it looks what is still
/// missing: others make vectors, too.
const AT_ONCE: usize = 64;

/// The pause after these, so that a long list does not keep the processor busy all
/// the time, nor a search waiting.
const PAUSE: Duration = Duration::from_secs(1);

/// Make the vectors of new events in the background from now on. Nothing that saves
/// an event waits for them.
pub fn add_meanwhile(db: &Arc<Db>) {
    if !db.config.embeddings_enabled {
        return;
    }
    let db = db.clone();
    let look_every = LOOK_EVERY + offset(std::process::id());
    tokio::spawn(async move {
        let mut before = Vec::new();
        loop {
            tokio::time::sleep(look_every).await;
            if let Err(e) = add_new(&db, &mut before).await {
                tracing::warn!("Could not make the vectors for the search by meaning: {e:#}");
                tokio::time::sleep(AFTER_AN_ERROR).await;
            }
        }
    });
}

/// Several servers can use one memory. They should not all look at the same moment
/// and do the same work.
fn offset(process: u32) -> Duration {
    // Windows only gives out multiples of four.
    Duration::from_secs(u64::from(process / 4 % 30))
}

/// One look. `before` is what was missing in the last one.
async fn add_new(db: &Db, before: &mut Vec<i64>) -> Result<()> {
    // Nobody asked this program to download the model.
    if !traz_embeddings::is_embedding_model_downloaded() {
        return Ok(());
    }
    let mut missing = db.events_without_vector(Some(AT_ONCE)).await?;
    if is_ours(&missing, before, traz_embeddings::is_loaded()) {
        while !missing.is_empty() {
            // Nothing was made if others were faster, or an event keeps changing.
            if db.embed_events(&missing).await? == 0 {
                break;
            }
            tokio::time::sleep(PAUSE).await;
            missing = db.events_without_vector(Some(AT_ONCE)).await?;
        }
    }
    *before = missing;
    Ok(())
}

/// Whether this server makes the vectors of the events `missing`. The model takes
/// memory, so one that has not loaded it leaves new events to the others for a while.
fn is_ours(missing: &[i64], before: &[i64], is_loaded: bool) -> bool {
    is_loaded || missing.iter().any(|id| before.contains(id))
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
    print_success(&match made? {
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
        // It has the model already.
        assert!(is_ours(&[7], &[], true));
        // A new event is left to the others, once.
        assert!(!is_ours(&[7], &[], false));
        assert!(!is_ours(&[8], &[7], false));
        assert!(is_ours(&[8, 7], &[7], false));
        assert!(!is_ours(&[], &[7], false));
    }

    #[test]
    fn servers_do_not_look_at_the_same_moment() {
        assert_ne!(offset(4000), offset(4004));
        assert!(offset(u32::MAX) < LOOK_EVERY);
    }
}
