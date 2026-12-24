//! The tools for one event: `traz_show` returns all but a long patch, and
//! `traz_diff` the patch, both short enough for an agent's context.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use traz_core::diff::{self, FileDiff};
use traz_core::{Event, estimate_tokens};
use traz_db::Db;

use crate::arguments::Arguments;
use crate::server::truncate_on_char_boundary;

/// The longest patch that `traz_show` includes, in tokens.
const SHOW_PATCH: usize = 1000;

/// Most files that `traz_show` lists.
const SHOW_FILES: usize = 100;

/// What `traz_diff` returns at most, unless the agent says otherwise. Claude
/// Code warns about answers of more than 10,000 tokens.
const DIFF_TOKENS: usize = 8000;

pub(crate) fn definitions() -> [Value; 2] {
    [
        json!({
            "name": "traz_show",
            "description": "Show one event by its ID: the whole summary, its metadata, and the files with their changed lines. A long code change is left out: get it with traz_diff.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "The ID of the event to view" }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "traz_diff",
            "description": "Show the code change (patch) recorded with an event. Of a long one, it returns as many files as fit and lists the others with their size: ask for those with 'file'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "The ID of the event" },
                    "file": { "type": "string", "description": "Only this file or folder, as in the file list of traz_show. The end of a path is enough, such as main.rs" },
                    "max_tokens": { "type": "integer", "minimum": 1, "description": format!("Token budget (default {DIFF_TOKENS})") }
                },
                "required": ["id"]
            }
        }),
    ]
}

/// The longest title that [`reference`] shows whole, in bytes.
const TITLE: usize = 100;

/// An event as another one names it: `#5 Use SQLite`.
pub(crate) fn reference(event: &Event) -> String {
    let title = traz_core::note::one_line(&event.title);
    let short = truncate_on_char_boundary(&title, TITLE);
    let more = if short.len() < title.len() { "…" } else { "" };
    format!("#{} {short}{more}", event.id.unwrap_or_default())
}

/// The answer of `traz_show`: the event, and which one it replaces or is
/// replaced by.
pub(crate) async fn event(db: &Db, mut event: Event) -> Result<String> {
    #[derive(serde::Serialize)]
    struct Shown {
        #[serde(flatten)]
        event: Event,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        superseded_by: Vec<String>,
    }
    let (older, newer) = db.superseded(&event).await?;
    if event.supersedes.is_some() {
        event.supersedes = Some(match older {
            Some(older) => reference(&older),
            None => "an event that was deleted".to_owned(),
        });
    }
    Ok(serde_json::to_string_pretty(&Shown {
        event: without_long_patch(event),
        superseded_by: newer.iter().map(reference).collect(),
    })?)
}

/// `event` with the changed lines of each file in its file list, which stands
/// for the patch if that is long.
fn without_long_patch(mut event: Event) -> Event {
    if let Some(patch) = event.diff.take() {
        let parts = diff::split(&patch);
        let mut files = event.files.take().unwrap_or_default();
        for part in parts.iter().filter(|part| !part.path.is_empty()) {
            match files.iter_mut().find(|f| diff::unquoted(f) == part.path) {
                Some(file) => *file = part.to_string(),
                None => files.push(part.to_string()),
            }
        }
        event.files = Some(files);

        let tokens = estimate_tokens(&patch);
        event.diff = Some(if tokens <= SHOW_PATCH {
            patch
        } else {
            let last = parts.last().map(|part| &*part.path).unwrap_or_default();
            let cut = match diff::is_cut(&patch) {
                true => format!(
                    " Only the start of the change was recorded: {last} and the files \
                     without numbers can have more changes."
                ),
                false => String::new(),
            };
            format!(
                "Left out, because it has about {tokens} tokens. traz_diff returns it; \
                 with 'file', only the part for one file.{cut}"
            )
        });
    }
    if let Some(files) = event.files.as_mut().filter(|f| f.len() > SHOW_FILES) {
        let more = files.len() - SHOW_FILES;
        files.truncate(SHOW_FILES);
        files.push(format!("... and {more} more files"));
    }
    event
}

/// The answer of `traz_diff`.
pub(crate) async fn diff(db: &Db, args: &Arguments) -> Result<String> {
    let id = args.number("id").context("Missing required argument: id")?;
    let max_tokens = args.number("max_tokens").map(usize::try_from);
    let max_tokens = max_tokens.transpose()?.unwrap_or(DIFF_TOKENS);

    let Some(event) = db.get_event(id).await? else {
        bail!("Event {id} not found.");
    };
    let Some(patch) = event.diff else {
        return Ok("This event has no associated code diff.".to_owned());
    };
    let files = diff::split(&patch);
    let Some(wanted) = args.words("file") else {
        if estimate_tokens(&patch) <= max_tokens {
            return Ok(patch);
        }
        return Ok(shorten(&files.iter().collect::<Vec<_>>(), id, max_tokens));
    };
    let wanted_files = diff::matching(&files, wanted);
    if wanted_files.is_empty() {
        let names: Vec<String> = files.iter().map(FileDiff::to_string).collect();
        let more = names.len().saturating_sub(SHOW_FILES);
        let cut = match diff::is_cut(&patch) {
            true => " Only its start was recorded.",
            false => "",
        };
        bail!(
            "The change of event {id} has no file {wanted}.{cut} It has:\n{}{}",
            names[..names.len() - more].join("\n"),
            match more {
                0 => String::new(),
                _ => format!("\n... and {more} more files"),
            }
        );
    }
    let patch: String = wanted_files.iter().map(|file| file.patch).collect();
    if estimate_tokens(&patch) <= max_tokens {
        return Ok(patch);
    }
    Ok(shorten(&wanted_files, id, max_tokens))
}

/// As much of `files` as fits, and what to do for the rest. A single file is
/// cut at the end of a line. Of several, the smallest come first, because that
/// shows the most of them.
fn shorten(files: &[&FileDiff], id: i64, max_tokens: usize) -> String {
    if let [file] = files {
        let total = file.patch.lines().count();
        let all = estimate_tokens(file.patch);
        let cut = |lines: usize| {
            let shown: String = file.patch.split_inclusive('\n').take(lines).collect();
            format!(
                "{shown}\n(The first {lines} of {total} lines. For all of them, call \
                 traz_diff with max_tokens {all}.)"
            )
        };
        let fits = |lines: usize| estimate_tokens(&cut(lines)) <= max_tokens;
        return cut(partition_point(total, fits));
    }

    let mut by_size: Vec<usize> = (0..files.len()).collect();
    by_size.sort_by_key(|&i| files[i].patch.len());
    // The answer with the `count` smallest files, and with `named` of the
    // others in the list.
    let answer = |count: usize, named: usize| {
        let mut shown = by_size[..count].to_vec();
        shown.sort_unstable();
        let mut left_out = by_size[count..].to_vec();
        left_out.sort_unstable();
        let mut text: String = shown.iter().map(|&i| files[i].patch).collect();
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "({} of {} files are left out. Get one with traz_diff, id {id} and 'file':\n",
            left_out.len(),
            files.len()
        ));
        for &i in left_out.iter().take(named) {
            let tokens = estimate_tokens(files[i].patch);
            text.push_str(&format!("{}, {tokens} tokens\n", files[i]));
        }
        if named < left_out.len() {
            text.push_str(&format!("... and {} more\n", left_out.len() - named));
        }
        text.push(')');
        text
    };
    let fits = |text: String| estimate_tokens(&text) <= max_tokens;
    // All files together do not fit, so at least one is left out.
    let most = files.len() - 1;
    let count = partition_point(most, |count| fits(answer(count, files.len() - count)));
    let named = match count {
        // Maybe not even all of their names fit.
        0 => partition_point(files.len(), |named| fits(answer(0, named))),
        _ => files.len() - count,
    };
    answer(count, named)
}

/// The largest number up to `most` for which `fits`, or 0. A larger number
/// never fits where a smaller one does not.
fn partition_point(most: usize, fits: impl Fn(usize) -> bool) -> usize {
    let (mut low, mut high) = (0, most);
    while low < high {
        let middle = (low + high).div_ceil(2);
        if fits(middle) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A patch with a file for each of `files`, a name and its added lines.
    fn patch(files: &[(&str, usize)]) -> String {
        files
            .iter()
            .map(|(name, lines)| {
                let added: String = (0..*lines)
                    .map(|i| format!("+    let value_{i} = {i};\n"))
                    .collect();
                format!(
                    "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n\
                     @@ -0,0 +1,{lines} @@\n{added}"
                )
            })
            .collect()
    }

    fn event(event: Event) -> Result<String> {
        Ok(serde_json::to_string_pretty(&without_long_patch(event))?)
    }

    fn event_with(diff: String, files: &[&str]) -> Event {
        let [tool, kind, title] = ["git", "commit", "a commit"].map(String::from);
        let files = files.iter().map(|f| f.to_string()).collect();
        Event::new(tool, kind, title, None, Some(files), None).with_diff(diff)
    }

    async fn ask(diff: String, arguments: Value) -> Result<String> {
        let dir = tempfile::tempdir()?;
        let db = Db::open(&dir.path().join("traz.db")).await?;
        let id = db.insert_event(&event_with(diff, &[])).await?;
        let mut arguments = arguments;
        arguments["id"] = json!(id);
        let [_, tool] = definitions();
        let args = Arguments::check(&tool, &json!({ "arguments": arguments }))?;
        super::diff(&db, &args).await
    }

    #[test]
    fn show_includes_a_short_patch() {
        let small = patch(&[("src/a.rs", 3), ("b.rs", 1)]);
        let text = event(event_with(small.clone(), &["src/a.rs", "notes.txt"])).unwrap();
        let shown: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(shown["diff"], small);
        assert_eq!(
            shown["files"],
            json!(["src/a.rs +3 -0", "notes.txt", "b.rs +1 -0"])
        );
        assert_eq!(shown["title"], "a commit");
    }

    #[test]
    fn show_leaves_a_long_patch_out() {
        let long = patch(&[("src/a.rs", 900), ("b.rs", 1)]);
        let text = event(event_with(long, &["src/a.rs", "b.rs"])).unwrap();
        let shown: Value = serde_json::from_str(&text).unwrap();
        let instead = shown["diff"].as_str().unwrap();
        assert!(instead.contains("traz_diff"), "{instead}");
        assert_eq!(shown["files"], json!(["src/a.rs +900 -0", "b.rs +1 -0"]));
        assert!(estimate_tokens(&text) < 200, "{text}");
    }

    #[test]
    fn show_lists_a_hundred_files() {
        let names: Vec<String> = (0..250).map(|i| format!("src/{i}.rs")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let text = event(event_with(String::new(), &names)).unwrap();
        assert!(text.contains("src/99.rs") && !text.contains("src/100.rs"));
        assert!(text.contains("... and 150 more files"), "{text}");
    }

    #[tokio::test]
    async fn diff_returns_all_that_fits_and_names_the_rest() {
        let files = [
            ("a.rs", 5),
            ("big.rs", 2000),
            ("c.rs", 8),
            ("large.rs", 900),
        ];
        let all = patch(&files);
        assert_eq!(
            ask(patch(&files[..1]), json!({})).await.unwrap(),
            patch(&files[..1])
        );
        let unlimited = json!({ "max_tokens": 1_000_000 });
        assert_eq!(ask(all.clone(), unlimited).await.unwrap(), all);

        let text = ask(all.clone(), json!({})).await.unwrap();
        // The biggest is left out, the others keep their order.
        let start = patch(&[files[0], files[2], files[3]]);
        assert!(text.starts_with(&start), "{text}");
        assert!(text.contains("\n(1 of 4 files are left out."), "{text}");
        assert!(text.contains("\nbig.rs +2000 -0, "), "{text}");

        for max_tokens in [80, 150, 400, 2000, 8000, 12_000] {
            let arguments = json!({ "max_tokens": max_tokens });
            let text = ask(all.clone(), arguments).await.unwrap();
            let tokens = estimate_tokens(&text);
            assert!(tokens <= max_tokens, "{tokens} of {max_tokens}: {text}");
            assert!(text.contains("files are left out"), "{text}");
        }
        // With a tiny budget, not even the names fit.
        let text = ask(all, json!({ "max_tokens": 1 })).await.unwrap();
        assert!(text.contains("... and 4 more"), "{text}");
    }

    #[tokio::test]
    async fn diff_returns_one_file() {
        let files = [
            ("crates/a/lib.rs", 5),
            ("crates/b/lib.rs", 3),
            ("big.rs", 2000),
        ];
        let all = patch(&files);
        let ask = |arguments| ask(all.clone(), arguments);
        let text = ask(json!({ "file": "b/lib.rs" })).await.unwrap();
        assert_eq!(text, patch(&files[1..2]));
        let text = ask(json!({ "file": "crates" })).await.unwrap();
        assert_eq!(text, patch(&files[..2]));

        // One that is too long is cut, and says so.
        let text = ask(json!({ "file": "big.rs", "max_tokens": 500 }))
            .await
            .unwrap();
        assert!(estimate_tokens(&text) <= 500, "{text}");
        assert!(estimate_tokens(&text) > 480, "{text}");
        assert!(text.contains(" of 2004 lines. For all of them"), "{text}");
        let all_of_it = text.rsplit("max_tokens ").next().unwrap();
        let all_of_it: usize = all_of_it.trim_end_matches(".)").parse().unwrap();
        let arguments = json!({ "file": "big.rs", "max_tokens": all_of_it });
        assert_eq!(ask(arguments).await.unwrap(), patch(&files[2..]));

        let error = ask(json!({ "file": "c.rs" })).await.unwrap_err();
        let error = error.to_string();
        assert!(error.contains("has no file c.rs"), "{error}");
        assert!(error.contains("crates/a/lib.rs +5 -0\n"), "{error}");
    }

    /// Agents save any text as a diff.
    #[tokio::test]
    async fn diff_shortens_a_text_that_is_no_patch() {
        let text = "Renamed the setting.\n".repeat(50);
        let answer = ask(text.clone(), json!({ "max_tokens": 80 }))
            .await
            .unwrap();
        assert!(answer.starts_with("Renamed the setting.\n"), "{answer}");
        assert!(answer.contains(" of 50 lines."), "{answer}");
        assert_eq!(ask(text.clone(), json!({})).await.unwrap(), text);
    }

    #[tokio::test]
    async fn an_empty_file_name_means_all_files() {
        let all = patch(&[("a.rs", 5), ("b.rs", 3)]);
        for file in ["", " "] {
            let answer = ask(all.clone(), json!({ "file": file })).await;
            assert_eq!(answer.unwrap(), all);
        }
    }

    /// Of many small files, as many as fit, without trying each number.
    #[tokio::test]
    async fn diff_shortens_thousands_of_small_files() {
        let names: Vec<String> = (0..8000).map(|i| format!("src/{i}.rs")).collect();
        let files: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 1)).collect();
        let budget = json!({ "max_tokens": 100_000 });
        let answer = ask(patch(&files), budget).await.unwrap();
        let tokens = estimate_tokens(&answer);
        assert!((99_900..=100_000).contains(&tokens), "{tokens}");
        assert!(answer.contains(" of 8000 files are left out."));
        assert!(answer.starts_with("diff --git a/src/0.rs"));
    }

    /// The end of a very big commit is not recorded.
    #[tokio::test]
    async fn a_change_that_was_cut_says_so() {
        let cut = patch(&[("a.rs", 3), ("b.rs", 900)]) + diff::CUT;
        let recorded = event_with(cut.clone(), &["a.rs", "b.rs", "c.rs"]);
        let shown: Value = serde_json::from_str(&event(recorded).unwrap()).unwrap();
        assert_eq!(shown["files"][2], "c.rs");
        let instead = shown["diff"].as_str().unwrap();
        assert!(
            instead.contains("recorded: b.rs and the files without"),
            "{instead}"
        );
        let error = ask(cut, json!({ "file": "c.rs" })).await.unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains("no file c.rs. Only its start was"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn diff_says_what_is_wrong_with_its_arguments() {
        for (arguments, expected) in [
            (json!({ "max_tokens": "all" }), "must be a whole number"),
            (
                json!({ "max_tokens": 0 }),
                "must be a whole number from 1 up, not 0.",
            ),
        ] {
            let error = ask(String::new(), arguments).await.unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }
}
