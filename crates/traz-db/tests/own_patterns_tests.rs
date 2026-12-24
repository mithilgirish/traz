//! `secret_patterns` in `config.toml`: what the user calls a secret is hidden like
//! any other. A file of its own, because the setting is for the whole process and
//! comes from the environment.

use libsql::Value;
use traz_core::Event;
use traz_core::redact::ExactTexts;
use traz_db::Db;

fn event(title: &str) -> Event {
    Event::new("cli".into(), "note".into(), title.into(), None, None, None)
}

#[tokio::test]
async fn own_patterns_are_hidden_as_soon_as_the_memory_is_open() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("traz.db");
    // SAFETY: this is the only test in this process.
    unsafe {
        std::env::set_var("TRAZ_DB", &path);
        std::env::set_var("TRAZ_SAFETY_DIR", folder.path().join("safety"));
        std::env::set_var("TRAZ_DISABLE_EMBEDDINGS", "1");
    }
    let before = Db::open(&path).await.unwrap();
    before
        .insert_event(&event("Badge ACME-12345678"))
        .await
        .unwrap();
    assert_eq!(
        before.find_secrets(&ExactTexts::default()).await.unwrap(),
        []
    );
    drop(before);

    let config = "secret_patterns = ['[', 'ACME-[0-9]{8}']\n";
    std::fs::write(folder.path().join("config.toml"), config).unwrap();
    let db = Db::open(&path).await.unwrap();
    // What was stored before is hidden when it is shown, and found.
    let title = async |id| db.get_event(id).await.unwrap().unwrap().title;
    assert_eq!(title(1).await, "Badge [REDACTED]");
    let found = db.find_secrets(&ExactTexts::default()).await.unwrap();
    let kinds: Vec<_> = found[0].secrets.iter().copied().collect();
    assert_eq!(kinds, ["your own pattern"]);
    assert!(found[0].is_hidden());

    // What comes now is not stored at all.
    db.insert_event(&event("Badge ACME-87654321"))
        .await
        .unwrap();
    db.scrub(&ExactTexts::default()).await.unwrap();
    let file = libsql::Builder::new_local(&path).build().await.unwrap();
    let conn = file.connect().unwrap();
    let mut rows = conn.query("SELECT title FROM events", ()).await.unwrap();
    for _ in 0..2 {
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get_value(0).unwrap(), Value::from("Badge [REDACTED]"));
    }

    // Taken out of the file again, they do not count any more, also in a process
    // that knew them.
    std::fs::write(folder.path().join("config.toml"), "").unwrap();
    let db = Db::open(&path).await.unwrap();
    db.insert_event(&event("Badge ACME-13579246"))
        .await
        .unwrap();
    let title = db.get_event(3).await.unwrap().unwrap().title;
    assert_eq!(title, "Badge ACME-13579246");
}
