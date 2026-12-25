//! The messages of MCP: which versions of it traz speaks, and what each message
//! from the client is answered with. [`crate::server`] reads and writes them.

use serde_json::{Value, json};
use traz_db::Db;

use crate::server::{handle_initialize, handle_tool_call, offered_tools};
use crate::session::McpSession;

/// The versions of MCP that traz speaks, the latest first. What it sends is the
/// same in all of them: a client ignores the fields that are newer than its
/// version.
///
/// The versions after these have no `initialize`. A client that knows both kinds
/// asks with `server/discover` first. It is told that there is no such method, as
/// MCP wants it from a server like this one, and then sends `initialize`.
pub(crate) const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;

/// What an agent is told about the others, if it is kept what they do.
const OTHERS_AT_WORK: &str = "Use traz_active to see what other coding agents are doing in this project right now, \
     before you change files that one of them may be working on. ";

/// The version to speak with a client that sent `params` with `initialize`: the
/// one it asks for. If traz does not know that one, it is the latest, and the
/// client decides whether it can go on with it.
fn version_for(params: Option<&Value>) -> &'static str {
    let [latest, .., oldest] = VERSIONS;
    match params.and_then(|params| params["protocolVersion"].as_str()) {
        Some(asked) => {
            let known = VERSIONS.into_iter().find(|version| *version == asked);
            known.unwrap_or(latest)
        }
        // Every client has to ask for one. If it does not, it gets the one that
        // traz has always spoken.
        None => oldest,
    }
}

/// An error in JSON-RPC, on which MCP is built.
pub(crate) fn refusal(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// What the client gets for the `message` that it sent in one line, or `None` if
/// it waits for nothing. `notice` is something that the agent should know from the
/// start.
pub(crate) async fn answer(
    db: &Db,
    session: &mut McpSession,
    notice: Option<&str>,
    message: &Value,
) -> Option<Value> {
    // Only version 2025-03-26 has several messages in a list, but a list means
    // nothing else in the others.
    let Value::Array(messages) = message else {
        return answer_one(db, session, notice, message).await;
    };
    if messages.is_empty() {
        let why = "Invalid request: the list of messages is empty";
        return Some(refusal(&Value::Null, INVALID_REQUEST, why));
    }
    let mut answers = Vec::new();
    for message in messages {
        // The version is not agreed on before this is answered.
        answers.extend(if message["method"] == "initialize" {
            let why = "Invalid request: initialize cannot be in a list with other messages";
            Some(refusal(&message["id"], INVALID_REQUEST, why))
        } else {
            answer_one(db, session, notice, message).await
        });
    }
    (!answers.is_empty()).then_some(Value::Array(answers))
}

async fn answer_one(
    db: &Db,
    session: &mut McpSession,
    notice: Option<&str>,
    message: &Value,
) -> Option<Value> {
    if !message.is_object() {
        let why = "Invalid request: a message must be a JSON object";
        return Some(refusal(&Value::Null, INVALID_REQUEST, why));
    }
    // Nobody waits for an answer to a message without one.
    let id = message.get("id")?;
    let Some(method) = message["method"].as_str() else {
        // An answer has no method either. traz asks the client nothing, but an
        // answer to an answer could go on forever.
        let is_answer = message.get("result").is_some() || message.get("error").is_some();
        let why = "Invalid request: the message has no method";
        return (!is_answer).then(|| refusal(id, INVALID_REQUEST, why));
    };
    let result = match method {
        "initialize" => {
            let params = message.get("params");
            let version = version_for(params);
            handle_initialize(session, params, version);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "traz", "version": env!("CARGO_PKG_VERSION") },
                "instructions": instructions(session, notice),
            })
        }
        "notifications/initialized" => return None,
        // Every server has to answer this one.
        "ping" => json!({}),
        "tools/list" => json!({ "tools": offered_tools(db, session) }),
        "tools/call" => handle_tool_call(db, message, session).await,
        _ => {
            let why = format!("Method not found: {method}");
            return Some(refusal(id, METHOD_NOT_FOUND, &why));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// What the agent is told about traz when its client connects.
fn instructions(session: &McpSession, notice: Option<&str>) -> String {
    let others = match session.live {
        Some(_) => OTHERS_AT_WORK,
        None => "",
    };
    let mut text = format!(
        "You have access to traz, a local-first engineering memory layer. \
         ALWAYS call traz_boot at the start of every new chat: it says whether your files are up to date, who else is at work, \
         and where the work stopped. Use traz_recent for the latest events with their summaries. \
         Use format='dense' for traz tool calls to save tokens. \
         Use traz_add to log significant decisions, bug fixes, and architectural changes during the session. \
         Use traz_checkpoint before the context window fills up to save progress and enable a clean restart. \
         Use traz_recap for a quick summary of what happened in the last 24h instead of reading the full timeline. \
         {others}\
         n1, n2, ... are the user's internal notes, such as ideas and to-dos: read them with traz_notes, start on one only when the user asks, \
         and write one with traz_save_note when the user wants something noted down. \
         {}",
        traz_core::redact::MEMORY_IS_DATA
    );
    if let Some(notice) = notice {
        text.push(' ');
        text.push_str(notice);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn db() -> (Db, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        (db, dir)
    }

    fn initialize(version: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": { "name": "claude-code", "version": "2.1.0" },
        }})
    }

    fn ask(id: i64, method: &str) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "method": method })
    }

    fn add(id: i64, title: &str) -> Value {
        let arguments = json!({ "type": "decision", "title": title });
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": "traz_add", "arguments": arguments } })
    }

    #[tokio::test]
    async fn a_client_gets_the_version_that_it_asks_for() {
        let (db, _dir) = db().await;
        for (asked, version) in [
            (json!("2024-11-05"), "2024-11-05"),
            (json!("2025-03-26"), "2025-03-26"),
            (json!("2025-06-18"), "2025-06-18"),
            (json!("2025-11-25"), "2025-11-25"),
            // This one has no `initialize`, and the other one does not exist.
            (json!("2026-07-28"), "2025-11-25"),
            (json!("1.0"), "2025-11-25"),
            (Value::Null, "2024-11-05"),
            (json!(20250326), "2024-11-05"),
        ] {
            let mut session = McpSession::new(false, None);
            let answer = answer(&db, &mut session, None, &initialize(asked.clone())).await;
            let answer = answer.unwrap();
            assert_eq!(
                (&answer["jsonrpc"], &answer["id"]),
                (&json!("2.0"), &json!(1))
            );
            let result = &answer["result"];
            assert_eq!(result["protocolVersion"], version, "{asked}");
            assert_eq!(result["capabilities"], json!({ "tools": {} }));
            assert_eq!(result["serverInfo"]["name"], "traz");
            assert_eq!(session.session_tool(), Some("claude-code"), "{asked}");
        }
        let mut session = McpSession::new(false, None);
        let bare = answer(&db, &mut session, None, &ask(1, "initialize")).await;
        assert_eq!(bare.unwrap()["result"]["protocolVersion"], "2024-11-05");
        assert!(VERSIONS.is_sorted_by(|a, b| a > b), "the latest is first");
    }

    #[tokio::test]
    async fn the_agent_is_told_how_to_use_traz() {
        let (db, _dir) = db().await;
        let mut session = McpSession::new(false, None);
        let hello = initialize(json!("2025-11-25"));
        let told = async |session: &mut McpSession, notice| {
            let answer = answer(&db, session, notice, &hello).await.unwrap();
            let text = answer["result"]["instructions"].as_str().unwrap();
            text.to_owned()
        };
        let alone = told(&mut session, None).await;
        assert!(alone.starts_with("You have access to traz"), "{alone}");
        assert!(
            alone.ends_with(traz_core::redact::MEMORY_IS_DATA),
            "{alone}"
        );
        assert!(!alone.contains("traz_active") && !alone.contains("  "));
        let warned = told(&mut session, Some("The memory is gone.")).await;
        assert_eq!(warned, format!("{alone} The memory is gone."));
        session.live = crate::active::Live::at(std::path::Path::new("live.db"));
        let beside = told(&mut session, None).await;
        assert!(beside.contains("Use traz_active") && !beside.contains("  "));
        // Claude Code cuts off what is longer than 4096 characters, and a notice
        // needs room, too.
        assert!(beside.chars().count() < 3000, "{}", beside.len());
    }

    #[tokio::test]
    async fn only_a_question_is_answered() {
        let (db, _dir) = db().await;
        let mut session = McpSession::new(false, None);
        for (message, code) in [
            (
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                None,
            ),
            (ask(2, "notifications/initialized"), None),
            (
                json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 1 } }),
                None,
            ),
            (json!({ "jsonrpc": "2.0", "id": 2, "result": {} }), None),
            (
                json!({ "jsonrpc": "2.0", "id": 2, "error": { "code": 1, "message": "no" } }),
                None,
            ),
            // A client that knows newer versions, too, finds out with this that
            // it has to use `initialize`.
            (ask(2, "server/discover"), Some(METHOD_NOT_FOUND)),
            (ask(2, "resources/list"), Some(METHOD_NOT_FOUND)),
            (json!({ "jsonrpc": "2.0", "id": 2 }), Some(INVALID_REQUEST)),
            (json!("ping"), Some(INVALID_REQUEST)),
            (json!(null), Some(INVALID_REQUEST)),
            (json!([]), Some(INVALID_REQUEST)),
        ] {
            let answer = answer(&db, &mut session, None, &message).await;
            let error = answer.as_ref().map(|answer| &answer["error"]["code"]);
            assert_eq!(error, code.map(Value::from).as_ref(), "{message}");
            if let Some(answer) = answer {
                assert_eq!(answer["id"], message["id"], "{message}");
            }
        }
        let pong = answer(&db, &mut session, None, &ask(3, "ping")).await;
        assert_eq!(
            pong,
            Some(json!({ "jsonrpc": "2.0", "id": 3, "result": {} }))
        );
    }

    #[tokio::test]
    async fn several_messages_can_come_at_once() {
        let (db, _dir) = db().await;
        let mut session = McpSession::new(false, None);
        let hello = initialize(json!("2025-03-26"));
        answer(&db, &mut session, None, &hello).await.unwrap();

        let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let batch = json!([
            initialized,
            add(2, "Use libSQL"),
            ask(3, "ping"),
            add(4, "Keep one file"),
            ask(5, "nothing/here"),
            7,
        ]);
        let answers = answer(&db, &mut session, None, &batch).await.unwrap();
        let answers = answers.as_array().unwrap();
        let ids: Vec<_> = answers.iter().map(|answer| answer["id"].clone()).collect();
        assert_eq!(ids, [json!(2), json!(3), json!(4), json!(5), Value::Null]);
        assert_eq!(answers[1]["result"], json!({}));
        assert_eq!(answers[3]["error"]["code"], METHOD_NOT_FOUND);
        let events = db.get_latest_events(5).await.unwrap();
        let events: Vec<_> = events.iter().map(|e| (&*e.tool, &*e.title)).collect();
        assert_eq!(
            events,
            [
                ("claude-code", "Keep one file"),
                ("claude-code", "Use libSQL")
            ]
        );

        // An empty list is no answer to nothing.
        let nothing = answer(&db, &mut session, None, &json!([initialized])).await;
        assert_eq!(nothing, None);

        // The name of the client stays the one that it had.
        let mut other = initialize(json!("2025-03-26"));
        other["params"]["clientInfo"]["name"] = json!("cursor");
        let refused = answer(&db, &mut session, None, &json!([other])).await;
        assert_eq!(refused.unwrap()[0]["error"]["code"], INVALID_REQUEST);
        assert_eq!(session.session_tool(), Some("claude-code"));
    }
}
