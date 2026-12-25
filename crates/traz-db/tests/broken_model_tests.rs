//! A search while the model for the search by meaning cannot be used. A file of its
//! own, because where the model is comes from the environment of the process.

use traz_core::Event;
use traz_db::{ADDED_BY_A_SEARCH, Db, SearchFilters};

#[tokio::test]
async fn a_search_without_a_working_model_finds_the_words_and_says_what_is_wrong() {
    let folder = tempfile::tempdir().unwrap();
    // A file, where the folder with the model should be.
    let no_folder = folder.path().join("models");
    std::fs::write(&no_folder, "").unwrap();
    // SAFETY: this is the only test in this process.
    unsafe {
        std::env::set_var("HF_HOME", &no_folder);
        std::env::set_var("TRAZ_SAFETY_DIR", folder.path().join("safety"));
    }
    let mut db = Db::open(&folder.path().join("traz.db")).await.unwrap();
    db.config.embeddings_enabled = true;

    let event = Event::new(
        "cli".into(),
        "decision".into(),
        "Use libSQL".into(),
        None,
        None,
        None,
    );
    let id = db.insert_event(&event).await.unwrap();
    db.catch_up(ADDED_BY_A_SEARCH).await;
    let filters = SearchFilters::default();
    let found = db.search("libsql", &filters, 5).await.unwrap();
    assert_eq!(found.events[0].0.id, Some(id));
    let trouble = found.trouble.unwrap();
    assert!(trouble.contains("traz init --with-embeddings"), "{trouble}");

    let error = db.backfill_missing_embeddings(|_, _| ()).await.unwrap_err();
    assert!(error.to_string().contains("traz init --with-embeddings"));

    // Nothing is wrong if the search by meaning is off.
    db.config.embeddings_enabled = false;
    let found = db.search("libsql", &filters, 5).await.unwrap();
    assert_eq!((found.events.len(), found.trouble), (1, None));
}
