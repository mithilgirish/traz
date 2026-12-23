//! `traz prompts`: the saved prompts on the command line.

use std::path::Path;

use anyhow::{Context, Result};
use traz_core::prompt::{Prompt, prompt_label};
use traz_db::Db;

use crate::cli::{LISTED_PROMPTS, PromptsCommand};
use crate::confirm::Confirmation;
use crate::display::{
    get_colors, print_empty, print_header, print_info, print_success, print_warning, relative_time,
    shorten,
};

/// `traz prompts [<command>]`.
pub async fn run_prompts(db: &Db, command: Option<PromptsCommand>) -> Result<()> {
    let list = PromptsCommand::List {
        limit: LISTED_PROMPTS,
        json: false,
    };
    match command.unwrap_or(list) {
        PromptsCommand::List { limit, json } => print_list(db, "", limit, json).await?,
        PromptsCommand::Search { words, limit, json } => {
            print_list(db, &words.join(" "), limit, json).await?
        }
        PromptsCommand::Show { id, json } => run_show(db, id, json).await?,
        PromptsCommand::On => {
            turn(db, true)?;
            if !records_claude(&project()) {
                print_warning(
                    "Claude Code is not connected to traz here, so there is nothing to save yet. \
                     Run `traz setup claude`.",
                );
            }
        }
        PromptsCommand::Off => {
            turn(db, false)?;
            let saved = db.count_prompts().await?;
            if saved > 0 {
                print_info(&format!(
                    "{saved} saved prompt(s) stay. `traz prompts delete --all` deletes them."
                ));
            }
        }
        PromptsCommand::Delete { ids, all, yes } => {
            let ids = (!all).then_some(ids);
            delete(db, ids, Confirmation::from_yes(yes)).await?;
        }
    }
    Ok(())
}

/// `traz prompts show <prompt>`, and `traz show p12`.
pub async fn run_show(db: &Db, id: i64, json: bool) -> Result<()> {
    let prompt = known(db, id).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&prompt)?);
        return Ok(());
    }
    println!();
    for line in whole(&prompt, db.prompts_around(&prompt).await?) {
        println!("  {line}");
    }
    println!();
    Ok(())
}

/// For `traz init`: ask once whether to save prompts, where Claude Code is
/// connected to traz.
pub fn offer(db: &Db, project: &Path, confirmation: Confirmation<'_>) -> Result<()> {
    let Confirmation::Ask(ask) = confirmation else {
        return Ok(());
    };
    if db.config.save_prompts.is_some() || !records_claude(project) {
        return Ok(());
    }
    println!();
    print_info(
        "traz can also save every prompt you give Claude Code here, with the start of the reply. \
         They stay on this computer, apart from the timeline. AI tools that are connected to traz \
         can read them, and are told to do so only when you ask. Secrets that traz recognises are \
         hidden.",
    );
    turn(db, ask("  Save your prompts?"))
}

fn turn(db: &Db, on: bool) -> Result<()> {
    db.config.clone().set_save_prompts(on)?;
    if on {
        print_success(
            "Your prompts to Claude Code are saved from now on. `traz prompts` lists them.",
        );
    } else {
        print_success("Your prompts are not saved. `traz prompts on` changes that.");
    }
    Ok(())
}

/// Delete the prompts `ids`, or all of them. Returns whether it went ahead.
async fn delete(db: &Db, ids: Option<Vec<i64>>, confirmation: Confirmation<'_>) -> Result<bool> {
    let ids = ids.map(|mut ids| {
        ids.sort_unstable();
        ids.dedup();
        ids
    });
    let prompts = match &ids {
        Some(ids) => {
            let mut prompts = Vec::new();
            for id in ids {
                prompts.push(known(db, *id).await?);
            }
            prompts
        }
        None => db.prompts("", usize::MAX).await?,
    };
    if prompts.is_empty() {
        print_empty("No prompts are saved.");
        return Ok(false);
    }
    let count = prompts.len();
    let events = events_of(&prompts);
    if matches!(confirmation, Confirmation::Ask(_)) {
        if ids.is_some() {
            print_info("These prompts will be deleted for good:");
            for prompt in &prompts {
                println!("    {} {}", prompt.label(), shorten(&prompt.title(), 100));
            }
        }
        if let Some(events) = &events {
            print_info(&format!(
                "What came of them stays in the timeline, and can hold their text, too: {events}."
            ));
        }
    }
    let which = match ids {
        Some(_) => format!("{count} prompt(s)"),
        None => format!("all {count} prompts"),
    };
    let yes = match confirmation {
        Confirmation::Given => true,
        Confirmation::Ask(ask) => ask(&format!("  Delete {which} for good?")),
        Confirmation::Unavailable => anyhow::bail!(
            "Refusing to delete {which} without confirmation: input is not a terminal. \
             Re-run with --yes to go ahead; nothing was deleted"
        ),
    };
    if !yes {
        print_info("Cancelled. Nothing was deleted.");
        return Ok(false);
    }
    let deleted = db.delete_prompts(ids.as_deref()).await?;
    print_success(&format!("Deleted {deleted} prompt(s)."));
    if let Some(events) = events {
        print_info(&format!(
            "The timeline can still hold their text, in {events}. `traz delete <id>` deletes an \
             event."
        ));
    }
    print_info(
        "Backups and safety copies from before can still hold them, until newer ones replace those.",
    );
    Ok(true)
}

/// The events that came of `prompts`, by their numbers. They have the prompt as
/// their title, so deleting it does not remove its text.
fn events_of(prompts: &[Prompt]) -> Option<String> {
    const NAMED: usize = 20;
    let mut ids: Vec<i64> = prompts.iter().flat_map(|p| p.events.clone()).collect();
    ids.sort_unstable();
    ids.dedup();
    let named: Vec<_> = ids.iter().take(NAMED).map(i64::to_string).collect();
    let named = named.join(", ");
    match ids.len() {
        0 => None,
        1 => Some(format!("event {named}")),
        n if n <= NAMED => Some(format!("events {named}")),
        n => Some(format!("events {named} and {} more", n - NAMED)),
    }
}

/// The prompt `id`, or an error that says there is none.
async fn known(db: &Db, id: i64) -> Result<Prompt> {
    let prompt = db.get_prompt(id).await?;
    prompt.with_context(|| format!("There is no saved prompt {}", prompt_label(id)))
}

fn project() -> std::path::PathBuf {
    traz_integrations::git::repo_root_of_cwd()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

/// Whether Claude Code tells traz about its turns in `project`.
fn records_claude(project: &Path) -> bool {
    traz_integrations::claude_settings::installed_claude_hooks(project)
        .iter()
        .all(|(_, on)| *on)
}

/// For `traz doctor`.
pub async fn describe(db: &Db) -> Result<String> {
    let saved = db.count_prompts().await?;
    Ok(match (db.config.saves_prompts(), saved) {
        (true, _) => format!("saved ({saved} so far)"),
        (false, 0) => "not saved. `traz prompts on` saves them".to_owned(),
        (false, _) => format!("not saved any more ({saved} from before)"),
    })
}

// ── Output ──────────────────────────────────────────────────────────

/// List the latest prompts that match `query`.
async fn print_list(db: &Db, query: &str, limit: usize, json: bool) -> Result<()> {
    let mut prompts = db.prompts(query, limit.saturating_add(1)).await?;
    let more = prompts.len() > limit;
    prompts.truncate(limit);
    if json {
        println!("{}", serde_json::to_string_pretty(&prompts)?);
        return Ok(());
    }
    if prompts.is_empty() {
        print_empty(&match (query, db.config.saves_prompts()) {
            ("", true) => "No prompts yet. They are saved as you use Claude Code.".to_owned(),
            ("", false) => {
                "traz does not save your prompts. `traz prompts on` changes that.".to_owned()
            }
            _ => format!("No saved prompt matches \"{query}\"."),
        });
        return Ok(());
    }
    print_header(&match query {
        "" => format!("Saved prompts ({})", db.count_prompts().await?),
        _ => format!("Prompts that match \"{query}\""),
    });
    let width = prompts.iter().map(|p| p.label().len()).max().unwrap_or(0);
    for prompt in &prompts {
        for line in entry(prompt, width) {
            println!("  {line}");
        }
    }
    if more {
        print_info(&format!(
            "These are the latest {limit}. For more: --limit {}",
            limit * 5
        ));
    }
    println!();
    Ok(())
}

/// A prompt in a list: its number, its first line and where it was given, and
/// below that the start of the reply.
fn entry(prompt: &Prompt, width: usize) -> Vec<String> {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let mut about = vec![relative_time(&prompt.asked_at)];
    about.extend(prompt.branch.clone().filter(|branch| !branch.contains(' ')));
    match prompt.files.len() {
        0 => {}
        1 => about.push("1 file".to_owned()),
        files => about.push(format!("{files} files")),
    }
    let mut lines = vec![format!(
        "{CYAN}{:<width$}{RESET}  {BOLD}{}{RESET}  {DIM}[{}]{RESET}",
        prompt.label(),
        shorten(&prompt.title(), 100),
        about.join(" · "),
    )];
    if let Some(reply) = prompt.reply_title() {
        lines.push(format!(
            "{:width$}  {DIM}{}{RESET}",
            "",
            shorten(&reply, 100)
        ));
    }
    lines
}

/// All of a prompt, with the ones before and after it in the same chat.
fn whole(prompt: &Prompt, around: [Option<Prompt>; 2]) -> Vec<String> {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let mut about = vec![prompt.tool.clone(), relative_time(&prompt.asked_at)];
    about.extend(prompt.place());
    let mut lines = vec![
        format!(
            "{CYAN}{}{RESET} {DIM}· {}{RESET}",
            prompt.label(),
            about.join(" · ")
        ),
        String::new(),
    ];
    lines.extend(
        prompt
            .text
            .lines()
            .map(|line| format!("{BOLD}{line}{RESET}")),
    );
    lines.push(String::new());
    match &prompt.reply {
        Some(reply) => {
            lines.push(format!("{DIM}Reply:{RESET}"));
            lines.extend(reply.lines().map(str::to_owned));
        }
        None => lines.push(format!("{DIM}(no reply was saved){RESET}")),
    }
    let mut facts = Vec::new();
    if !prompt.files.is_empty() {
        facts.push(("Files", prompt.files.join(", ")));
    }
    if !prompt.events.is_empty() {
        let events = prompt.events.iter().map(|id| format!("traz show {id}"));
        facts.push(("Changes", events.collect::<Vec<_>>().join(", ")));
    }
    let around: Vec<_> = [("before", &around[0]), ("after", &around[1])]
        .into_iter()
        .filter_map(|(place, prompt)| Some(format!("{} {place}", prompt.as_ref()?.label())))
        .collect();
    if !around.is_empty() {
        facts.push(("Same chat", around.join(", ")));
    }
    if !facts.is_empty() {
        lines.push(String::new());
    }
    for (name, fact) in facts {
        lines.push(format!("{DIM}{:<10}{RESET} {fact}", format!("{name}:")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use traz_db::{NewPrompt, PromptAnswer};

    /// A database with `texts` as its prompts, all of one chat.
    async fn db_with(texts: &[&str]) -> (Db, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("traz.db");
        let mut db = Db::open(&path).await.unwrap();
        // Its settings go into the same folder, not to the project's.
        db.config.db_path = path;
        db.config.save_prompts = None;
        for text in texts {
            let prompt = NewPrompt {
                tool: "claude-code",
                session_id: Some("chat"),
                branch: Some("main"),
                commit: Some("3f9a2c1"),
                text,
            };
            db.save_prompt(&prompt).await.unwrap();
        }
        (db, dir)
    }

    async fn run(db: &Db, args: &[&str]) -> Result<()> {
        use clap::Parser;
        let args = ["traz", "prompts"].iter().chain(args);
        let Some(crate::cli::Commands::Prompts { command }) =
            crate::cli::Cli::try_parse_from(args)?.command
        else {
            panic!();
        };
        run_prompts(db, command).await
    }

    fn setting(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(dir.path().join("config.toml")).unwrap_or_default()
    }

    #[tokio::test]
    async fn saving_is_turned_on_and_off() {
        let (db, dir) = db_with(&["a"]).await;
        run(&db, &["on"]).await.unwrap();
        assert_eq!(setting(&dir), "save_prompts = true\n");
        run(&db, &["off"]).await.unwrap();
        assert_eq!(setting(&dir), "save_prompts = false\n");
        assert_eq!(db.count_prompts().await.unwrap(), 1, "what is saved stays");
    }

    #[tokio::test]
    async fn init_asks_once_and_only_where_claude_code_is_connected() {
        let (mut db, dir) = db_with(&[]).await;
        let never = |_: &str| -> bool { panic!("must not ask") };
        offer(&db, dir.path(), Confirmation::Ask(&never)).unwrap();

        let traz = Path::new("traz");
        traz_integrations::claude_settings::install_claude_hooks(dir.path(), traz).unwrap();
        for silent in [Confirmation::Given, Confirmation::Unavailable] {
            offer(&db, dir.path(), silent).unwrap();
        }
        assert_eq!(setting(&dir), "", "nobody was asked, so nothing is decided");
        for (answer, stored) in [
            (false, "save_prompts = false\n"),
            (true, "save_prompts = true\n"),
        ] {
            offer(&db, dir.path(), Confirmation::Ask(&|_| answer)).unwrap();
            assert_eq!(setting(&dir), stored);
        }
        for decided in [true, false] {
            db.config.save_prompts = Some(decided);
            offer(&db, dir.path(), Confirmation::Ask(&never)).unwrap();
        }
    }

    #[tokio::test]
    async fn deleting_needs_a_yes_and_known_numbers() {
        let (db, _dir) = db_with(&["a", "b", "c"]).await;
        let left = async || db.count_prompts().await.unwrap();
        let refused = delete(&db, None, Confirmation::Unavailable).await;
        assert!(refused.unwrap_err().to_string().contains("--yes"));
        let no = |_: &str| false;
        assert!(
            !delete(&db, Some(vec![1]), Confirmation::Ask(&no))
                .await
                .unwrap()
        );
        let error = delete(&db, Some(vec![1, 9]), Confirmation::Given).await;
        assert_eq!(
            error.unwrap_err().to_string(),
            "There is no saved prompt p9"
        );
        assert_eq!(left().await, 3);

        let yes = |question: &str| question.contains("Delete 2 prompt(s) for good?");
        let ids = Some(vec![3, 1, 3]);
        assert!(delete(&db, ids, Confirmation::Ask(&yes)).await.unwrap());
        assert_eq!(left().await, 1);
        run(&db, &["delete", "--all", "--yes"]).await.unwrap();
        assert_eq!(left().await, 0);
        assert!(!delete(&db, None, Confirmation::Given).await.unwrap());
    }

    #[tokio::test]
    async fn a_prompt_is_printed_with_what_came_of_it() {
        let (db, _dir) = db_with(&["first", "Fix the test\nIt fails on Windows.", "thanks"]).await;
        let files = ["src/clock.rs".to_owned(), "tests/login.rs".to_owned()];
        let [tool, kind, title] = ["claude-code", "task", "Fix the test"].map(String::from);
        let event = traz_core::Event::new(tool, kind, title, None, None, None);
        db.insert_event(&event).await.unwrap();
        let answer = PromptAnswer {
            reply: Some("Fixed: the clock was read twice.\n\nAll tests pass."),
            files: &files,
            event: Some(&event.uuid),
        };
        db.answer_prompt(2, &answer).await.unwrap();
        // Tests have no terminal, so there are no colours.
        let prompt = known(&db, 2).await.unwrap();
        assert_eq!(
            entry(&prompt, 3),
            [
                "p2   Fix the test  [just now · main · 2 files]",
                "     Fixed: the clock was read twice."
            ]
        );
        let around = db.prompts_around(&prompt).await.unwrap();
        assert_eq!(
            whole(&prompt, around),
            [
                "p2 · claude-code · just now · main at 3f9a2c1",
                "",
                "Fix the test",
                "It fails on Windows.",
                "",
                "Reply:",
                "Fixed: the clock was read twice.",
                "",
                "All tests pass.",
                "",
                "Files:     src/clock.rs, tests/login.rs",
                "Changes:   traz show 1",
                "Same chat: p1 before, p3 after",
            ]
        );
        let first = known(&db, 1).await.unwrap();
        assert_eq!(entry(&first, 2), ["p1  first  [just now · main]"]);

        // Deleting it leaves the event, and that has the prompt as its title.
        assert_eq!(events_of(std::slice::from_ref(&first)), None);
        let mut both = [prompt.clone(), first];
        assert_eq!(events_of(&both).as_deref(), Some("event 1"));
        both[1].events = vec![1, 7];
        assert_eq!(events_of(&both).as_deref(), Some("events 1, 7"));
        both[1].events = (1..=23).collect();
        let events = events_of(&both).unwrap();
        assert!(events.ends_with("19, 20 and 3 more"), "{events}");
        for command in [
            &["list", "-n", "1"][..],
            &["search", "clock"],
            &["show", "p2"],
            &[],
        ] {
            run(&db, command).await.unwrap();
        }
        assert!(run(&db, &["show", "p9"]).await.is_err());
    }
}
