//! Secrets that only the user knows how to recognise: `secret_patterns` in
//! `config.toml`.

use super::Found;
use regex::Regex;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

/// A pattern in `secret_patterns` that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidPattern {
    pub pattern: String,
    pub reason: String,
}

impl fmt::Display for InvalidPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` in secret_patterns: {}", self.pattern, self.reason)
    }
}

/// For the whole process, because every text goes through [`super::redact`],
/// wherever it comes from. A process works with one memory.
static OWN: RwLock<Option<Arc<[Regex]>>> = RwLock::new(None);

/// Texts without a secret. A pattern that finds one here would hide most of the
/// memory, and `traz scrub` would remove it for good.
const ORDINARY: &[&str] = &[
    "Fix the login page",
    "src/main.rs",
    "README.md",
    "2026-12-24 10:15",
    "v0.1.2",
    "#142",
];

/// Whether `pattern` can be used. If not, why.
pub fn check_pattern(pattern: &str) -> Result<(), InvalidPattern> {
    compile(pattern).map(|_| ())
}

fn compile(pattern: &str) -> Result<Regex, InvalidPattern> {
    let invalid = |reason: String| InvalidPattern {
        pattern: pattern.to_owned(),
        reason,
    };
    let regex = Regex::new(pattern).map_err(|e| {
        // The last line says what is wrong, those above it show where.
        let error = e.to_string();
        let reason = error.lines().last().unwrap_or(&error).trim();
        invalid(reason.trim_start_matches("error: ").to_owned())
    })?;
    if regex.is_match("") {
        return Err(invalid("it matches an empty text".to_owned()));
    }
    match ORDINARY.iter().find(|text| regex.is_match(text)) {
        Some(text) => Err(invalid(format!("it matches ordinary text like `{text}`"))),
        None => Ok(regex),
    }
}

/// Hide what matches `patterns`, too, from now on. Those that cannot be used do
/// not count; see [`check_pattern`].
pub fn set_own_patterns(patterns: &[String]) {
    *OWN.write().unwrap_or_else(PoisonError::into_inner) = Some(valid(patterns).collect());
}

/// The same, besides those that are set already: for a hook that writes about the
/// project of an agent, whatever memory it has open.
pub fn add_own_patterns(patterns: &[String]) {
    let mut own = OWN.write().unwrap_or_else(PoisonError::into_inner);
    let before = own.iter().flat_map(|own| own.iter().cloned());
    let all = before.chain(valid(patterns)).collect();
    *own = Some(all);
}

fn valid(patterns: &[String]) -> impl Iterator<Item = Regex> {
    patterns.iter().filter_map(|pattern| compile(pattern).ok())
}

pub(super) fn find(text: &str, found: &mut Vec<Found>) {
    let own = OWN.read().unwrap_or_else(PoisonError::into_inner).clone();
    let Some(own) = own else { return };
    let secrets = own.iter().flat_map(|pattern| pattern.find_iter(text));
    found.extend(secrets.map(|secret| Found {
        range: secret.range(),
        kind: "your own pattern",
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redact::redact;

    #[test]
    fn own_patterns_are_hidden_and_wrong_ones_are_named() {
        // The setting is for the whole process, so for other tests as well.
        let patterns = ["ACME-[0-9]{8}", "[a-z", "x*", "(?i)project-falcon"].map(str::to_owned);
        set_own_patterns(&patterns);
        let checked = patterns.map(|pattern| check_pattern(&pattern));
        let errors = checked.map(|checked| checked.err().map(|error| error.to_string()));
        assert_eq!(
            errors,
            [
                None,
                Some("`[a-z` in secret_patterns: unclosed character class".to_owned()),
                Some("`x*` in secret_patterns: it matches an empty text".to_owned()),
                None,
            ]
        );
        for too_wide in [".+", r"\w{4}", "[a-z]+", r"\d{4}", "[0-9]", "#", r"\S+@?"] {
            let error = check_pattern(too_wide).unwrap_err();
            assert!(error.reason.contains("ordinary text"), "{error}");
        }
        for fine in [
            "[0-9a-f]{40}",
            r"EMP\d{6}",
            r"(?i)\bproject falcon\b",
            "#[0-9]{8}",
        ] {
            assert_eq!(check_pattern(fine), Ok(()));
        }

        assert_eq!(
            redact("badge ACME-12345678 for Project-Falcon, not ACME-123"),
            "badge [REDACTED] for [REDACTED], not ACME-123"
        );
        let found = crate::redact::find("ACME-12345678");
        assert_eq!(found[0].kind, "your own pattern");

        // Another project has others. Those of both count.
        add_own_patterns(&["[a-z", "SHOP-[0-9]{8}"].map(str::to_owned));
        assert_eq!(
            redact("SHOP-12345678 and ACME-12345678"),
            "[REDACTED] and [REDACTED]"
        );
    }
}
