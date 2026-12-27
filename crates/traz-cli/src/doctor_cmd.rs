//! `traz doctor`: looks at what traz needs on this computer, and says what to do about
//! what is wrong.

use crate::display::{get_colors, print_header};
use crate::safety_cmd::count;
use crate::{agents_cmd, backup_cmd, main_branch, prompt_cmd, safety_cmd, screen, scrub_cmd};
use std::time::Instant;
use traz_core::TrazConfig;
use traz_core::terminal::{Colors, Terminal};
use traz_db::{Backup, BackupKind, Db, MEMORY_FORMAT};
use traz_integrations::connection::{Connection, Server, connection};
use traz_integrations::git::{self, HookState};
use traz_integrations::recording::{Recorded, Stopped, records_commits, stopped};
use traz_integrations::setup::{Env, Tool};
use traz_integrations::{claude_settings, trouble};

/// What the user should know at the end.
#[derive(Default)]
struct Findings {
    /// Without that, traz does not work or not completely.
    broken: Vec<String>,
    /// traz works, but could do more, or something is not as it should be.
    to_do: Vec<String>,
}

impl Findings {
    fn summary(&self) -> Vec<String> {
        #[allow(non_snake_case, unused_variables)]
        let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
        let mut lines = Vec::new();
        if !self.broken.is_empty() {
            lines.push(format!("{MAGENTA}❌ traz does not work completely:{RESET}"));
            lines.extend(self.broken.iter().map(|what| format!("   - {what}")));
        }
        if !self.to_do.is_empty() {
            let title = match self.broken.is_empty() {
                true => "traz works, but there is something to do:",
                false => "And there is something else to do:",
            };
            lines.push(format!("{YELLOW}⚠ {title}{RESET}"));
            lines.extend(self.to_do.iter().map(|what| format!("   - {what}")));
        }
        if lines.is_empty() {
            lines.push(format!(
                "{GREEN}🎉 Everything looks solid! traz is fully healthy on this machine.{RESET}"
            ));
        }
        lines
    }
}

/// One line of the list, with its name in a column.
fn line(name: &str, text: &str) {
    println!("     - {:<17} {text}", format!("{name}:"));
}

/// Look at everything. Returns whether traz works. It opens the memory itself, because
/// it must also say what is wrong with one that cannot be opened.
pub async fn run(config: &TrazConfig) -> bool {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let mut findings = Findings::default();
    print_header("traz doctor");
    println!("  Diagnosing local-first engineering memory layer installation...\n");

    println!("  {BOLD}1. Directory & Storage Checks:{RESET}");
    line("Shared Data Dir", &config.data_dir().display().to_string());
    line("Database Path", &config.db_path.display().to_string());
    line(
        "SQLite Database",
        &match config.db_path.exists() {
            true => format!("{GREEN}✓ Exists & Active{RESET}"),
            false => format!("{DIM}None yet, so traz starts a new one{RESET}"),
        },
    );

    if let Some(lost) = safety_cmd::lost_memory(config) {
        findings.to_do.push(safety_cmd::describe_loss(&lost));
    }

    println!("\n  {BOLD}2. Database Engine Checks:{RESET}");
    let db = match Db::open(&config.db_path).await {
        Ok(db) => {
            line(
                "Connection",
                &format!("{GREEN}✓ Connection Succeeded{RESET}"),
            );
            look_at_memory(&db, &mut findings).await;
            Some(db)
        }
        Err(e) => {
            let e = format!("{e:#}");
            line(
                "Connection",
                &format!("{MAGENTA}✗ Failed to Open DB: {e}{RESET}"),
            );
            let advice = trouble::advice(&e, &config.db_path);
            findings.broken.push(advice.unwrap_or_else(|| {
                format!(
                    "The memory {} cannot be opened: {e}",
                    config.db_path.display()
                )
            }));
            None
        }
    };

    println!("\n  {BOLD}3. Recording:{RESET}");
    look_at_recording(config, db.as_ref(), &mut findings).await;
    if git::get_current_branch_normalized().is_some() {
        let main = main_branch(config).unwrap_or_else(|| {
            "main or master (`main_branch` in config.toml names another)".to_owned()
        });
        line("Main Branch", &format!("{DIM}{main}{RESET}"));
    }
    if let Some(wrong) = agents_cmd::print_doctor(config).await {
        let what = format!("`traz agents` does not work. {wrong}");
        findings.to_do.push(what);
    }

    println!("\n  {BOLD}4. AI Tools on This Computer:{RESET}");
    let project =
        git::repo_root_of_cwd().unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    match Env::new(project) {
        Ok(env) => look_at_tools(&env, &mut findings),
        Err(e) => {
            line("Tools", &format!("{MAGENTA}✗ {e:#}{RESET}"));
            let what = format!("traz cannot look at your AI tools: {e:#}");
            findings.to_do.push(what);
        }
    }

    println!("\n  {BOLD}5. Local Machine Learning Checks:{RESET}");
    look_at_model(config, db.as_ref(), &mut findings).await;

    println!("\n  {BOLD}6. Terminal:{RESET}");
    for (name, text) in describe_terminal(screen::out()) {
        line(name, &format!("{DIM}{text}{RESET}"));
    }

    println!("\n  ──────────────────────────────────────────────────────────");
    for line in findings.summary() {
        println!("  {line}");
    }
    println!();
    findings.broken.is_empty()
}

/// What traz uses in this terminal, and what decided it.
fn describe_terminal(terminal: &Terminal) -> [(&'static str, String); 5] {
    let because = |what: &str, why: &str| format!("{what} ({why})");
    let on = |on| if on { "on" } else { "off" };
    let colors = match terminal.colors.value {
        Colors::None => "none",
        Colors::Palette => "256",
        Colors::Full => "all, 24-bit",
    };
    let symbols = match terminal.plain.value {
        true => "plain characters",
        false => "on",
    };
    let (links, files) = (&terminal.links, &terminal.file_links);
    [
        ("Terminal", terminal.name.clone()),
        ("Colours", because(colors, &terminal.colors.why)),
        ("Symbols", because(symbols, &terminal.plain.why)),
        ("Links", because(on(links.value), &links.why)),
        ("Links to Files", because(on(files.value), &files.why)),
    ]
}

async fn look_at_memory(db: &Db, findings: &mut Findings) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    match db.check_writable().await {
        Ok(()) => line("Saving", &format!("{GREEN}✓ Works{RESET}")),
        Err(e) => {
            let e = format!("{e:#}");
            line("Saving", &format!("{MAGENTA}✗ {e}{RESET}"));
            let advice = trouble::advice(&e, db.path());
            let advice = advice.unwrap_or_else(|| format!("Nothing can be saved now: {e}"));
            findings.broken.push(advice);
        }
    }
    let (text, newer) = describe_format(db.format().await.unwrap_or_default());
    line("Memory Format", &text);
    findings.to_do.extend(newer);
    if db.check_fts5_support().await {
        line(
            "SQLite FTS5",
            &format!("{GREEN}✓ Enabled & Compiled{RESET}"),
        );
    } else {
        line(
            "SQLite FTS5",
            &format!("{MAGENTA}✗ Disabled/Missing{RESET}"),
        );
        findings.broken.push(
            "This traz was built with an SQLite that cannot search by words (FTS5). Install a \
             released traz: https://github.com/mithilgirish/traz/releases"
                .to_owned(),
        );
    }
    look_at_backups(db, findings);
    if !safety_cmd::print_doctor_safety(db).await {
        findings
            .to_do
            .push("No safety copy of this memory can be saved. The reason is above.".to_owned());
    }
    // A damaged memory is a reason to run this, not to stop.
    match scrub_cmd::print_doctor_secrets(db).await {
        Ok(true) => {}
        Ok(false) => findings.to_do.push(
            "There are still secrets in the file of this memory. `traz scrub` removes them."
                .to_owned(),
        ),
        Err(_) => findings.broken.push(
            "This memory cannot be read completely. `traz backup --list` shows its backups, and \
             `traz restore` brings one back."
                .to_owned(),
        ),
    }
    if !db.config.wrong_patterns().is_empty() {
        findings.to_do.push(
            "Not every pattern in `secret_patterns` in config.toml is used. The reason is above."
                .to_owned(),
        );
    }
    let prompts = prompt_cmd::describe(db).await;
    let prompts = prompts.unwrap_or_else(|e| format!("cannot be read: {e:#}"));
    line("Your Prompts", &format!("{DIM}{prompts}{RESET}"));
}

/// The line about the format with this number, and what to do if it is newer than this
/// traz.
fn describe_format(number: i64) -> (String, Option<String>) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    if number > MEMORY_FORMAT {
        let text = format!("{YELLOW}⚠ {number}, but this traz knows only {MEMORY_FORMAT}{RESET}");
        let what = "A newer traz has used this memory. Update this one, so that it knows \
                    everything in there: https://github.com/mithilgirish/traz/releases";
        return (text, Some(what.to_owned()));
    }
    if number < MEMORY_FORMAT {
        // It works, but this could not be noted in the file.
        return (format!("{DIM}Not noted in the file{RESET}"), None);
    }
    (format!("{GREEN}✓ {number}, up to date{RESET}"), None)
}

/// Whether the tools on this computer start traz.
fn look_at_tools(env: &Env, findings: &mut Findings) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let tools = env.detected();
    if tools.is_empty() {
        line(
            "Tools",
            &format!("{DIM}None that `traz setup` knows{RESET}"),
        );
    }
    for tool in tools {
        let (text, what) = describe_connection(tool, &connection(env, tool));
        line(tool.name(), &text);
        findings.to_do.extend(what);
    }
}

/// The line about a tool, and what to do if it cannot start traz.
fn describe_connection(tool: Tool, connection: &Connection) -> (String, Option<String>) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let setup = format!("`traz setup {}`", tool.command_name());
    // Setup leaves the files of a project alone.
    let how = |server: &Server| match server.file {
        Some(file) => format!("The command is in {file} in this project. Set it to `traz`."),
        None => format!("{setup} changes that."),
    };
    let text = match connection {
        Connection::This => format!("{GREEN}✓ Connected{RESET}"),
        Connection::Other(server) => format!(
            "{GREEN}✓ Connected{RESET}, but not to the traz that runs now: {}. {}",
            server.command,
            how(server)
        ),
        Connection::Broken(server) => {
            let command = &server.command;
            let text = format!("{MAGENTA}✗ Starts `{command}`, which is not there{RESET}");
            let what = format!(
                "{} cannot start traz: `{command}` is not on this computer. {}",
                tool.name(),
                how(server)
            );
            return (text, Some(what));
        }
        Connection::Off => format!("{DIM}Switched off in the tool{RESET}"),
        Connection::None => format!("{DIM}Not connected. {setup} connects it.{RESET}"),
    };
    (text, None)
}

async fn look_at_model(config: &TrazConfig, db: Option<&Db>, findings: &mut Findings) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let is_on = config.embeddings_enabled;
    line(
        "Config Status",
        &match is_on {
            true => format!("{GREEN}Enabled{RESET}"),
            false => format!("{DIM}Disabled{RESET}"),
        },
    );
    let name = traz_embeddings::MODEL_NAME;
    if !traz_embeddings::is_embedding_model_downloaded() {
        if is_on {
            line(
                "ONNX Model",
                &format!("{MAGENTA}✗ Not downloaded{RESET} ({name})"),
            );
            findings.to_do.push(
                "Search by meaning is on, but its model is missing. `traz init \
                 --with-embeddings` downloads it."
                    .to_owned(),
            );
        } else {
            let how = "optional: `traz init --with-embeddings`";
            line("ONNX Model", &format!("{DIM}Not downloaded ({how}){RESET}"));
        }
        return;
    }
    if !is_on {
        line(
            "ONNX Model",
            &format!("{DIM}Downloaded, but not in use{RESET} ({name})"),
        );
        return;
    }
    let start = Instant::now();
    let made = tokio::task::spawn_blocking(|| traz_embeddings::embed_text("traz doctor")).await;
    match made.unwrap_or_else(|e| Err(e.into())) {
        Ok(_) => {
            let seconds = start.elapsed().as_secs_f32();
            line(
                "ONNX Model",
                &format!("{GREEN}✓ Works{RESET} ({name}, ready in {seconds:.1} s)"),
            );
        }
        Err(e) => {
            line(
                "ONNX Model",
                &format!("{MAGENTA}✗ Does not work{RESET} ({name})"),
            );
            findings.to_do.push(traz_embeddings::explain(&e));
            return;
        }
    }
    let Some(db) = db else { return };
    match db.count_events_without_vector().await {
        Ok(0) => line(
            "Embeddings",
            &format!("{GREEN}✓ Every event has one{RESET}"),
        ),
        // Nothing waits for those of new events.
        Ok(missing) if missing <= traz_db::ADDED_BY_A_SEARCH as u64 => {
            let missing = count(missing, "new event");
            line(
                "Embeddings",
                &format!("{GREEN}✓{RESET} The next search makes those of {missing}"),
            );
        }
        Ok(missing) => {
            let missing = count(missing, "event");
            line(
                "Embeddings",
                &format!("{YELLOW}⚠ Missing for {missing}{RESET}"),
            );
            findings.to_do.push(hint_to_backfill(&missing));
        }
        Err(e) => {
            line(
                "Embeddings",
                &format!("{MAGENTA}✗ Cannot be read: {e:#}{RESET}"),
            );
            let what = format!("The embeddings cannot be read: {e:#}");
            findings.to_do.push(what);
        }
    }
}

/// What to do about `missing`, such as "3 events", that have no embedding.
pub fn hint_to_backfill(missing: &str) -> String {
    format!(
        "Search by meaning does not find {missing} yet. traz changes that bit by bit while an AI \
         tool uses it, and `traz backfill-embeddings` at once."
    )
}

/// Whether git commits and Claude Code turns are being recorded for the repository in
/// the current directory, which may not want its commits recorded.
async fn look_at_recording(config: &TrazConfig, db: Option<&Db>, findings: &mut Findings) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let Some(root) = git::repo_root_of_cwd() else {
        line("Git Hooks", &format!("{DIM}Not in a git repository{RESET}"));
        return;
    };
    let recorded = match db {
        Some(db) => Recorded::of(db).await.ok().flatten(),
        None => None,
    };
    let are_recorded = || {
        let recorded = recorded.as_ref();
        recorded.is_some_and(|it| records_commits(&root, it))
    };
    fn list<S: PartialEq>(items: &[(&str, S)], state: S) -> String {
        let items = items.iter().filter(|(_, it)| *it == state);
        items.map(|(name, _)| *name).collect::<Vec<_>>().join(", ")
    }
    let has_traz = |(_, state): &(&str, HookState)| {
        !matches!(state, HookState::Missing | HookState::LeftAlone)
    };
    let hooks = match git::installed_hooks(&root) {
        Ok(hooks) if !config.git_hooks && !hooks.iter().any(has_traz) => {
            format!("{DIM}Not installed. Run `traz init` if you want them after all.{RESET}")
        }
        Ok(hooks) => match git::custom_hooks_path(&root) {
            Some(custom) if hooks.iter().any(|(_, it)| *it != HookState::On) => {
                if are_recorded() {
                    format!("{GREEN}✓ Commits are recorded{RESET} by the hooks in `{custom}`")
                } else {
                    findings.to_do.push(format!(
                        "Your commits are not recorded: git uses the hooks in `{custom}` \
                         (core.hooksPath). Add `traz capture` to its post-commit hook."
                    ));
                    format!("{YELLOW}⚠ Not installed: git uses the hooks in `{custom}`{RESET}")
                }
            }
            _ => {
                let mut parts = Vec::new();
                let on = list(&hooks, HookState::On);
                if !on.is_empty() {
                    parts.push(format!("{GREEN}✓ {on}{RESET}"));
                }
                for (state, what) in [
                    (HookState::Missing, "missing"),
                    (HookState::OutOfDate, "out of date"),
                ] {
                    let names = list(&hooks, state);
                    if !names.is_empty() {
                        findings.to_do.push(format!(
                            "Git hooks are {what} ({names}). `traz init` puts that right, or says why \
                             it cannot."
                        ));
                        parts.push(format!("{YELLOW}⚠ {names}: {what}{RESET}"));
                    }
                }
                for (state, why) in [
                    (
                        HookState::LeftAlone,
                        "not a shell script, so traz leaves it alone",
                    ),
                    (
                        HookState::Skipped,
                        "can end (`exit`, `exec`, `set -e`) before it gets to traz",
                    ),
                ] {
                    let names = list(&hooks, state);
                    if names.is_empty() {
                        continue;
                    }
                    parts.push(format!("{YELLOW}⚠ {names}: {why}{RESET}"));
                    if names.contains("post-commit") && !are_recorded() {
                        findings.to_do.push(
                            "Your commits are not recorded, because of your own post-commit hook: \
                             see above. Add `traz capture` to it where it gets to it, and make \
                             sure that the file is executable."
                                .to_owned(),
                        );
                    }
                }
                parts.join("  ")
            }
        },
        Err(e) => {
            let what = format!("traz cannot look at the git hooks: {e:#}");
            findings.to_do.push(what);
            format!("{MAGENTA}✗ {e:#}{RESET}")
        }
    };
    line("Git Hooks", &hooks);
    if let Some(error) = git::last_hook_error(&root) {
        let text = format!("{YELLOW}{error}{RESET} (see .git/traz-hooks.log)");
        line("Last Hook Error", &text);
    }
    // Nothing empties that log, so an error in it can be an old one.
    if recorded.is_some() && stopped(&root, recorded.as_ref()) == Some(Stopped::LastCommit) {
        findings.to_do.push(
            "The git hook failed for the last commit, so it is not in the memory. `traz capture` \
             records it. The reason is above."
                .to_owned(),
        );
    }
    let claude = claude_settings::installed_claude_hooks(&root);
    let claude = if claude.iter().all(|(_, on)| *on) {
        format!(
            "{GREEN}✓ Turns are recorded ({}){RESET}",
            list(&claude, true)
        )
    } else if claude.iter().any(|(_, on)| *on) {
        let missing = list(&claude, false);
        findings.to_do.push(format!(
            "Hooks that record what Claude Code does are missing ({missing}). `traz setup claude` \
             adds them."
        ));
        format!("{YELLOW}⚠ Hooks missing: {missing}{RESET}")
    } else {
        format!("{DIM}Not recording turns. Run `traz setup claude` to add the hooks.{RESET}")
    };
    line("Claude Code", &claude);
}

fn look_at_backups(db: &Db, findings: &mut Findings) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let Some(dir) = db.backup_dir() else {
        line("Backups", &format!("{DIM}None (in-memory database){RESET}"));
        return;
    };
    line("Backup Folder", &dir.display().to_string());
    let backups = match db.backups() {
        Ok(backups) => backups,
        Err(e) => {
            line(
                "Backups",
                &format!("{MAGENTA}✗ Could not list: {e:#}{RESET}"),
            );
            let what = format!("The backups cannot be listed: {e:#}");
            findings.to_do.push(what);
            return;
        }
    };
    let is_automatic = |backup: &&Backup| backup.kind == BackupKind::Automatic;
    let automatic = backups.iter().filter(is_automatic).count();
    let manual = backups.len() - automatic;
    let policy = match db.config.backup_keep {
        0 => format!("{YELLOW}automatic backups off (backup_keep = 0){RESET}"),
        keep => format!("keeping the newest {keep} automatic"),
    };
    let text = format!("{automatic} automatic, {manual} manual ({policy})");
    line("Backups", &text);
    let latest = backups.first().map(backup_cmd::describe);
    let latest = latest.unwrap_or_else(|| format!("{DIM}None yet{RESET}"));
    line("Latest Backup", &latest);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_says_everything_there_is_to_do() {
        let mut findings = Findings::default();
        let lines = findings.summary();
        assert!(lines.len() == 1 && lines[0].contains("fully healthy"));

        findings.to_do.push("Update it.".to_owned());
        let lines = findings.summary();
        assert!(lines[0].contains("traz works, but"), "{lines:?}");
        assert_eq!(lines[1..], ["   - Update it."]);

        findings.broken.push("The disk is full.".to_owned());
        let lines = findings.summary();
        assert!(lines[0].contains("does not work"), "{lines:?}");
        assert_eq!(lines[1], "   - The disk is full.");
        assert!(lines[2].contains("something else to do"), "{lines:?}");
        assert_eq!(lines[3..], ["   - Update it."]);
    }

    #[test]
    fn it_says_why_the_terminal_gets_what() {
        // Tests have no terminal, or that of whoever runs them.
        for (name, text) in &describe_terminal(screen::out())[1..] {
            assert!(text.contains(" (") && text.ends_with(')'), "{name}: {text}");
        }
    }

    #[test]
    fn a_tool_that_cannot_start_traz_is_something_to_do() {
        let of = |connection| describe_connection(Tool::Codex, &connection);
        let server = |command: &str, file| Server {
            command: command.to_owned(),
            file,
        };
        let (text, what) = of(Connection::Broken(server("/gone/traz", None)));
        assert!(text.contains("`/gone/traz`, which is not there"), "{text}");
        let what = what.unwrap();
        assert!(what.starts_with("Codex cannot start traz"), "{what}");
        assert!(what.contains("`traz setup codex`"), "{what}");

        // Setup would change another file.
        let shared = Some(".mcp.json");
        let (_, what) = of(Connection::Broken(server("/gone/traz", shared)));
        let what = what.unwrap();
        assert!(what.contains("The command is in .mcp.json"), "{what}");
        assert!(!what.contains("traz setup"), "{what}");

        for (connection, expected) in [
            (Connection::This, "Connected"),
            (Connection::Other(server("/old/traz", None)), "/old/traz"),
            (Connection::Off, "Switched off"),
            (Connection::None, "`traz setup codex`"),
        ] {
            let (text, what) = of(connection);
            assert!(text.contains(expected), "{text}");
            assert_eq!(what, None);
        }
    }

    #[test]
    fn a_memory_of_a_newer_traz_asks_for_an_update() {
        assert_eq!(describe_format(MEMORY_FORMAT).1, None);
        assert_eq!(describe_format(0).1, None);
        let (text, what) = describe_format(MEMORY_FORMAT + 1);
        assert!(text.contains("knows only"), "{text}");
        assert!(what.unwrap().contains("Update this one"));
    }

    #[tokio::test]
    async fn a_memory_that_cannot_be_used_is_not_healthy() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing of whoever runs the tests.
        let config = |file: &str| TrazConfig {
            embeddings_enabled: false,
            live_agents: false,
            safety_dir: None,
            ..TrazConfig::load(dir.path().join(file)).unwrap()
        };
        assert!(run(&config("traz.db")).await);

        let damaged = config("damaged.db");
        std::fs::write(&damaged.db_path, "This is a text. ".repeat(512)).unwrap();
        assert!(!run(&damaged).await);
    }
}
