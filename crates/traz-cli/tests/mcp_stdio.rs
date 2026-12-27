//! The real `traz mcp` as an AI tool uses it: a program that reads messages from stdin and
//! answers on stdout (#41). What the messages do in detail is tested in `traz-mcp`.

mod client;

use std::collections::BTreeSet;
use std::fs;

use client::{Client, NAME, Project};
use serde_json::{Value, json};
use traz_core::TrazConfig;
use traz_mcp::MAX_LINE_LEN;

#[test]
fn a_client_can_connect_with_each_version_of_mcp() {
    let project = Project::new();
    for version in traz_mcp::VERSIONS {
        let mut client = Client::start(project.mcp());
        let hello = client.initialize(version);
        assert_eq!(hello["protocolVersion"], version);
        assert_eq!(hello["serverInfo"]["name"], "traz");
        assert_eq!(hello["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(client.ask("ping", json!({})), json!({}));
        client.close();
    }
}

#[test]
fn each_stable_tool_works() {
    let project = Project::new();
    let mut client = Client::connect(project.mcp());

    let list = client.ask("tools/list", json!({}));
    let names = list["tools"].as_array().unwrap().iter();
    let offered: BTreeSet<_> = names
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    let mut expected: BTreeSet<_> = traz_mcp::STABLE_TOOLS.map(str::to_owned).into();
    // Whoever runs the tests can have turned `traz agents` off for the whole computer.
    let settings = TrazConfig::load(project.memory()).unwrap();
    let keeps_agents = settings.keeps_live_agents();
    if keeps_agents {
        expected.insert("traz_active".to_owned());
    }
    assert_eq!(offered, expected);

    let mut says = |tool: &str, arguments: Value, expected: &str| {
        let text = client.call(tool, arguments);
        assert!(
            text.contains(expected),
            "{tool} without {expected:?}: {text}"
        );
    };
    says("traz_boot", json!({}), "branch main");
    let decision = json!({
        "type": "decision",
        "title": "Use SQLite",
        "summary": "One file, and no server",
        "files": ["src/db.rs"],
        "tags": ["storage"],
        "diff": "--- a/src/db.rs\n+++ b/src/db.rs\n@@ -0,0 +1 @@\n+use libsql;\n",
    });
    says("traz_add", decision, "Event created with ID 1");
    says("traz_recent", json!({}), "Use SQLite");
    says("traz_search", json!({ "query": "sqlite" }), "Use SQLite");
    says("traz_context", json!({ "query": "sqlite" }), "Use SQLite");
    says("traz_recap", json!({}), "Use SQLite");
    says("traz_show", json!({ "id": 1 }), "One file, and no server");
    says("traz_diff", json!({ "id": 1 }), "+use libsql;");
    says("traz_stats", json!({}), &format!("- {NAME}: 1\n"));

    let stopped = json!({ "summary": "The tables are next" });
    says("traz_checkpoint", stopped, "Checkpoint created at event #2");
    let wrong = json!({ "type": "note", "title": "A wrong path" });
    says("traz_add", wrong, "Event created with ID 3");
    says("traz_rollback", json!({}), "forgot 1 event(s)");

    let planned = json!({ "type": "note", "title": "Two tables", "agent_id": "planner" });
    says("traz_add", planned, "Event created");
    let summary = json!({ "agent_id": "planner", "summary": "Planned the tables" });
    says("traz_rollup", summary, "Rolled up 1 events");

    says(
        "traz_save_note",
        json!({ "title": "Try WAL" }),
        "n1 is saved",
    );
    says("traz_notes", json!({}), "n1 Try WAL");
    if keeps_agents {
        says("traz_active", json!({}), "No other agent is at work");
    }
    assert_eq!(client.called, offered, "each tool has to be called here");
    client.close();
}

#[test]
fn text_of_any_language_comes_back_whole() {
    let project = Project::new();
    let mut client = Client::connect(project.mcp());
    for character in ["é", "認", "—", "🦀"] {
        // traz cuts long text after a number of bytes, and reads a message in blocks. With
        // one of these shifts, each such place is in the middle of a character.
        for shift in 0..character.len() {
            let long =
                |bytes: usize| "x".repeat(shift) + &character.repeat(bytes / character.len());
            let [title, summary, patch] = [400, 5_000, 20_000].map(long);
            let event =
                json!({ "type": "note", "title": title, "summary": summary, "diff": patch });
            let saved = client.call("traz_add", event);
            let id: i64 = saved.rsplit(' ').next().unwrap().parse().unwrap();

            let shown = client.call("traz_show", json!({ "id": id }));
            let shown: Value = serde_json::from_str(&shown).unwrap();
            assert_eq!(shown["title"], title);
            assert_eq!(shown["summary"], summary);
            assert_eq!(client.call("traz_diff", json!({ "id": id })), patch);
            client.call("traz_search", json!({ "query": long(1_000) }));
        }
    }

    // Many clients, such as those in Python, send ASCII only.
    let escaped = concat!(
        r#"{"jsonrpc":"2.0","id":"one","method":"tools/call","params":{"name":"traz_add","#,
        r#""arguments":{"type":"note","title":"\u8a8d\u8a3c \ud83e\udd80"}}}"#,
        "\n"
    );
    client.send(escaped.as_bytes());
    client.receive(&json!("one"));
    let found = client.call("traz_search", json!({ "query": "認証" }));
    assert!(found.contains("認証 🦀"), "{found}");

    for format in ["markdown", "dense", "toon"] {
        let recap = client.call("traz_recap", json!({ "format": format }));
        assert!(recap.contains("認証 🦀"), "{recap}");
        assert!(!recap.contains(char::REPLACEMENT_CHARACTER), "{recap}");
    }
    client.close();
}

#[test]
fn a_message_that_cannot_be_read_does_not_end_the_connection() {
    let project = Project::new();
    let mut client = Client::connect(project.mcp());
    let ping = r#"{"jsonrpc":"2.0","id":"ping","method":"ping"}"#;
    // The same, as a line of so many bytes.
    let long_ping = |bytes: usize| {
        let blanks = " ".repeat(bytes - ping.len() - 1);
        format!("{ping}{blanks}\n").into_bytes()
    };

    for (line, code) in [
        (b"{\"jsonrpc\":\n".to_vec(), -32700),
        (b"\xff\xfe\n".to_vec(), -32700),
        (long_ping(MAX_LINE_LEN + 1), -32600),
        (long_ping(MAX_LINE_LEN + 100_000), -32600),
    ] {
        client.send(&line);
        assert_eq!(client.receive(&Value::Null)["error"]["code"], code);
        // traz goes on with the very next message.
        client.ask("ping", json!({}));
    }

    for line in [long_ping(MAX_LINE_LEN), format!("\r\n\n{ping}\r\n").into()] {
        client.send(&line);
        assert_eq!(client.receive(&json!("ping"))["result"], json!({}));
    }

    // The last message can come without the end of its line.
    client.send(ping.as_bytes());
    client.hang_up();
    client.receive(&json!("ping"));
    client.close();
}

/// `Client` checks each line of stdout. Here, traz has a lot to say.
#[test]
fn only_answers_are_on_stdout() {
    let project = Project::new();
    fs::write(project.memory().with_file_name("config.toml"), "api_port =").unwrap();
    let mut traz = project.mcp();
    traz.env("TRAZ_EXPERIMENTAL", "1");
    let mut client = Client::connect(traz);
    client.call("traz_timeline", json!({}));
    let log = client.close();
    for said in ["using the defaults", "experimental", "client connected"] {
        assert!(log.contains(said), "{log}");
    }
}
