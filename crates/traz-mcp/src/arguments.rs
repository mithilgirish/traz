//! The arguments of a tool call, checked against the tool's own `inputSchema`.
//!
//! An agent that sends a wrong name or type is told so. Ignoring it would look
//! like success: `"done": "yes"` would leave a note open and still say "saved".
//! A value that can only mean one thing is accepted, because an agent cannot
//! always change how its client sends it.

use std::borrow::Cow;

use anyhow::{Result, bail};
use serde_json::{Map, Number, Value, json};

/// Arguments that an AI tool adds to every tool for its own use, and can pass on
/// to the server. They say nothing about the call, so they are no reason to
/// refuse it. The first one is from Gemini CLI, the others are from Antigravity.
const ADDED_BY_CLIENTS: [&str; 4] = [
    "wait_for_previous",
    "waitForPreviousTools",
    "toolSummary",
    "toolAction",
];

/// The arguments a tool was called with, as the types its schema asks for.
/// `null` counts as not given, and so does an empty text if it means nothing.
#[derive(Debug)]
pub(crate) struct Arguments {
    given: Map<String, Value>,
    ignored: Option<String>,
}

impl Arguments {
    /// The `arguments` in the `params` of a call to `tool`, which is the
    /// tool's entry in `tools/list`.
    pub(crate) fn check(tool: &Value, params: &Value) -> Result<Self> {
        let name = tool["name"].as_str().unwrap_or("This tool");
        let Some(given) = given(params) else {
            bail!(
                "The arguments of {name} must be a JSON object, not {}.",
                shown(&params["arguments"])
            );
        };
        let no_properties = Map::new();
        let schema = &tool["inputSchema"];
        let known = schema["properties"].as_object().unwrap_or(&no_properties);
        let unlisted = unlisted(name);
        let given = given.as_object().into_iter().flatten();
        let (given, unknown): (Vec<_>, Vec<_>) = given.partition(|(argument, _)| {
            known.contains_key(*argument) || unlisted.contains(&argument.as_str())
        });
        let unknown: Vec<&str> = unknown
            .into_iter()
            .map(|(argument, _)| argument.as_str())
            .filter(|argument| !ADDED_BY_CLIENTS.contains(argument))
            .collect();
        // There is nothing to get wrong if a tool takes no arguments, and Cursor
        // sends it a "random_string".
        let unknown = (!unknown.is_empty() && !known.is_empty())
            .then(|| format!("{name} has no {}. {}", named(&unknown), takes(known)));

        let given = typed(name, schema, known, given);
        // Without knowing what a wrong name was meant to say, nothing can be
        // saved or deleted. Reading does no harm, and another AI tool may add an
        // argument that is not known here to every call.
        if let Some(unknown) = &unknown
            && (given.is_err() || !only_reads(name))
        {
            bail!("{unknown}");
        }
        Ok(Self {
            given: given?,
            ignored: unknown,
        })
    }

    /// Which of the arguments the tool does not have, if it answers anyway.
    pub(crate) fn ignored(&self) -> Option<&str> {
        self.ignored.as_deref()
    }

    /// An argument that [`unlisted`] allows, as it was sent.
    pub(crate) fn raw(&self, name: &str) -> Option<&Value> {
        self.given.get(name)
    }

    /// A `string` argument as it was sent, which can be blank.
    pub(crate) fn text(&self, name: &str) -> Option<&str> {
        self.given.get(name)?.as_str()
    }

    /// A `string` argument, unless it is blank.
    pub(crate) fn words(&self, name: &str) -> Option<&str> {
        self.text(name).filter(|text| !text.trim().is_empty())
    }

    /// An `integer` argument.
    pub(crate) fn number(&self, name: &str) -> Option<i64> {
        self.given.get(name)?.as_i64()
    }

    /// A `boolean` argument.
    pub(crate) fn flag(&self, name: &str) -> Option<bool> {
        self.given.get(name)?.as_bool()
    }

    /// An `array` argument whose items are strings.
    pub(crate) fn texts(&self, name: &str) -> Option<Vec<String>> {
        let items = self.given.get(name)?.as_array()?;
        let texts = items.iter().filter_map(Value::as_str);
        Some(texts.map(str::to_owned).collect())
    }
}

/// The arguments in the `params` of a call, or `None` if they are no object. A
/// client can send the object as text, and none at all as `""` or `[]`.
pub(crate) fn given(params: &Value) -> Option<Cow<'_, Value>> {
    let arguments = params.get("arguments").unwrap_or(&Value::Null);
    if arguments.is_null() || is_blank(arguments) || *arguments == json!([]) {
        return Some(Cow::Owned(json!({})));
    }
    read(&json!({ "type": "object" }), arguments)
}

/// The `given` arguments of the tool `name` as the types that `known`, the
/// properties of its `schema`, ask for.
fn typed(
    name: &str,
    schema: &Value,
    known: &Map<String, Value>,
    given: Vec<(&String, &Value)>,
) -> Result<Map<String, Value>> {
    let mut arguments = Map::new();
    for (argument, value) in given {
        let read = match known.get(argument) {
            _ if value.is_null() => continue,
            None => Cow::Borrowed(value),
            Some(property) if says_nothing(argument, property, value) => continue,
            Some(property) => match read(property, value) {
                Some(read) => read,
                None => bail!(
                    "Argument '{argument}' of {name} must be {}, not {}.",
                    expected(property),
                    shown(value)
                ),
            },
        };
        arguments.insert(argument.clone(), read.into_owned());
    }
    let required = schema["required"].as_array();
    for argument in required.into_iter().flatten().filter_map(Value::as_str) {
        if arguments.get(argument).is_none_or(is_blank) {
            match known.get(argument).and_then(|p| p["description"].as_str()) {
                Some(about) => bail!(
                    "Missing required argument: {argument} ({}).",
                    about.trim_end_matches('.')
                ),
                None => bail!("Missing required argument: {argument}."),
            }
        }
    }
    Ok(arguments)
}

/// What a call to `tool` did not do if its arguments are wrong, so that the
/// agent knows. Empty for a tool that only reads.
pub(crate) fn nothing_changed(tool: &str) -> &'static str {
    match tool {
        "traz_add" | "traz_checkpoint" | "traz_save_note" => " Nothing was saved.",
        "traz_rollback" | "traz_rollup" | "traz_compress" | "traz_delete" => {
            " Nothing was deleted."
        }
        _ => "",
    }
}

pub(crate) fn only_reads(tool: &str) -> bool {
    nothing_changed(tool).is_empty()
}

/// What a client is told about a call of `tool`, as the `annotations` that MCP has
/// for it, so that it can ask the user only before the calls that need it.
///
/// Codex asks before it calls a tool that can change something, unless the tool
/// neither replaces nor deletes anything, and reaches nothing but its own data.
/// Where it cannot ask, as in `codex exec`, it does not call it.
pub(crate) fn marks(tool: &str) -> Value {
    if only_reads(tool) {
        return json!({ "readOnlyHint": true, "openWorldHint": false });
    }
    // `traz_save_note` can replace what the user wrote.
    let only_adds = matches!(tool, "traz_add" | "traz_checkpoint");
    json!({ "readOnlyHint": false, "destructiveHint": !only_adds, "openWorldHint": false })
}

/// Arguments that `tool` accepts although its schema does not have them.
fn unlisted(tool: &str) -> &'static [&'static str] {
    match tool {
        // Their own error explains why these cannot select another client.
        "traz_rollback" | "traz_rollup" => &["format", "tool", "target_tool"],
        // The server's instructions ask for format='dense' without saying which
        // tools have more than one format.
        _ => &["format"],
    }
}

fn is_blank(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.trim().is_empty())
}

/// Whether `value` is an empty text where no text is asked for. Some agents fill
/// in every argument, so that means "none".
///
/// Not for the two that can stop a delete: who sends `"dry_run": ""` may expect
/// that nothing is deleted.
fn says_nothing(argument: &str, property: &Value, value: &Value) -> bool {
    let takes_any_text = property["type"] == "string" && property["enum"].is_null();
    is_blank(value) && !takes_any_text && !["dry_run", "confirm"].contains(&argument)
}

/// `value` as the type that `property` asks for, or `None` if it is not one.
///
/// A client that does not know the schema can send everything as text: `"5"`,
/// `"true"`, `"[\"a.rs\"]"`. That is read as what it says.
fn read<'v>(property: &Value, value: &'v Value) -> Option<Cow<'v, Value>> {
    let kind = property["type"].as_str().unwrap_or_default();
    let read = match (kind, value) {
        ("string", Value::String(_))
        | ("boolean", Value::Bool(_))
        | ("object", Value::Object(_))
        | ("", _) => Cow::Borrowed(value),
        ("string", Value::Number(number)) => Cow::Owned(number.to_string().into()),
        ("integer", Value::Number(number)) => Cow::Owned(whole(number)?.into()),
        ("array", Value::Array(items)) => {
            let items = items.iter().map(|item| read(&property["items"], item));
            let items = items.map(|item| Some(item?.into_owned()));
            Cow::Owned(items.collect::<Option<Vec<_>>>()?.into())
        }
        ("boolean" | "integer" | "array" | "object", Value::String(text)) => {
            // An event is #27 in traz's own words.
            let text = match kind {
                "integer" => text.trim().trim_start_matches('#'),
                _ => text,
            };
            let json: Value = serde_json::from_str(text).ok()?;
            if json.is_string() {
                return None;
            }
            Cow::Owned(read(property, &json)?.into_owned())
        }
        _ => return None,
    };
    allowed(property, &read).then_some(read)
}

/// 5 and 5.0, but not 5.5.
fn whole(number: &Number) -> Option<i64> {
    let from_float = || {
        let float = number.as_f64()?;
        // Every whole number up to here has an exact float.
        (float.fract() == 0.0 && float.abs() < 9e15).then_some(float as i64)
    };
    number.as_i64().or_else(from_float)
}

/// Whether `value`, which has the right type, is one of the values that
/// `property` allows.
fn allowed(property: &Value, value: &Value) -> bool {
    let bound = |name: &str| property[name].as_i64();
    let number = value.as_i64();
    property["enum"]
        .as_array()
        .is_none_or(|choices| choices.contains(value))
        && number.is_none_or(|n| {
            bound("minimum").is_none_or(|least| n >= least)
                && bound("maximum").is_none_or(|most| n <= most)
        })
}

/// What `property` asks for, in words.
fn expected(property: &Value) -> String {
    if let Some(choices) = property["enum"].as_array() {
        let choices: Vec<String> = choices.iter().map(shown).collect();
        return format!("one of {}", choices.join(", "));
    }
    match property["type"].as_str().unwrap_or_default() {
        "string" => "text".to_owned(),
        "boolean" => "true or false".to_owned(),
        "integer" => {
            let bound = |name: &str| property[name].as_i64();
            match (bound("minimum"), bound("maximum")) {
                (Some(least), Some(most)) => format!("a whole number from {least} to {most}"),
                (Some(least), None) => format!("a whole number from {least} up"),
                _ => "a whole number".to_owned(),
            }
        }
        "array" => "a list such as [\"src/a.rs\", \"src/b.rs\"]".to_owned(),
        kind => kind.to_owned(),
    }
}

/// `argument "a"`, or `arguments "a", "b" and 3 more`.
fn named(arguments: &[&str]) -> String {
    const MOST: usize = 5;
    let quoted = arguments.iter().take(MOST).map(|&a| shown(&Value::from(a)));
    let quoted = quoted.collect::<Vec<_>>().join(", ");
    match arguments.len() {
        1 => format!("argument {quoted}"),
        2..=MOST => format!("arguments {quoted}"),
        n => format!("arguments {quoted} and {} more", n - MOST),
    }
}

fn takes(known: &Map<String, Value>) -> String {
    let known: Vec<&str> = known.keys().map(String::as_str).collect();
    format!("It takes: {}.", known.join(", "))
}

/// `value` as JSON, shortened.
fn shown(value: &Value) -> String {
    const MOST: usize = 40;
    // Only the start is needed, and a patch can have megabytes.
    let value = match value {
        Value::String(text) => {
            Cow::Owned(Value::from(text.chars().take(MOST + 1).collect::<String>()))
        }
        _ => Cow::Borrowed(value),
    };
    let json = value.to_string();
    match json.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", &json[..end]),
        None => json,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool() -> Value {
        json!({
            "name": "traz_add",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "done": { "type": "boolean" },
                    "days": { "type": "integer", "minimum": 1, "maximum": 30 },
                    "files": { "type": "array", "items": { "type": "string" } },
                    "state": { "type": "string", "enum": ["open", "done"] }
                },
                "required": ["id"]
            }
        })
    }

    fn check(arguments: Value) -> Result<Arguments> {
        Arguments::check(&tool(), &json!({ "arguments": arguments }))
    }

    fn error(arguments: Value) -> String {
        check(arguments).unwrap_err().to_string()
    }

    #[test]
    fn right_arguments_can_be_read() {
        let args = check(json!({
            "id": "n3", "done": true, "days": 3, "files": ["a", "b"], "state": "open"
        }))
        .unwrap();
        assert_eq!(args.text("id"), Some("n3"));
        assert_eq!(args.flag("done"), Some(true));
        assert_eq!(args.number("days"), Some(3));
        assert_eq!(args.texts("files").unwrap(), ["a", "b"]);
        assert_eq!(args.text("state"), Some("open"));
        // Null means that it was not given.
        let args = check(json!({ "id": "n3", "done": null, "files": null })).unwrap();
        assert_eq!(args.flag("done"), None);
        assert_eq!(args.texts("files"), None);
    }

    #[test]
    fn a_value_that_can_only_mean_one_thing_is_accepted() {
        // Everything as text.
        let args = check(json!({
            "id": 3, "done": "true", "days": " 7 ", "files": "[\"a b.rs\", 5]"
        }))
        .unwrap();
        assert_eq!(args.text("id"), Some("3"));
        assert_eq!(args.flag("done"), Some(true));
        assert_eq!(args.number("days"), Some(7));
        assert_eq!(args.texts("files").unwrap(), ["a b.rs", "5"]);
        for days in [json!(7.0), json!("7.0"), json!("#7")] {
            let args = check(json!({ "id": "n3", "days": days })).unwrap();
            assert_eq!(args.number("days"), Some(7));
        }
        // Text stays as it is, even if it looks like something else.
        for id in ["true", "[1]", "5", " x "] {
            assert_eq!(check(json!({ "id": id })).unwrap().text("id"), Some(id));
        }
        let args = check(json!("{\"id\": \"n3\"}")).unwrap();
        assert_eq!(args.text("id"), Some("n3"));
    }

    #[test]
    fn a_wrong_argument_is_named_with_what_is_right() {
        for (arguments, message) in [
            (
                json!({ "id": "n3", "body": "x" }),
                "traz_add has no argument \"body\". It takes: days, done, files, id, state.",
            ),
            (
                json!({ "Id": null, "text": "x" }),
                "traz_add has no arguments \"Id\", \"text\". It takes: days, done, files, id, \
                 state.",
            ),
            (
                json!({ "a": 1, "b": 1, "c": 1, "d": 1, "e": 1, "f": 1, "g": 1 }),
                "traz_add has no arguments \"a\", \"b\", \"c\", \"d\", \"e\" and 2 more. It \
                 takes: days, done, files, id, state.",
            ),
            (
                json!({ "id": "n3", "done": "yes" }),
                "Argument 'done' of traz_add must be true or false, not \"yes\".",
            ),
            (
                json!({ "id": "n3", "done": 1 }),
                "Argument 'done' of traz_add must be true or false, not 1.",
            ),
            (
                json!({ "id": "n3", "days": 1.5 }),
                "Argument 'days' of traz_add must be a whole number from 1 to 30, not 1.5.",
            ),
            (
                json!({ "id": "n3", "days": 31 }),
                "Argument 'days' of traz_add must be a whole number from 1 to 30, not 31.",
            ),
            (
                json!({ "id": "n3", "days": "0" }),
                "Argument 'days' of traz_add must be a whole number from 1 to 30, not \"0\".",
            ),
            (
                json!({ "id": "n3", "days": u64::MAX }),
                "Argument 'days' of traz_add must be a whole number from 1 to 30, not \
                 18446744073709551615.",
            ),
            (
                json!({ "id": "n3", "files": "a.rs" }),
                "Argument 'files' of traz_add must be a list such as [\"src/a.rs\", \
                 \"src/b.rs\"], not \"a.rs\".",
            ),
            (
                json!({ "id": "n3", "files": [{ "path": "a.rs" }] }),
                "Argument 'files' of traz_add must be a list such as [\"src/a.rs\", \
                 \"src/b.rs\"], not [{\"path\":\"a.rs\"}].",
            ),
            (
                json!({ "id": "n3", "state": "closed" }),
                "Argument 'state' of traz_add must be one of \"open\", \"done\", not \"closed\".",
            ),
            (
                json!({ "id": ["n3"] }),
                "Argument 'id' of traz_add must be text, not [\"n3\"].",
            ),
            (json!({ "id": null }), "Missing required argument: id."),
            (json!({ "id": " " }), "Missing required argument: id."),
            (json!(null), "Missing required argument: id."),
            (
                json!(["n3"]),
                "The arguments of traz_add must be a JSON object, not [\"n3\"].",
            ),
            (
                json!("n3"),
                "The arguments of traz_add must be a JSON object, not \"n3\".",
            ),
        ] {
            assert_eq!(error(arguments), message);
        }
        // What was sent can be long, or try to look like something else.
        let long = error(json!({ "x\nSaved": "", "id": "n3" }));
        assert!(long.contains("\"x\\nSaved\""), "{long}");
        for done in ["é".repeat(500), "\"".repeat(500), "x".repeat(5_000_000)] {
            let long = error(json!({ "id": "n3", "done": done }));
            assert!(long.chars().count() < 120, "{long}");
        }
    }

    /// Some agents fill in every argument.
    #[test]
    fn an_empty_text_means_none_where_no_text_is_asked_for() {
        for nothing in ["", " "] {
            let args = check(json!({
                "id": "n3", "done": nothing, "days": nothing, "files": nothing, "state": nothing
            }))
            .unwrap();
            assert_eq!(args.flag("done"), None);
            assert_eq!(args.number("days"), None);
            assert_eq!(args.texts("files"), None);
            assert_eq!(args.text("state"), None);
        }
        // Any text can be an answer. The tool decides about an empty one.
        let mut tool = tool();
        tool["inputSchema"]["required"] = json!([]);
        let args = Arguments::check(&tool, &json!({ "arguments": { "id": " " } })).unwrap();
        assert_eq!((args.text("id"), args.words("id")), (Some(" "), None));
        // No arguments at all.
        for none in [json!(null), json!(""), json!(" "), json!([]), json!("{}")] {
            let args = Arguments::check(&tool, &json!({ "arguments": none })).unwrap();
            assert!(args.given.is_empty(), "{none}");
        }
        // Nobody can tell what this was meant to delete.
        for name in ["dry_run", "confirm"] {
            tool["inputSchema"]["properties"][name] = json!({ "type": "boolean" });
            let error = Arguments::check(&tool, &json!({ "arguments": { name: "" } }));
            let error = error.unwrap_err().to_string();
            assert!(
                error.ends_with("must be true or false, not \"\"."),
                "{error}"
            );
        }
    }

    #[test]
    fn what_ai_tools_add_to_every_call_is_dropped() {
        for name in ["traz_add", "traz_rollback", "traz_recent"] {
            let mut tool = tool();
            tool["name"] = json!(name);
            let arguments = json!({
                "id": "n3", "wait_for_previous": true, "waitForPreviousTools": false,
                "toolSummary": "x", "toolAction": "y"
            });
            let args = Arguments::check(&tool, &json!({ "arguments": arguments })).unwrap();
            assert_eq!(args.given.len(), 1, "{args:?}");
            assert_eq!(args.ignored(), None);
        }
    }

    #[test]
    fn an_unknown_argument_does_not_stop_a_tool_that_only_reads() {
        let mut tool = tool();
        tool["name"] = json!("traz_notes");
        let check = |arguments| Arguments::check(&tool, &json!({ "arguments": arguments }));
        let unknown =
            "traz_notes has no argument \"body\". It takes: days, done, files, id, state.";
        let args = check(json!({ "id": "n3", "body": "x" })).unwrap();
        assert_eq!(args.ignored(), Some(unknown));
        assert_eq!(args.raw("body"), None);
        // It may be what is missing.
        let error = check(json!({ "body": "n3" })).unwrap_err();
        assert_eq!(error.to_string(), unknown);

        tool["inputSchema"] = json!({ "type": "object", "properties": {} });
        let cursor = json!({ "arguments": { "random_string": "x" } });
        let args = Arguments::check(&tool, &cursor).unwrap();
        assert_eq!(args.ignored(), None);
    }

    #[test]
    fn a_missing_argument_is_described() {
        let mut tool = tool();
        tool["inputSchema"]["properties"]["id"]["description"] = json!("The note, such as n3.");
        let error = Arguments::check(&tool, &json!({})).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Missing required argument: id (The note, such as n3)."
        );
    }

    #[test]
    fn format_is_never_unknown() {
        let args = check(json!({ "id": "n3", "format": "dense" })).unwrap();
        assert_eq!(args.text("format"), Some("dense"));
    }
}
