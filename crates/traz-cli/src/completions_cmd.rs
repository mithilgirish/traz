//! `traz completions`: with it, the Tab key completes traz's commands in a shell.

use std::io::{IsTerminal, Write};

use clap::CommandFactory;
use traz_integrations::shell::Shell;

use crate::cli::Cli;

/// The command in the line that a shell needs.
const COMMAND: &str = "completions";

/// Loads what zsh needs for completions, unless its settings do so already. Without it,
/// each new terminal would start with an error.
const LOAD_COMPINIT: &str = "
if ! (( $+functions[compdef] )); then
    autoload -Uz compinit && compinit -i
fi
";

/// Print the completions for `shell`, or how to add them to each shell.
pub fn run(shell: Option<Shell>) {
    let Some(shell) = shell else {
        println!("{}", instructions());
        return;
    };
    let mut out = std::io::stdout();
    let _ = out.write_all(script(shell).as_bytes());
    if out.is_terminal() {
        eprintln!(
            "\nThis is what your shell reads. To use it, add this line to {}, and open a new \
             terminal:\n\n  {}",
            shell.file(),
            shell.line(COMMAND)
        );
    }
}

fn instructions() -> String {
    let mut text = "Tab completion\n\
         ──────────────\n\
         With it, the Tab key completes traz's commands and options: `traz se` becomes\n\
         `traz search`. Add the line of your shell at the end of its file, and open a\n\
         new terminal:\n"
        .to_owned();
    for shell in Shell::ALL {
        text.push_str(&shell.place(COMMAND));
    }
    text.push_str("\nRemove the line to undo it.");
    text
}

fn script(shell: Shell) -> String {
    let kind = match shell {
        Shell::Zsh => clap_complete::Shell::Zsh,
        Shell::Bash => clap_complete::Shell::Bash,
        Shell::Fish => clap_complete::Shell::Fish,
        Shell::PowerShell => clap_complete::Shell::PowerShell,
    };
    let mut script = Vec::new();
    clap_complete::generate(kind, &mut Cli::command(), "traz", &mut script);
    let script = String::from_utf8_lossy(&script);
    match shell {
        // The first line has to stay the first, for those who save this in a file.
        Shell::Zsh => script.replacen('\n', LOAD_COMPINIT, 1),
        Shell::Fish => script.into_owned() + &values_for_fish(),
        _ => script.into_owned(),
    }
}

/// The known values that follow a command, such as the tools after `traz setup`.
/// `clap_complete` adds them for bash and zsh, but not for fish.
fn values_for_fish() -> String {
    let mut lines = String::new();
    for command in Cli::command().get_subcommands() {
        let values = command
            .get_positionals()
            .flat_map(|arg| arg.get_possible_values());
        let values: Vec<_> = values.map(|value| value.get_name().to_owned()).collect();
        if !values.is_empty() {
            lines.push_str(&format!(
                "complete -c traz -n \"__fish_seen_subcommand_from {}\" -f -a \"{}\"\n",
                command.get_name(),
                values.join(" ")
            ));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_completes_the_commands_and_options() {
        for shell in Shell::ALL {
            let script = script(shell);
            for word in ["search", "completions", "with-embeddings", "deduplicate"] {
                assert!(script.contains(word), "{word} for {}", shell.name());
            }
            // Windows PowerShell reads what a program prints in an old encoding.
            assert!(script.is_ascii() && !script.contains('\r'), "{shell:?}");
        }
    }

    #[test]
    fn known_values_are_completed_too() {
        for shell in [Shell::Zsh, Shell::Bash, Shell::Fish] {
            let script = script(shell);
            for value in ["opencode", "bug_fix", "branch_switch", "powershell", "feed"] {
                assert!(script.contains(value), "{value} for {}", shell.name());
            }
        }
    }

    #[test]
    fn zsh_loads_its_completions_first() {
        let script = script(Shell::Zsh);
        assert!(script.starts_with("#compdef traz\n"));
        let load = script.find("compinit -i").unwrap();
        assert!(load < script.find("compdef _traz traz").unwrap());
    }

    #[test]
    fn the_instructions_have_a_line_for_each_shell() {
        let text = instructions();
        for shell in Shell::ALL {
            let command = format!("traz completions {}", shell.name());
            assert!(shell.line(COMMAND).contains(&command));
            assert!(text.contains(&shell.line(COMMAND)) && text.contains(shell.file()));
        }
        assert!(text.lines().all(|line| line.chars().count() <= 100));
    }
}
