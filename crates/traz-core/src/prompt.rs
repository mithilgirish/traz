//! The prompts that a person gave an AI agent, each with where it was given and
//! a short form of the reply.
//!
//! They record a chat, not the work, so they are kept apart from the timeline
//! and shown only on request. Each has a number that is never reused, written
//! `p12`, so anyone can point to it.

use std::borrow::Cow;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::note::one_line;
use crate::redact::{sanitize_text, strip_controls};

/// Longest reply that is kept, in characters.
pub const MAX_REPLY: usize = 600;

/// The end of a reply that was cut.
const CUT: &str = " …";

/// What stands between the two replies that a prompt can have.
const LATER: &str = "\n\n[later]\n";

/// A prompt, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    /// The number in `p12`.
    pub id: i64,
    pub uuid: String,
    /// The agent it was given to, such as `claude-code`.
    pub tool: String,
    /// The chat it belongs to, by the agent's own ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The git branch and commit that were checked out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub text: String,
    /// The start of the agent's last message, or of two (see [`with_reply`]).
    /// `None` while the agent works, and for good if it was interrupted or
    /// another prompt came before the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    /// The files that the agent edited, and the events that hold the changes.
    pub files: Vec<String>,
    pub events: Vec<i64>,
    pub asked_at: DateTime<Utc>,
    /// When the reply or anything else that came of it was last added.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<DateTime<Utc>>,
}

impl Prompt {
    /// The prompt's number as people and agents write it: `p12`.
    pub fn label(&self) -> String {
        prompt_label(self.id)
    }

    /// The first line that says something, for lists.
    pub fn title(&self) -> String {
        first_words(&self.text)
    }

    /// The same for the latest reply, which is usually Markdown.
    pub fn reply_title(&self) -> Option<String> {
        let reply = self.reply.as_deref()?;
        let latest = reply.split_once(LATER).map_or(reply, |(_, latest)| latest);
        Some(first_words(&latest.replace("**", "")))
    }

    /// Where the prompt was given, such as `main at 3f9a2c1`.
    pub fn place(&self) -> Option<String> {
        // Off a branch, the stored name is a description with spaces.
        let branch = self.branch.as_deref().filter(|name| !name.contains(' '));
        match (branch, self.commit.as_deref()) {
            (Some(branch), Some(commit)) => Some(format!("{branch} at {commit}")),
            (branch, commit) => branch.or(commit).map(str::to_owned),
        }
    }

    /// Whether every word of `query` is in the prompt, the reply, the branch or
    /// the name of a file, in any order and whatever the case. An empty query
    /// matches every prompt.
    pub fn matches(&self, query: &str) -> bool {
        if query.trim().is_empty() {
            return true;
        }
        let about = [self.reply.as_deref(), self.branch.as_deref()];
        let mut words = vec![self.text.as_str()];
        words.extend(about.into_iter().flatten());
        words.extend(self.files.iter().map(String::as_str));
        let words = words.join("\n").to_lowercase();
        let label = self.label();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| word == label || words.contains(word))
    }

    /// Make the prompt safe to show, as [`crate::redact::sanitize_event`] does
    /// for events.
    pub fn sanitize(&mut self) {
        let reply = self.reply.iter_mut();
        for text in std::iter::once(&mut self.text).chain(reply) {
            if let Cow::Owned(clean) = sanitize_text(text) {
                *text = clean;
            }
        }
        // A line break in one of these could fake an entry of a list.
        let names = [&mut self.branch, &mut self.commit].into_iter().flatten();
        for name in std::iter::once(&mut self.tool)
            .chain(names)
            .chain(&mut self.files)
        {
            *name = one_line(&strip_controls(name));
        }
    }
}

/// `p12` for prompt 12.
pub fn prompt_label(id: i64) -> String {
    format!("p{id}")
}

/// The number in `p12`, `P12` or plain `12`; `None` for anything else.
pub fn parse_prompt_id(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.strip_prefix(['p', 'P']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|id| *id > 0)
}

/// The start of an agent's message, at most [`MAX_REPLY`] characters, cut after
/// a line, a sentence or at least a word. Agents say what matters first.
pub fn short_reply(message: &str) -> String {
    let message = message.trim();
    let Some((end, _)) = message.char_indices().nth(MAX_REPLY) else {
        return message.to_owned();
    };
    let start = &message[..end];
    let sentence = |mark: &str| start.rfind(mark).map(|at| at + 1);
    let cut = [
        start.rfind('\n'),
        [". ", "! ", "? "].into_iter().filter_map(sentence).max(),
        start.rfind(char::is_whitespace),
    ];
    // Not so early that most of the space stays empty.
    let cut = cut.into_iter().flatten().find(|cut| *cut > end / 2);
    format!("{}{CUT}", start[..cut.unwrap_or(end)].trim_end())
}

/// What to keep of the replies to a prompt that had `old` and now gets the
/// short reply `new`.
///
/// An agent often stops more than once for a prompt: with a report while the
/// tests still run, with "I'll wait", with the outcome when a background task
/// has ended. So the latest reply is kept, and of those before it the one that
/// says most, or the later one of two that were cut.
pub fn with_reply(old: Option<&str>, new: &str) -> String {
    let size = |reply: &str| match reply.ends_with(CUT) {
        true => usize::MAX,
        false => reply.chars().count(),
    };
    let before = old.map(|old| match old.split_once(LATER) {
        Some((first, latest)) if size(latest) >= size(first) => latest,
        Some((first, _)) => first,
        None => old,
    });
    match before {
        Some(before) if before != new => format!("{before}{LATER}{new}"),
        _ => new.to_owned(),
    }
}

/// `line` without its `<…>` markup.
pub fn strip_tags(line: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in line.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// The first line of `text` with a letter or a digit, on one line and without
/// the marks of a heading or a list. Of a slash command, its name.
pub fn first_words(text: &str) -> String {
    let line = text
        .lines()
        .map(|line| match line.trim_start().starts_with('<') {
            true => strip_tags(line),
            false => line.trim().to_owned(),
        })
        .find(|line| line != "[pasted]" && line.contains(char::is_alphanumeric))
        .unwrap_or_else(|| text.to_owned());
    one_line(line.trim_start_matches(['#', '-', '*', '>', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(text: &str) -> Prompt {
        Prompt {
            id: 12,
            uuid: "u".into(),
            tool: "claude-code".into(),
            session_id: None,
            branch: Some("feature/login".into()),
            commit: None,
            text: text.into(),
            reply: Some("**Done.** The clock is read once.".into()),
            files: vec!["src/clock.rs".into()],
            events: vec![],
            asked_at: Utc::now(),
            answered_at: None,
        }
    }

    #[test]
    fn a_label_can_be_read_back() {
        for text in ["p12", "P12", " 12 "] {
            assert_eq!(parse_prompt_id(text), Some(12));
        }
        assert_eq!(prompt("x").label(), "p12");
        for text in ["", "p", "p0", "n12", "p-1", "p1.5", "#12", "12p"] {
            assert_eq!(parse_prompt_id(text), None, "{text}");
        }
    }

    #[test]
    fn a_prompt_is_found_by_words_from_all_of_it() {
        let prompt = prompt("Why does the LOGIN test fail?");
        for query in [
            "",
            "login fail",
            "clock once",
            "feature/login",
            "clock.rs",
            "p12",
        ] {
            assert!(prompt.matches(query), "{query}");
        }
        for query in ["login redis", "p1", "claude"] {
            assert!(!prompt.matches(query), "{query}");
        }
    }

    #[test]
    fn a_title_is_the_first_line_with_words() {
        for (text, title) in [
            ("fix it\nplease", "fix it"),
            ("\n\n  ## Plan  for \t today\n- a", "Plan for today"),
            ("[pasted]\nerror: no such file", "error: no such file"),
            ("---\n???\nyes", "yes"),
            ("???", "???"),
            ("你好\nx", "你好"),
            ("<command-name>/review</command-name>\n42", "/review"),
            ("return Vec<String> here", "return Vec<String> here"),
        ] {
            assert_eq!(prompt(text).title(), title);
        }
        let reply = prompt("x").reply_title();
        assert_eq!(reply.as_deref(), Some("Done. The clock is read once."));
    }

    #[test]
    fn a_place_is_a_branch_and_a_commit() {
        let mut prompt = prompt("x");
        assert_eq!(prompt.place().as_deref(), Some("feature/login"));
        prompt.commit = Some("3f9a2c1".into());
        assert_eq!(prompt.place().as_deref(), Some("feature/login at 3f9a2c1"));
        prompt.branch = Some("(detached at 3f9a2c1d)".into());
        assert_eq!(prompt.place().as_deref(), Some("3f9a2c1"));
        prompt.commit = None;
        assert_eq!(prompt.place(), None);
    }

    #[test]
    fn a_long_reply_is_cut_where_it_reads_well() {
        assert_eq!(short_reply("  Done.\n"), "Done.");
        let exact = "x".repeat(MAX_REPLY);
        assert_eq!(short_reply(&exact), exact);

        let words = "word ".repeat(300);
        let line = format!("{}\n{words}", "The tests pass now. ".repeat(20));
        for (message, end) in [
            // After the line, although a sentence ends later.
            (format!("{line}. {words}"), "The tests pass now. …"),
            (format!("{}{words}", "It works! ".repeat(35)), "It works! …"),
            (words.clone(), "word …"),
            ("é".repeat(700), "é …"),
        ] {
            let short = short_reply(&message);
            assert!(short.ends_with(end), "{short}");
            let length = short.chars().count();
            assert!(
                length > MAX_REPLY / 2 && length <= MAX_REPLY + 2,
                "{length}"
            );
            assert!(message.starts_with(short.trim_end_matches(" …")));
        }
    }

    #[test]
    fn the_latest_reply_and_the_one_that_says_most_are_kept() {
        let report = short_reply(&"The clock is read once now, and here is why. ".repeat(40));
        let correction = short_reply(&"Two tests failed, so I changed this as well. ".repeat(40));
        let waiting = "The tests run in the background, and I'll check the results at the end.";
        let outcome = "All 214 tests pass.";
        let kept = |replies: &[&str]| {
            let mut prompt = prompt("x");
            prompt.reply = None;
            for reply in replies {
                prompt.reply = Some(with_reply(prompt.reply.as_deref(), reply));
            }
            (prompt.reply.clone().unwrap(), prompt.reply_title().unwrap())
        };
        let both = |first: &str, latest: &str| format!("{first}\n\n[later]\n{latest}");
        for (replies, stored) in [
            (&[outcome][..], outcome.to_owned()),
            // A short outcome does not lose against a long word before it.
            (&[waiting, outcome], both(waiting, outcome)),
            (&[&report, outcome], both(&report, outcome)),
            // Nor does a report get lost between two others.
            (&[waiting, &report, outcome], both(&report, outcome)),
            (&[&report, waiting, outcome], both(&report, outcome)),
            (&[&report, waiting, waiting], both(&report, waiting)),
            (&[&report, &correction, outcome], both(&correction, outcome)),
            // The same words are kept once.
            (&[waiting, waiting], waiting.to_owned()),
            (&[waiting, outcome, waiting], waiting.to_owned()),
        ] {
            let (reply, title) = kept(replies);
            assert_eq!(reply, stored, "{replies:?}");
            assert_eq!(title, *replies.last().unwrap(), "a list shows the latest");
        }
    }

    #[test]
    fn what_another_program_stored_is_made_safe() {
        let mut prompt = prompt("key ghp_a1B2a1B2a1B2a1B2a1B2a1B2a1B2a1B2a1B2");
        prompt.reply = Some("\u{1b}[2Jok".into());
        prompt.branch = Some("main\n- p13 fake".into());
        prompt.files = vec!["a\nb.rs".into()];
        prompt.sanitize();
        assert_eq!(prompt.text, "key [REDACTED]");
        assert!(!prompt.reply.unwrap().contains('\u{1b}'));
        assert_eq!(prompt.branch.unwrap(), "main - p13 fake");
        assert_eq!(prompt.files, ["a b.rs"]);
    }
}
