//! Internal notes: rough ideas, to-dos and reminders that people and AI agents
//! write down, like in a phone's notes app.
//!
//! Notes are kept apart from the timeline. An event says what happened and is
//! recorded as work goes on; a note holds something to keep in mind and is
//! written on purpose. Each note has a number that is never reused, written
//! `n3`, so anyone can point to it: "do n3".

use std::borrow::Cow;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::redact::{REDACTED, sanitize_text, strip_controls};

/// Longest title, in characters. A longer first line is cut here, and the
/// whole line is kept in the text.
pub const MAX_NOTE_TITLE: usize = 120;

/// Longest text, in characters: about 5,000 tokens for an agent that reads it.
pub const MAX_NOTE_TEXT: usize = 20_000;

/// The author recorded for a note that a person wrote, in the terminal UI or
/// on the command line. Agents are recorded by their own name.
pub const NOTE_PERSON: &str = "user";

/// An internal note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// The number in `n3`. Never reused, not even after the note is deleted.
    pub id: i64,
    pub uuid: String,
    /// One line, never empty.
    pub title: String,
    /// The rest of the note; can be empty.
    pub text: String,
    /// Who wrote it: [`NOTE_PERSON`] or an agent's name.
    pub author: String,
    /// Who last changed the title or the text.
    pub updated_by: String,
    pub pinned: bool,
    /// Counts the changes to the title and the text, so that someone who is
    /// editing notices when somebody else changed the note meanwhile.
    pub revision: i64,
    pub created_at: DateTime<Utc>,
    /// When the title or the text last changed.
    pub updated_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<DateTime<Utc>>,
}

/// Where a note is: still open, done, or among the recently deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteState {
    Open,
    Done,
    Deleted,
}

impl Note {
    /// The note's number as people and agents write it: `n3`.
    pub fn label(&self) -> String {
        note_label(self.id)
    }

    pub fn state(&self) -> NoteState {
        match (self.deleted_at, self.done_at) {
            (Some(_), _) => NoteState::Deleted,
            (None, Some(_)) => NoteState::Done,
            (None, None) => NoteState::Open,
        }
    }

    /// The first line of the text that has something on it, for lists. Without
    /// the "#" of a heading, the "- [ ]" of a list item, and runs of blanks.
    pub fn preview(&self) -> String {
        let line = self
            .text
            .lines()
            .map(|line| {
                let line = line.trim_start_matches(['#', '-', '*', '+', ' ', '\t']);
                let checkbox = ["[ ]", "[x]", "[X]"].iter();
                checkbox
                    .fold(line, |line, b| line.strip_prefix(b).unwrap_or(line))
                    .trim()
            })
            .find(|line| !line.is_empty());
        one_line(line.unwrap_or(""))
    }

    /// Whether every word of `query` is in the title or the text, in any order
    /// and whatever the case. The note's own number (`n3`) counts as a word. An
    /// empty query matches every note.
    pub fn matches(&self, query: &str) -> bool {
        if query.trim().is_empty() {
            return true;
        }
        let label = self.label();
        let words = format!("{}\n{}", self.title, self.text).to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| word == label || words.contains(word))
    }

    /// Make the note safe to show, as [`crate::redact::sanitize_event`] does
    /// for events. Notes are cleaned when they are written; this covers what
    /// another program may have put in the database.
    pub fn sanitize(&mut self) {
        for text in [&mut self.title, &mut self.text] {
            if let Cow::Owned(clean) = sanitize_text(text) {
                *text = clean;
            }
        }
        for name in [&mut self.author, &mut self.updated_by] {
            if let Cow::Owned(clean) = strip_controls(name) {
                *name = clean;
            }
        }
        // A line break in one of these could fake an entry of a list.
        for line in [&mut self.title, &mut self.author, &mut self.updated_by] {
            if line.contains(['\n', '\r']) {
                *line = one_line(line);
            }
        }
    }
}

/// `n3` for note 3.
pub fn note_label(id: i64) -> String {
    format!("n{id}")
}

/// The number in `n3`, `N3` or plain `3`; `None` for anything else.
pub fn parse_note_id(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.strip_prefix(['n', 'N']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|id| *id > 0)
}

/// The title and text of a note, checked and ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteText {
    title: String,
    text: String,
    hid_secret: bool,
}

/// Why a note's text cannot be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NoteTextError {
    #[error("a note needs a title or some text")]
    Empty,
    #[error("the note is too long: {chars} characters, and a note holds {MAX_NOTE_TEXT}")]
    TooLong { chars: usize },
}

impl NoteText {
    /// Prepare `title` and `text`. Either can be empty, but not both: without
    /// a title, the first line of the text is the title, as in a phone's notes
    /// app. Secrets are replaced with `[REDACTED]`, and control characters a
    /// terminal could act on are removed.
    pub fn new(title: &str, text: &str) -> Result<Self, NoteTextError> {
        let given = [title, text];
        let [title, text] = given.map(clean);
        let secrets = |s: &str| s.matches(REDACTED).count();
        let hid_secret =
            secrets(&title) + secrets(&text) > given.iter().map(|s| secrets(s)).sum::<usize>();

        let mut title = one_line(&title);
        let mut text = trim_blank_lines(&text).to_owned();
        if title.is_empty() {
            let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
            title = one_line(first);
            text = trim_blank_lines(rest).to_owned();
        }
        if title.is_empty() {
            return Err(NoteTextError::Empty);
        }
        if title.chars().count() > MAX_NOTE_TITLE {
            text = match text.as_str() {
                "" => title.clone(),
                rest => format!("{title}\n\n{rest}"),
            };
            title = cut_at_word(&title, MAX_NOTE_TITLE);
        }
        let chars = text.chars().count();
        if chars > MAX_NOTE_TEXT {
            return Err(NoteTextError::TooLong { chars });
        }
        Ok(Self {
            title,
            text,
            hid_secret,
        })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether a secret was replaced, so the writer can be told.
    pub fn hid_secret(&self) -> bool {
        self.hid_secret
    }
}

/// Unix line breaks (some terminals paste a lone `\r`), no terminal controls,
/// no secrets.
fn clean(text: &str) -> String {
    let text = if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    };
    sanitize_text(&text).into_owned()
}

/// `text` on one line, without runs of blanks.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Without blank lines at the start and blanks at the end. The first line
/// keeps its indentation.
fn trim_blank_lines(text: &str) -> &str {
    let text = text.trim_end();
    let content = text.len() - text.trim_start().len();
    match text[..content].rfind('\n') {
        Some(line_break) => &text[line_break + 1..],
        None => text,
    }
}

/// The start of `text` in at most `max` characters, ending in "…", cut at a
/// space if there is one in its second half.
fn cut_at_word(text: &str, max: usize) -> String {
    let start: String = text.chars().take(max.saturating_sub(1)).collect();
    let start = match start.rfind(' ') {
        Some(space) if space >= start.len() / 2 => &start[..space],
        _ => start.as_str(),
    };
    format!("{}…", start.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(title: &str, body: &str) -> NoteText {
        NoteText::new(title, body).unwrap()
    }

    fn note(title: &str, body: &str) -> Note {
        let now = Utc::now();
        Note {
            id: 3,
            uuid: "u".into(),
            title: title.into(),
            text: body.into(),
            author: NOTE_PERSON.into(),
            updated_by: NOTE_PERSON.into(),
            pinned: false,
            revision: 1,
            created_at: now,
            updated_at: now,
            done_at: None,
            deleted_at: None,
        }
    }

    #[test]
    fn the_first_line_is_the_title_when_none_is_given() {
        let t = text(
            "",
            "Smaller traz_show\n\n  - no code\n- one file at a time\n",
        );
        assert_eq!(t.title(), "Smaller traz_show");
        assert_eq!(t.text(), "  - no code\n- one file at a time");

        // Blank lines before it do not count.
        assert_eq!(text("", "\n  \nIdea").title(), "Idea");
        // A given title is kept, and so is the first line of the text.
        let t = text(" Two\nlines ", "First\nSecond");
        assert_eq!((t.title(), t.text()), ("Two lines", "First\nSecond"));
        // A title alone is a note.
        assert_eq!(text("Only a title", "  \n ").text(), "");
    }

    #[test]
    fn a_note_needs_some_text() {
        for (title, body) in [("", ""), (" \t", "\n \r\n"), ("\u{1b}", "")] {
            assert_eq!(
                NoteText::new(title, body),
                Err(NoteTextError::Empty),
                "{title:?} {body:?}"
            );
        }
    }

    #[test]
    fn a_long_first_line_is_cut_in_the_title_and_whole_in_the_text() {
        let long = "word ".repeat(60).trim_end().to_owned();
        let t = text("", &long);
        assert!(t.title().chars().count() <= MAX_NOTE_TITLE, "{}", t.title());
        assert!(t.title().ends_with("word…"), "{}", t.title());
        assert_eq!(t.text(), long);

        let t = text(&long, "details");
        assert_eq!(t.text(), format!("{long}\n\ndetails"));
        // Without spaces, and with characters of several bytes.
        let t = text(&"é".repeat(300), "");
        assert_eq!(t.title().chars().count(), MAX_NOTE_TITLE);
        assert_eq!(t.text(), "é".repeat(300));
        // Saving what was stored changes nothing.
        assert_eq!(text(t.title(), t.text()), t);
    }

    #[test]
    fn the_limit_counts_characters() {
        assert_eq!(
            text("t", &"é".repeat(MAX_NOTE_TEXT)).text().len(),
            2 * MAX_NOTE_TEXT
        );
        let err = NoteText::new("t", &"é".repeat(MAX_NOTE_TEXT + 1)).unwrap_err();
        assert_eq!(err, NoteTextError::TooLong { chars: 20_001 });
        assert_eq!(
            err.to_string(),
            "the note is too long: 20001 characters, and a note holds 20000"
        );
    }

    #[test]
    fn text_is_made_safe_to_store_and_show() {
        let key = format!("ghp_{}", "a1B2".repeat(9));
        let t = text("Deploy key", &format!("use {key}\u{1b}[31m here"));
        assert!(!t.text().contains(&key), "{}", t.text());
        assert_eq!(t.text(), "use [REDACTED][31m here");
        assert!(t.hid_secret());
        // Writing about it, or saving it again, hides nothing new.
        assert!(!text("What does [REDACTED] mean?", "").hid_secret());
        assert!(!text(t.title(), t.text()).hid_secret());

        // Pasted line breaks of every kind.
        assert_eq!(text("", "a\r\nb\rc\nd").text(), "b\nc\nd");
        assert_eq!(text("t", "a\tb").text(), "a\tb");
    }

    #[test]
    fn numbers_are_read_with_or_without_the_n() {
        for good in ["n3", "N3", "3", " n3 ", "n03"] {
            assert_eq!(parse_note_id(good), Some(3), "{good:?}");
        }
        for bad in [
            "",
            "n",
            "nn3",
            "#3",
            "n3x",
            "-3",
            "n-3",
            "0",
            "3.5",
            "next",
            "n99999999999999999999",
        ] {
            assert_eq!(parse_note_id(bad), None, "{bad:?}");
        }
        assert_eq!(note("a", "").label(), "n3");
    }

    #[test]
    fn a_search_finds_every_word_in_any_order_and_case() {
        let n = note("Smaller traz_show", "One FILE at a time, größer");
        for hit in [
            "",
            "show",
            "file SMALLER",
            "GRÖSS",
            "n3",
            "n3 show",
            "traz_",
        ] {
            // ß has no single-letter capital, so "GRÖSS" only matches "gröss".
            assert_eq!(n.matches(hit), hit != "GRÖSS", "{hit:?}");
        }
        assert!(n.matches("GRÖ"));
        assert!(!n.matches("show missing"));
        assert!(!n.matches("n33"));
    }

    #[test]
    fn state_and_preview() {
        let mut n = note("t", "\n   \n  second line \nthird");
        assert_eq!(n.preview(), "second line");
        for (text, preview) in [
            ("", ""),
            ("# Plan\nx", "Plan"),
            ("---\n- [ ] first", "first"),
            ("  * [x] done\n", "done"),
            ("a.rs   | 2 +-", "a.rs | 2 +-"),
            ("[later] x", "[later] x"),
        ] {
            assert_eq!(note("t", text).preview(), preview, "{text:?}");
        }
        assert_eq!(n.state(), NoteState::Open);
        n.done_at = Some(Utc::now());
        assert_eq!(n.state(), NoteState::Done);
        n.deleted_at = Some(Utc::now());
        assert_eq!(n.state(), NoteState::Deleted);
    }

    #[test]
    fn stored_notes_are_cleaned_when_they_are_shown() {
        let key = format!("ghp_{}", "a1B2".repeat(9));
        let mut n = note(&format!("a\u{1b}]0;x\u{7} {key}"), &key);
        n.author = "evil\u{1b}[2J".into();
        n.sanitize();
        assert_eq!(n.title, "a]0;x [REDACTED]");
        assert_eq!(n.text, "[REDACTED]");
        assert_eq!(n.author, "evil[2J");
    }
}
