//! Adding traz to the JSON files in which an AI tool lists its MCP servers or
//! its hooks, and leaving everything else in them as it is.

use crate::setup::Outcome;
use serde_json::{Map, Value, json};
use std::path::Path;

/// Do `change` to the JSON object in the file at `path`, which need not be there
/// yet. A file that would lose its comments, or that is not valid JSON, is left
/// alone, and the answer says to add `snippet` to it. So is one that `change`
/// finds something wrong with.
pub(crate) fn edit(
    path: &Path,
    snippet: &Value,
    change: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Outcome {
    let text = match crate::git::read_existing(path) {
        Ok(text) => text,
        Err(e) => return Outcome::Failed(format!("{e:#}")),
    };
    let file = path.display();
    let by_hand = || {
        let snippet = serde_json::to_string_pretty(snippet).unwrap_or_default();
        format!("Add this to it:\n{snippet}")
    };
    let (before, is_plain) = match parse(&text) {
        Ok(parsed) => parsed,
        Err(e) => {
            return Outcome::Manual(format!(
                "{file} is not valid JSON ({e}), so traz did not change it. {}",
                by_hand()
            ));
        }
    };
    let mut config = before.clone();
    let Some(root) = config.as_object_mut() else {
        return Outcome::Manual(format!("{file} does not hold a JSON object"));
    };
    if let Err(why) = change(root) {
        return Outcome::Manual(format!("traz did not change {file}: {why}"));
    }
    if config == before {
        return Outcome::Unchanged;
    }
    if !is_plain {
        return Outcome::Manual(format!(
            "{file} has comments, so traz did not rewrite it. {}",
            by_hand()
        ));
    }
    let text = serde_json::to_string_pretty(&config).unwrap_or_default() + "\n";
    match crate::git::write_atomic(path, &text) {
        Ok(()) => Outcome::Done,
        Err(e) => Outcome::Failed(format!("{e:#}")),
    }
}

/// Set `config[section]["traz"]` in the JSON file at `path` to `ours`, as
/// [`edit`] does. What the user added to traz's entry stays, such as an `env` or
/// the tools that an agent may use.
pub(crate) fn put_entry(path: &Path, section: &str, ours: Value) -> Outcome {
    let mut is_off = false;
    let snippet = json!({ section: { "traz": &ours } });
    let outcome = edit(path, &snippet, |root| {
        let servers = root.entry(section).or_insert_with(|| json!({}));
        let servers = servers
            .as_object_mut()
            .ok_or_else(|| format!("\"{section}\" is not an object"))?;
        let entry = repaired(servers.get("traz"), &ours);
        is_off = entry.get("disabled") == Some(&Value::Bool(true));
        servers.insert("traz".into(), entry);
        Ok(())
    });
    if is_off && matches!(outcome, Outcome::Done | Outcome::Unchanged) {
        // Somebody chose that, so traz does not turn it on again.
        return Outcome::Manual(format!(
            "traz is switched off in {} (\"disabled\": true). Switch it on in the tool to use it.",
            path.display()
        ));
    }
    outcome
}

/// The server that is called traz in the settings file at `path`.
pub(crate) fn traz_entry(path: &Path) -> Option<Value> {
    entry_in(path, "mcpServers")
}

/// The same for a tool that has its servers in another `section`.
pub(crate) fn entry_in(path: &Path, section: &str) -> Option<Value> {
    read(path)?[section].get("traz").cloned()
}

/// What the settings file at `path` says.
pub(crate) fn read(path: &Path) -> Option<Value> {
    let (config, _) = parse(&std::fs::read_to_string(path).ok()?).ok()?;
    Some(config)
}

/// Whether a program that reads and writes the settings file at `path` as plain
/// JSON keeps all that is in it. There may be no file yet.
pub(crate) fn is_plain_json(path: &Path) -> bool {
    crate::git::read_existing(path)
        .is_ok_and(|text| parse(&text).is_ok_and(|(_, is_plain)| is_plain))
}

/// `old` with what starts traz put right, and the rest as the user left it.
fn repaired(old: Option<&Value>, ours: &Value) -> Value {
    let (Some(Value::Object(old)), Value::Object(ours)) = (old, ours) else {
        return ours.clone();
    };
    // Not an entry that starts a program, so nothing of it fits ours.
    if !old.contains_key("command") {
        return Value::Object(ours.clone());
    }
    let mut entry = old.clone();
    for (key, value) in ours {
        // The user may allow fewer tools than all, and the tool's own command
        // may have another word for a server that is a program.
        if !matches!(key.as_str(), "tools" | "type") || !entry.contains_key(key) {
            entry.insert(key.clone(), value.clone());
        }
    }
    Value::Object(entry)
}

/// The JSON in `text`, and whether it is plain JSON: traz can write that back
/// without losing anything. An empty file counts as an empty object.
fn parse(text: &str) -> serde_json::Result<(Value, bool)> {
    if text.trim().is_empty() {
        return Ok((json!({}), true));
    }
    match serde_json::from_str(text) {
        Ok(config) => Ok((config, true)),
        Err(_) => serde_json::from_str(&without_comments(text)).map(|config| (config, false)),
    }
}

/// `text` with spaces in place of its comments, and of the commas that some
/// tools allow before a closing bracket. Lines and columns stay the same, so
/// an error still points to the right place.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // Where the last comma is, as long as nothing but spaces and comments
    // came after it.
    let mut comma = None;
    let blank = |c: char| if c == '\n' { '\n' } else { ' ' };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                comma = None;
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                out.push(' ');
                while chars.next_if(|c| *c != '\n').is_some() {
                    out.push(' ');
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                out.push_str("  ");
                let mut star = false;
                for c in chars.by_ref() {
                    out.push(blank(c));
                    if star && c == '/' {
                        break;
                    }
                    star = c == '*';
                }
            }
            ',' => {
                comma = Some(out.len());
                out.push(c);
            }
            '}' | ']' => {
                if let Some(at) = comma.take() {
                    out.replace_range(at..=at, " ");
                }
                out.push(c);
            }
            c => {
                if !c.is_whitespace() {
                    comma = None;
                }
                out.push(c);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A settings file with `text`, and traz's entry put into it.
    fn put(text: &str) -> (Outcome, String) {
        let dir = Dir(std::env::temp_dir().join(format!("traz_settings_{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("mcp.json");
        std::fs::write(&path, text).unwrap();
        let outcome = put_entry(&path, "mcpServers", ours());
        (outcome, std::fs::read_to_string(&path).unwrap())
    }

    fn ours() -> Value {
        json!({ "type": "local", "command": "/opt/traz", "args": ["mcp"], "tools": ["*"] })
    }

    fn entry_in(text: &str) -> Value {
        serde_json::from_str::<Value>(text).unwrap()["mcpServers"]["traz"].clone()
    }

    #[test]
    fn a_repair_keeps_what_the_user_added_to_the_entry() {
        let (outcome, text) = put(
            r#"{"mcpServers":{"traz":{"type":"stdio","command":"traz","args":["old"],
                "env":{"TRAZ_DB":"/my/traz.db"},"tools":["traz_recent"]}}}"#,
        );
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(
            entry_in(&text),
            json!({
                "type": "stdio",
                "command": "/opt/traz",
                "args": ["mcp"],
                "env": { "TRAZ_DB": "/my/traz.db" },
                "tools": ["traz_recent"],
            })
        );
        let (again, unchanged) = put(&text);
        assert_eq!(again, Outcome::Unchanged);
        assert_eq!(unchanged, text);
    }

    #[test]
    fn an_entry_that_starts_no_program_is_replaced() {
        for old in [
            r#"{"type":"http","url":"http://localhost:4000"}"#,
            "\"traz\"",
        ] {
            let (outcome, text) = put(&format!(r#"{{"mcpServers":{{"traz":{old}}}}}"#));
            assert_eq!(outcome, Outcome::Done, "{old}");
            assert_eq!(entry_in(&text), ours(), "{old}");
        }
    }

    #[test]
    fn a_server_that_was_switched_off_stays_off_and_says_so() {
        let (outcome, text) =
            put(r#"{"mcpServers":{"traz":{"command":"traz","args":["mcp"],"disabled":true}}}"#);
        assert!(
            matches!(&outcome, Outcome::Manual(how) if how.contains("switched off")),
            "{outcome:?}"
        );
        assert_eq!(entry_in(&text)["disabled"], true);
        assert_eq!(
            entry_in(&text)["command"],
            "/opt/traz",
            "repaired all the same"
        );
    }

    #[test]
    fn a_file_with_comments_is_read_but_not_written() {
        let with_traz = |entry: &Value| {
            format!(
                "{{\n  // my servers, see https://example.com\n  \"mcpServers\": {{\n    \
                 \"other\": {{ \"command\": \"npx\", /* pinned */ \"args\": [\"-y\",], }},\n    \
                 \"traz\": {entry},\n  }},\n}}\n"
            )
        };
        // What traz asked for is there, so there is nothing left to do.
        let text = with_traz(&ours());
        assert_eq!(put(&text), (Outcome::Unchanged, text));

        let text = with_traz(&json!({ "command": "traz", "args": ["mcp"] }));
        let (outcome, unchanged) = put(&text);
        assert!(
            matches!(&outcome, Outcome::Manual(how)
                if how.contains("has comments") && how.contains("/opt/traz")),
            "{outcome:?}"
        );
        assert_eq!(unchanged, text);
    }

    #[test]
    fn slashes_and_stars_in_a_text_are_no_comment() {
        let (outcome, text) =
            put(r#"{"allow":["src/**/*.rs","https://example.com"],"mcpServers":{}}"#);
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(entry_in(&text), ours());
        assert!(text.contains("src/**/*.rs"), "{text}");
    }

    #[test]
    fn an_error_names_the_line_of_the_file_as_it_is() {
        let text = "{\n  /* two\n     lines */\n  \"a\": oops\n}\n";
        let (outcome, unchanged) = put(text);
        assert!(
            matches!(&outcome, Outcome::Manual(how)
                if how.contains("not valid JSON") && how.contains("line 4")),
            "{outcome:?}"
        );
        assert_eq!(unchanged, text);
    }

    #[test]
    fn comments_become_spaces_and_texts_stay() {
        for (text, plain) in [
            ("{\"a\": 1} // x", "{\"a\": 1}     "),
            (
                "{/* , */\"a\": \"b\\\" // c\"}",
                "{       \"a\": \"b\\\" // c\"}",
            ),
            ("[1, 2, /* x */ ]", "[1, 2          ]"),
            ("[\"a,\"]", "[\"a,\"]"),
            ("[1, 2]", "[1, 2]"),
            ("/* never closed", "               "),
        ] {
            assert_eq!(without_comments(text), plain, "{text}");
        }
    }

    #[test]
    fn traz_is_found_in_the_servers_of_a_file() {
        let dir = Dir(std::env::temp_dir().join(format!("traz_settings_{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join(".mcp.json");
        assert!(
            traz_entry(&path).is_none() && is_plain_json(&path),
            "no file"
        );
        for (text, listed) in [
            (r#"{"mcpServers":{"traz":{"command":"traz"}}}"#, true),
            ("// ours\n{\"mcpServers\":{\"traz\":{}}}", true),
            (r#"{"mcpServers":{"other":{"command":"traz"}}}"#, false),
            (r#"{"traz":{}}"#, false),
            (r#"["traz"]"#, false),
            ("{ broken", false),
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(traz_entry(&path).is_some(), listed, "{text}");
        }
    }
}
