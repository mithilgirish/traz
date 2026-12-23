//! Texts that the user wants out of the memory: `traz scrub --secret`.

use super::{Found, REDACTED, SECRETS_FILE_DIFF};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

/// The kind of what they match.
pub const YOUR_TEXT: &str = "your text";

/// The least characters of such a text. A shorter one is part of too many words.
pub const MIN_CHARS: usize = 4;

/// Texts to remove wherever they are, exactly as they are written.
#[derive(Default)]
pub struct ExactTexts {
    texts: Vec<Exact>,
}

struct Exact {
    /// Where the user wrote it, counted from 1.
    line: usize,
    text: String,
    /// How it is written in JSON, if that differs.
    in_json: Option<String>,
    /// Whether it was in one of the texts so far.
    found: AtomicBool,
}

impl fmt::Debug for ExactTexts {
    /// They are secrets, so this does not show them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ExactTexts({})", self.texts.len())
    }
}

/// A text that cannot be removed. It does not say which text it is, only where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidText {
    /// Counted from 1.
    pub line: usize,
    pub reason: &'static str,
}

impl fmt::Display for InvalidText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the text in line {} {}", self.line, self.reason)
    }
}

impl std::error::Error for InvalidText {}

impl ExactTexts {
    /// One text per line, without the blanks around it.
    pub fn from_lines(lines: &str) -> Result<Self, InvalidText> {
        let mut exact = Self::default();
        // PowerShell can put a byte order mark in front of what it pipes.
        let lines = lines.trim_start_matches('\u{feff}');
        for (n, text) in lines.lines().map(str::trim).enumerate() {
            let invalid = |reason| InvalidText {
                line: n + 1,
                reason,
            };
            if text.is_empty() {
                continue;
            }
            if text.chars().count() < MIN_CHARS {
                return Err(invalid("is too short: it needs at least 4 characters"));
            }
            if [REDACTED, SECRETS_FILE_DIFF]
                .iter()
                .any(|mark| mark.contains(text))
            {
                return Err(invalid("is part of what traz writes in place of a secret"));
            }
            let json = serde_json::Value::from(text).to_string();
            let json = &json[1..json.len() - 1];
            exact.texts.push(Exact {
                line: n + 1,
                text: text.to_owned(),
                in_json: (json != text).then(|| json.to_owned()),
                found: AtomicBool::new(false),
            });
        }
        Ok(exact)
    }

    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// How many there are.
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    /// The lines of those that were nowhere so far.
    pub fn not_found(&self) -> Vec<usize> {
        let texts = self.texts.iter();
        let missing = texts.filter(|exact| !exact.found.load(Ordering::Relaxed));
        missing.map(|exact| exact.line).collect()
    }

    pub(super) fn find(&self, text: &str) -> Vec<Found> {
        let mut found = Vec::new();
        for exact in &self.texts {
            for one in std::iter::once(&exact.text).chain(&exact.in_json) {
                found.extend(text.match_indices(one.as_str()).map(|(at, one)| {
                    exact.found.store(true, Ordering::Relaxed);
                    Found {
                        range: at..at + one.len(),
                        kind: YOUR_TEXT,
                    }
                }));
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redact::Cleaner;

    #[test]
    fn one_text_per_line_and_none_that_would_do_harm() {
        let exact = ExactTexts::from_lines("\u{feff}  blue-whale 7\r\n\n\tпароль\n").unwrap();
        let texts: Vec<_> = exact.texts.iter().map(|exact| &*exact.text).collect();
        assert_eq!(texts, ["blue-whale 7", "пароль"]);
        assert_eq!(exact.not_found(), [1, 3]);
        assert_eq!(format!("{exact:?}"), "ExactTexts(2)");
        assert!(ExactTexts::from_lines("\n  \n").unwrap().is_empty());

        for (lines, line) in [
            ("abc", 1),
            ("blue-whale\nпар", 2),
            ("\nREDACTED", 2),
            ("[REDACTED]", 1),
            ("not recorded]", 1),
            ("secrets file", 1),
        ] {
            let error = ExactTexts::from_lines(lines).unwrap_err();
            assert_eq!(error.line, line, "{lines}");
            assert!(!error.to_string().contains("пар"), "{error}");
        }
    }

    #[test]
    fn texts_are_removed_as_they_are_and_as_json_has_them() {
        let exact = ExactTexts::from_lines("pa\"ss\\word\n\nblue-whale\nother").unwrap();
        let mut cleaner = Cleaner::with(&exact);
        assert_eq!(
            cleaner.clean(r#"say pa"ss\word or {"p":"pa\"ss\\word"}, Blue-Whale"#),
            r#"say [REDACTED] or {"p":"[REDACTED]"}, Blue-Whale"#
        );
        assert_eq!(cleaner.kinds.iter().collect::<Vec<_>>(), [&YOUR_TEXT]);
        assert_eq!(exact.not_found(), [3, 4]);
        // With a secret that traz knows itself, and next to one that is hidden.
        assert_eq!(
            cleaner.clean("password=blue-whale-9 [REDACTED]blue-whale"),
            "password=[REDACTED] [REDACTED][REDACTED]"
        );
        assert!(cleaner.found_exact());
        assert_eq!(exact.not_found(), [4]);
    }

    #[test]
    fn names_lose_only_these_texts() {
        let exact = ExactTexts::from_lines("blue-whale\n774411").unwrap();
        let mut cleaner = Cleaner::with(&exact);
        assert_eq!(
            cleaner.clean_name("fix/blue-whale-password=hunter2"),
            "fix/[REDACTED]-password=hunter2"
        );
        let mut files = serde_json::json!(["src/blue-whale.rs", "password=hunter2"]);
        cleaner.clean_names(&mut files);
        assert_eq!(
            files,
            serde_json::json!(["src/[REDACTED].rs", "password=hunter2"])
        );
        assert_eq!(cleaner.kinds.len(), 1);

        // In JSON they can also be a name or a number.
        let mut metadata = serde_json::json!({
            "blue-whale": 1, "[REDACTED]": 2, "pin": 774411, "ok": [true, null, 77441],
        });
        cleaner.clean_json(&mut metadata);
        assert_eq!(
            metadata,
            serde_json::json!({
                "[REDACTED]": 2, "[REDACTED] ": 1, "pin": "[REDACTED]", "ok": [true, null, 77441],
            })
        );
    }
}
