//! The page of the website with every command, `docs/guide/all-commands.md`. It is made from
//! the commands themselves, and the test here fails if the two are not the same. After a
//! change to a command, this writes the page:
//!
//! ```bash
//! UPDATE_DOCS=1 cargo test -p traz --bin traz reference
//! ```

use std::fmt::Write;

use clap::{Arg, Command, CommandFactory};

use crate::cli::Cli;

const PAGE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/guide/all-commands.md"
);

const START: &str = "# All commands

Every command of traz with all of its options, made from the program itself. `traz help <command>` \
shows the same in your terminal. For what to use when, see [Commands](./commands.md).
";

/// The commands in the order of the page.
const GROUPS: [(&str, &[&str]); 8] = [
    (
        "Set up",
        &["init", "setup", "doctor", "status", "completions"],
    ),
    (
        "See what happened",
        &[
            "recent", "timeline", "recap", "show", "diff", "stats", "tui", "cuby",
        ],
    ),
    ("Search", &["search", "backfill-embeddings"]),
    ("Record", &["log", "add", "capture", "checkpoint"]),
    (
        "Notes, prompts and agents",
        &["note", "notes", "prompts", "agents"],
    ),
    (
        "Delete events",
        &["delete", "undo", "rewind", "rollback", "rollup", "compress"],
    ),
    (
        "Keep the memory safe",
        &["backup", "restore", "scrub", "export", "import"],
    ),
    (
        "For AI tools and programs",
        &["boot", "context", "mcp", "serve", "hook", "shell-hook"],
    ),
];

/// Text for the page: outside of code, `<ID>` would be a tag.
fn escaped(text: &str) -> String {
    let parts = text.split('`').enumerate().map(|(n, part)| match n % 2 {
        0 => part.replace('<', "&lt;"),
        _ => part.to_owned(),
    });
    parts.collect::<Vec<_>>().join("`")
}

/// The same on one line, for a cell of a table.
fn cell(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    escaped(&line).replace('|', "\\|")
}

/// How the option is written, and what it does.
fn option(arg: &Arg) -> (String, String) {
    let short = arg.get_short_and_visible_aliases().unwrap_or_default();
    let mut names: Vec<_> = short.iter().map(|c| format!("`-{c}`")).collect();
    names.push(format!("`{arg}`"));

    let help = arg.get_long_help().or(arg.get_help());
    let help = help.map(ToString::to_string).unwrap_or_default();
    // clap takes the full stop off a text of one paragraph only.
    let paragraphs = help.split("\n\n").map(|text| text.trim_end_matches('.'));
    let mut help = cell(&paragraphs.collect::<Vec<_>>().join(". "));
    let values = arg.get_possible_values();
    if !values.is_empty() && !arg.is_hide_possible_values_set() {
        let values: Vec<_> = values
            .iter()
            .map(|v| format!("`{}`", v.get_name()))
            .collect();
        write!(help, ": {}", values.join(", ")).unwrap();
    }
    let default = arg.get_default_values().first();
    if let Some(default) =
        default.filter(|_| arg.get_action().takes_values() && !arg.is_hide_default_value_set())
    {
        write!(help, ". Default: `{}`", default.to_string_lossy()).unwrap();
    }
    (names.join(", ").replace('|', "\\|"), help)
}

fn add_command(page: &mut String, command: &Command, name: &str, level: usize) {
    let about = command.get_long_about().or(command.get_about());
    let about = about.unwrap_or_else(|| panic!("`{name}` does not say what it does"));
    let about = escaped(&about.to_string());
    writeln!(page, "\n{} {name}\n\n{about}", "#".repeat(level)).unwrap();

    let is_shown = |arg: &&Arg| !arg.is_hide_set() && arg.get_id() != "help";
    let options: Vec<_> = command.get_arguments().filter(is_shown).collect();
    if !options.is_empty() {
        writeln!(page, "\n| Option | What it does |\n|---|---|").unwrap();
        for (names, help) in options.into_iter().map(option) {
            writeln!(page, "| {names} | {help} |").unwrap();
        }
    }
    let commands = command.get_subcommands();
    for command in commands.filter(|c| c.get_name() != "help" && !c.is_hide_set()) {
        let name = format!("{name} {}", command.get_name());
        add_command(page, command, &name, level + 1);
    }
}

fn page() -> String {
    let mut traz = Cli::command();
    traz.build();
    let mut page = START.to_owned();
    for (group, commands) in GROUPS {
        writeln!(page, "\n## {group}").unwrap();
        for name in commands {
            let command = traz.find_subcommand(name);
            let command = command.unwrap_or_else(|| panic!("there is no `traz {name}`"));
            add_command(&mut page, command, &format!("traz {name}"), 3);
        }
    }
    page
}

#[test]
fn every_command_is_on_the_page() {
    let mut traz = Cli::command();
    traz.build();
    let all = GROUPS.iter().flat_map(|(_, commands)| *commands);
    let mut on_page: Vec<_> = all.copied().collect();
    let commands = traz.get_subcommands().filter(|c| !c.is_hide_set());
    let mut there: Vec<_> = commands.map(|c| c.get_name()).collect();
    there.retain(|name| *name != "help");
    on_page.sort_unstable();
    there.sort_unstable();
    assert_eq!(on_page, there);
}

#[test]
fn the_page_says_what_the_commands_say() {
    let page = page();
    if std::env::var_os("UPDATE_DOCS").is_some() {
        std::fs::write(PAGE, &page).unwrap();
    }
    let written = std::fs::read_to_string(PAGE).unwrap_or_default();
    assert!(
        written.replace("\r\n", "\n") == page,
        "docs/guide/all-commands.md is out of date. Write it anew with\n\
         UPDATE_DOCS=1 cargo test -p traz --bin traz reference"
    );
}
