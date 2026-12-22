//! Asking before a command deletes or replaces memory.

use std::io::{IsTerminal, Write};

/// How a destructive command gets its confirmation.
pub enum Confirmation<'a> {
    /// `--yes` was given.
    Given,
    /// Ask on the terminal with this prompt function.
    Ask(&'a dyn Fn(&str) -> bool),
    /// Not a terminal and no `--yes`: refuse.
    Unavailable,
}

impl Confirmation<'_> {
    /// What a command's `--yes` flag and the terminal allow.
    pub fn from_yes(yes: bool) -> Self {
        if yes {
            Self::Given
        } else if std::io::stdin().is_terminal() {
            Self::Ask(&ask_default_no)
        } else {
            Self::Unavailable
        }
    }
}

/// Ask a yes/no question that defaults to no.
fn ask_default_no(question: &str) -> bool {
    print!("{question} [y/N] ");
    std::io::stdout().flush().ok();
    let mut response = String::new();
    std::io::stdin().read_line(&mut response).ok();
    matches!(response.trim().to_lowercase().as_str(), "y" | "yes")
}
