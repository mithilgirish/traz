//! Asking before a command deletes or replaces memory.

use std::io::{BufRead, IsTerminal, Write};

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
        Self::with(yes, &|question| ask(question, false))
    }

    /// The same for something that nobody regrets, so Enter means yes.
    pub fn usually_yes(yes: bool) -> Self {
        Self::with(yes, &|question| ask(question, true))
    }

    fn with(yes: bool, ask: &'static dyn Fn(&str) -> bool) -> Self {
        if yes {
            Self::Given
        } else if std::io::stdin().is_terminal() {
            Self::Ask(ask)
        } else {
            Self::Unavailable
        }
    }
}

/// Ask a yes/no question. Enter alone means `default`.
fn ask(question: &str, default: bool) -> bool {
    print!("{question} [{}] ", if default { "Y/n" } else { "y/N" });
    std::io::stdout().flush().ok();
    answer(&mut std::io::stdin().lock(), default)
}

fn answer(input: &mut impl BufRead, default: bool) -> bool {
    let mut response = String::new();
    // Nobody has answered if the input ends here (Ctrl+D).
    if !matches!(input.read_line(&mut response), Ok(1..)) {
        println!();
        return false;
    }
    match response.trim().to_lowercase().as_str() {
        "" => default,
        response => matches!(response, "y" | "yes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_enter_means_the_default() {
        for (typed, usually_yes, usually_no) in [
            ("\n", true, false),
            ("\r\n", true, false),
            ("y\n", true, true),
            (" YES \n", true, true),
            ("n\n", false, false),
            ("what?\n", false, false),
            ("", false, false),
        ] {
            assert_eq!(
                answer(&mut typed.as_bytes(), true),
                usually_yes,
                "{typed:?}"
            );
            assert_eq!(
                answer(&mut typed.as_bytes(), false),
                usually_no,
                "{typed:?}"
            );
        }
    }
}
