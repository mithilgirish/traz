//! The arguments of a tool call, checked against the tool's own `inputSchema`.
//!
//! An agent that sends a wrong name or type is told so. Ignoring it would look
//! like success: `"done": "yes"` would leave a note open and still say "saved".

use std::borrow::Cow;

use anyhow::{Result, bail};
use serde_json::{Map, Value};

/// The arguments a tool was called with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Arguments<'a>(Option<&'a Map<String, Value>>);

impl<'a> Arguments<'a> {
    /// The `arguments` in the `params` of a call to `tool`, which is the
    /// tool's entry in `tools/list`. Missing and `null` arguments count as not
    /// given.
    pub(crate) fn check(tool: &Value, params: &'a Value) -> Result<Self> {
        let name = tool["name"].as_str().unwrap_or("This tool");
        let arguments = Self(match params.get("arguments") {
            None | Some(Value::Null) => None,
            Some(Value::Object(map)) => Some(map),
            Some(other) => bail!(
                "The arguments of {name} must be a JSON object, not {}.",
                shown(other)
            ),
        });
        let schema = &tool["inputSchema"];
        let known = schema["properties"].as_object();
        for (argument, value) in arguments.0.into_iter().flatten() {
            let Some(property) = known.and_then(|k| k.get(argument)) else {
                // The server's instructions ask for format='dense' without
                // saying which tools have more than one format.
                if argument == "format" {
                    continue;
                }
                let argument = shown(&Value::from(argument.as_str()));
                let known: Vec<&str> = known.into_iter().flatten().map(|(n, _)| &**n).collect();
                match known.as_slice() {
                    [] => bail!("{name} has no argument {argument}. It takes none."),
                    _ => bail!(
                        "{name} has no argument {argument}. It takes: {}.",
                        known.join(", ")
                    ),
                }
            };
            if !value.is_null()
                && let Some(expected) = mismatch(property, value)
            {
                bail!(
                    "Argument '{argument}' of {name} must be {expected}, not {}.",
                    shown(value)
                );
            }
        }
        let required = schema["required"].as_array();
        for argument in required.into_iter().flatten().filter_map(Value::as_str) {
            if arguments.get(argument).is_none() {
                bail!("Missing required argument: {argument}");
            }
        }
        Ok(arguments)
    }

    fn get(&self, name: &str) -> Option<&'a Value> {
        self.0?.get(name).filter(|value| !value.is_null())
    }

    /// A `string` argument.
    pub(crate) fn text(&self, name: &str) -> Option<Cow<'a, str>> {
        match self.get(name)? {
            Value::String(text) => Some(Cow::Borrowed(text)),
            Value::Number(number) => Some(Cow::Owned(number.to_string())),
            _ => None,
        }
    }

    /// An `integer` argument.
    pub(crate) fn number(&self, name: &str) -> Option<i64> {
        self.get(name)?.as_i64()
    }

    /// A `boolean` argument.
    pub(crate) fn flag(&self, name: &str) -> Option<bool> {
        self.get(name)?.as_bool()
    }
}

/// What `value` would have to be, if it is not what `property` asks for.
fn mismatch(property: &Value, value: &Value) -> Option<String> {
    if let Some(choices) = property["enum"].as_array() {
        let choices_text = choices.iter().map(shown).collect::<Vec<_>>().join(", ");
        return (!choices.contains(value)).then(|| format!("one of {choices_text}"));
    }
    let (fits, expected) = match property["type"].as_str()? {
        // A number can only mean its digits, as in `"id": 3`.
        "string" => (value.is_string() || value.is_number(), "text"),
        "boolean" => (value.is_boolean(), "true or false"),
        "integer" => {
            let least = property["minimum"].as_i64();
            let fits = value.as_i64().is_some_and(|n| least.is_none_or(|l| n >= l));
            return (!fits).then(|| match least {
                Some(least) => format!("a whole number from {least} up"),
                None => "a whole number".to_owned(),
            });
        }
        "number" => (value.is_number(), "a number"),
        "array" => (value.is_array(), "a list"),
        "object" => (value.is_object(), "an object"),
        _ => return None,
    };
    (!fits).then(|| expected.to_owned())
}

/// `value` as JSON, shortened.
fn shown(value: &Value) -> String {
    const MOST: usize = 40;
    let json = value.to_string();
    match json.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", &json[..end]),
        None => json,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool() -> Value {
        json!({
            "name": "traz_test",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "done": { "type": "boolean" },
                    "days": { "type": "integer" },
                    "files": { "type": "array" },
                    "state": { "type": "string", "enum": ["open", "done"] }
                },
                "required": ["id"]
            }
        })
    }

    fn error(arguments: Value) -> String {
        let params = json!({ "arguments": arguments });
        Arguments::check(&tool(), &params).unwrap_err().to_string()
    }

    #[test]
    fn right_arguments_can_be_read() {
        let params = json!({ "arguments": {
            "id": "n3", "done": true, "days": 3, "files": ["a"], "state": "open"
        }});
        let args = Arguments::check(&tool(), &params).unwrap();
        assert_eq!(args.text("id").as_deref(), Some("n3"));
        assert_eq!(args.flag("done"), Some(true));
        assert_eq!(args.number("days"), Some(3));
        // A number is read as text, and null means that it was not given.
        let params = json!({ "arguments": { "id": 3, "done": null } });
        let args = Arguments::check(&tool(), &params).unwrap();
        assert_eq!(args.text("id").as_deref(), Some("3"));
        assert_eq!(args.flag("done"), None);
        // Agents send this one to every tool.
        let params = json!({ "arguments": { "id": "n3", "format": "dense" } });
        assert!(Arguments::check(&tool(), &params).is_ok());
    }

    #[test]
    fn a_wrong_argument_is_named_with_what_is_right() {
        for (arguments, message) in [
            (
                json!({ "id": "n3", "body": "x" }),
                "traz_test has no argument \"body\". It takes: days, done, files, id, state.",
            ),
            (
                json!({ "id": "n3", "done": "yes" }),
                "Argument 'done' of traz_test must be true or false, not \"yes\".",
            ),
            (
                json!({ "id": "n3", "days": 1.5 }),
                "Argument 'days' of traz_test must be a whole number, not 1.5.",
            ),
            (
                json!({ "id": "n3", "files": "a.rs" }),
                "Argument 'files' of traz_test must be a list, not \"a.rs\".",
            ),
            (
                json!({ "id": "n3", "state": "closed" }),
                "Argument 'state' of traz_test must be one of \"open\", \"done\", not \"closed\".",
            ),
            (
                json!({ "id": ["n3"] }),
                "Argument 'id' of traz_test must be text, not [\"n3\"].",
            ),
            (json!({ "id": null }), "Missing required argument: id"),
            (json!(null), "Missing required argument: id"),
            (
                json!(["n3"]),
                "The arguments of traz_test must be a JSON object, not [\"n3\"].",
            ),
        ] {
            assert_eq!(error(arguments), message);
        }
        // What was sent can be long, or try to look like something else.
        let long = error(json!({ "x\nSaved": "", "id": "n3" }));
        assert!(long.contains("\"x\\nSaved\""), "{long}");
        let long = error(json!({ "id": "n3", "done": "é".repeat(500) }));
        assert!(long.chars().count() < 120, "{long}");
    }
}
