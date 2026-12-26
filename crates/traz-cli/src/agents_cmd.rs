//! `traz agents`: what the coding agents on this computer are doing, and the
//! hooks with which they and the shells say so.

use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use traz_core::{LiveAgent, LiveStatus, TrazConfig};
use traz_db::LiveStore;
use traz_integrations::setup::{Env, Tool};
use traz_integrations::shell::{self, Shell};
use traz_integrations::{live, live_hooks, process};

use crate::cli::{AgentsCommand, Commands};
use crate::completions_cmd;
use crate::display::{get_colors, print_empty, print_header, print_info, print_success, shorten};

/// What `traz hook` is called with by a shell in place of an agent.
const SHELL: &str = "shell";

/// How long a chat that was closed stays in the list.
const LISTED: TimeDelta = TimeDelta::hours(24);

/// Runs `command` if it needs no memory, and gives it back if it does. Agents and
/// shells wait for some of these, and in any folder.
pub async fn run_without_memory(command: Commands) -> Result<Option<Commands>> {
    match command {
        Commands::Hook { platform, event } if platform == SHELL || live::is_only_live(&event) => {
            run_hook(&platform, &event).await;
        }
        Commands::ShellHook { shell } => print_shell_hook(shell),
        Commands::Completions { shell } => completions_cmd::run(shell),
        Commands::Agents { command: None } if on_a_terminal() => {
            return Ok(Some(Commands::Agents { command: None }));
        }
        Commands::Agents { command } => run_agents(command).await?,
        command => return Ok(Some(command)),
    }
    Ok(None)
}

fn on_a_terminal() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// `traz agents <command>`, and `traz agents` in a pipe.
async fn run_agents(command: Option<AgentsCommand>) -> Result<()> {
    let list = AgentsCommand::List {
        all: false,
        json: false,
    };
    let mut config = TrazConfig::resolve();
    match command.unwrap_or(list) {
        AgentsCommand::List { all, json } => print_list(&config, all, json).await,
        AgentsCommand::Clear => clear(&config).await,
        AgentsCommand::On => turn_on(&mut config),
        AgentsCommand::Off => turn_off(&mut config).await,
    }
}

// ── What agents and shells call ─────────────────────────────────────

/// `traz hook <agent> <event>`, for what an agent does right now, and `traz hook
/// shell start` or `end`. Whatever goes wrong here, the agent and the shell go on.
async fn run_hook(platform: &str, event: &str) {
    let heard = if platform == SHELL {
        shell::hear(event).await
    } else {
        live::hear(platform, event, &read_input()).await.map(drop)
    };
    // They can have closed both, and that is no reason to fail.
    let answer = live::answer(platform, event);
    if platform != SHELL && !answer.is_empty() {
        let _ = writeln!(std::io::stdout(), "{answer}");
    }
    if let Err(e) = heard {
        let _ = writeln!(std::io::stderr(), "traz: {e:#}");
    }
}

/// Take in what an agent does right now from a hook with which traz also records
/// its work. Returns what the agent should know about the others that work in the
/// same project, for a hook that can tell it.
pub async fn hear(platform: &str, event: &str, input: &str) -> Option<String> {
    let tell = async {
        match live::hear(platform, event, input).await? {
            Some(heard) if matches!(event, "context" | "session-init") => {
                heard.others_at_work().await
            }
            _ => Ok(None),
        }
    };
    // Recording goes on without it.
    let told: Result<_> = tell.await;
    told.unwrap_or_else(|e| {
        let _ = writeln!(std::io::stderr(), "traz: {e:#}");
        None
    })
}

/// The coding agents at work in the project that `dir` is in, without the one
/// that runs this, if one does.
pub async fn others_at_work(config: &TrazConfig, dir: &Path) -> Result<live::Others> {
    let Some(project) = live::project_of(config, dir) else {
        return Ok(live::Others::default());
    };
    let agents = live::known(config.live_store().as_deref()).await?;
    let ancestors = process::ancestors();
    Ok(live::others_among(
        &agents,
        &project,
        &ancestors,
        Utc::now(),
    ))
}

/// What the agent has written for its hook. Some never close the input, so it
/// ends with the JSON in it, or when nothing comes for a while.
fn read_input() -> String {
    const PATIENCE: Duration = Duration::from_secs(2);
    let (sender, parts) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut part = vec![0; 64 * 1024];
        while let Ok(read @ 1..) = input.read(&mut part) {
            if sender.send(part[..read].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut all = Vec::new();
    while let Ok(part) = parts.recv_timeout(PATIENCE) {
        all.extend(part);
        if is_whole(&all) {
            break;
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// Whether `input` is a whole JSON object.
fn is_whole(input: &[u8]) -> bool {
    input.trim_ascii_end().last() == Some(&b'}')
        && serde_json::from_slice::<serde_json::Value>(input).is_ok()
}

/// `traz shell-hook <shell>`.
fn print_shell_hook(shell: Shell) {
    let bin = std::env::current_exe().unwrap_or_else(|_| "traz".into());
    let _ = std::io::stdout().write_all(shell.script(&bin).as_bytes());
}

// ── What people call ────────────────────────────────────────────────

async fn print_list(config: &TrazConfig, all: bool, json: bool) -> Result<()> {
    let now = Utc::now();
    let mut agents = live::known(config.live_db.as_deref()).await?;
    let known = agents.len();
    agents.retain(|agent| all || agent.is_open() || now - agent.last_change() < LISTED);
    if json {
        print_data!("{}", serde_json::to_string_pretty(&agents)?);
        return Ok(());
    }
    if agents.is_empty() {
        print_empty(&match (config.live_store(), known) {
            (None, _) => format!(
                "traz does not keep what your agents are doing. {}",
                why_off(config)
            ),
            (Some(_), 0) => {
                "No coding agents at work. `traz doctor` shows which of yours tell traz \
                             what they do."
                    .to_owned()
            }
            (Some(_), known) => format!(
                "No coding agents at work since yesterday. {known} from before: `traz agents list \
                 --all`."
            ),
        });
        return Ok(());
    }
    print_header(&format!(
        "Coding agents on this computer ({})",
        agents.len()
    ));
    let names = agents.iter().map(|agent| live::agent_name(&agent.agent));
    let width = names.map(|name| name.chars().count()).max().unwrap_or(0);
    for agent in &agents {
        for line in entry(agent, width, now) {
            println!("  {line}");
        }
    }
    println!();
    Ok(())
}

/// An agent in the list: its name, what it is doing and where, and below that its
/// task and what else there is to say.
fn entry(agent: &LiveAgent, width: usize, now: DateTime<Utc>) -> Vec<String> {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let color = match agent.status {
        LiveStatus::Waiting | LiveStatus::Stale => YELLOW,
        LiveStatus::Running => CYAN,
        LiveStatus::Completed => GREEN,
        LiveStatus::Failed => MAGENTA,
        LiveStatus::Idle | LiveStatus::Stopped => DIM,
    };
    let mut about = vec![agent.place().to_owned()];
    about.retain(|place| !place.is_empty());
    about.extend(agent.branch.clone());
    about.extend(agent.process_label());
    match agent.files.len() {
        0 => {}
        1 => about.push("1 file".to_owned()),
        files => about.push(format!("{files} files")),
    }
    let mut lines = vec![format!(
        "{color}{}{RESET} {BOLD}{:<width$}{RESET}  {color}{}{RESET}  {DIM}[{}]{RESET}",
        agent.status.mark(),
        live::agent_name(&agent.agent),
        agent.state(now),
        about.join(" · "),
    )];
    if let Some(task) = &agent.task {
        lines.push(format!("  {:width$}  {}", "", shorten(task, 100)));
    }
    if let Some(detail) = &agent.detail {
        lines.push(format!(
            "  {:width$}  {DIM}{}{RESET}",
            "",
            shorten(detail, 100)
        ));
    }
    lines
}

async fn clear(config: &TrazConfig) -> Result<()> {
    // This also finds the ones whose program is gone.
    let known = live::known(config.live_db.as_deref()).await?;
    let removed = match &config.live_db {
        Some(store) if !known.is_empty() => LiveStore::open(store).await?.clear(None).await?,
        _ => 0,
    };
    match removed {
        0 => print_empty("No agent is done with its task, so there is nothing to clear."),
        1 => print_success("Removed 1 agent that is done with its task."),
        _ => print_success(&format!(
            "Removed {removed} agents that are done with their tasks."
        )),
    }
    Ok(())
}

fn turn_on(config: &mut TrazConfig) -> Result<()> {
    config.set_live_agents(true)?;
    if config.live_agents {
        print_success("traz keeps what your coding agents are doing. `traz agents` shows it.");
        print_info("`traz doctor` says which of them tell traz about it already.");
    } else {
        print_success("traz keeps what your coding agents are doing, but not in this project.");
        print_info(why_off(config));
    }
    Ok(())
}

async fn turn_off(config: &mut TrazConfig) -> Result<()> {
    config.set_live_agents(false)?;
    if let Some(store) = config.live_db.as_ref().filter(|store| store.exists()) {
        LiveStore::open(store).await?.forget_all().await?;
    }
    print_success(
        "traz does not keep what your coding agents are doing any more, and has forgotten what \
         it knew.",
    );
    print_info("Their hooks stay in place and do nothing. `traz agents on` turns it on again.");
    Ok(())
}

/// What turns it on where it is off.
fn why_off(config: &TrazConfig) -> &'static str {
    if config.keeps_live_agents() {
        "This project says so: `live_agents = false` in its .traz/config.toml."
    } else {
        "`traz agents on` changes that."
    }
}

/// The lines of `traz doctor` about what the agents are doing. Returns what is wrong with
/// the file that keeps it, if anything is.
pub async fn print_doctor(config: &TrazConfig) -> Option<String> {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let label = "     - Live Agents:     ";
    let Some(store) = config.live_store() else {
        println!("{label} {DIM}Off. {}{RESET}", why_off(config));
        return None;
    };
    let mut wrong = None;
    let known = match live::known(Some(&store)).await {
        Ok(known) => {
            let busy = known.iter().filter(|agent| agent.is_busy()).count();
            println!(
                "{label} {GREEN}✓ {busy} at work{RESET} (`traz agents` shows them; {})",
                store.display()
            );
            known
        }
        Err(e) => {
            let e = format!("Could not read {}: {e:#}", store.display());
            println!("{label} {MAGENTA}✗ {e}{RESET}");
            wrong = Some(e);
            Vec::new()
        }
    };
    let project = traz_integrations::git::repo_root_of_cwd()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    if let Ok(env) = Env::new(project) {
        for line in hook_lines(&env, &known) {
            println!("{line}");
        }
    }
    wrong
}

/// Which of the tools on this computer say what they are doing.
fn hook_lines(env: &Env, known: &[LiveAgent]) -> Vec<String> {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let tools = env.detected().into_iter();
    let tools: Vec<_> = tools
        .filter_map(|tool| Some((tool, live_hooks::are_installed(env, tool)?)))
        .collect();
    let names = |on: bool| {
        let tools = tools.iter().filter(|(_, is_on)| *is_on == on);
        tools.map(|(tool, _)| tool.name()).collect::<Vec<_>>()
    };
    let label = "     - Live Hooks:      ";
    let mut lines = Vec::new();
    let (on, off) = (names(true), names(false));
    if !on.is_empty() {
        lines.push(format!("{label} {GREEN}✓ {}{RESET}", on.join(", ")));
    }
    if !off.is_empty() {
        let how = match tools.iter().filter(|(_, on)| !on).collect::<Vec<_>>()[..] {
            [(tool, _)] => format!("traz setup {}", tool.command_name()),
            _ => "traz init".to_owned(),
        };
        lines.push(format!(
            "{label} {DIM}None in {}. `{how}` adds them.{RESET}",
            off.join(", ")
        ));
    }
    let codex = Tool::Codex;
    let is_silent = !known.iter().any(|agent| agent.agent == codex.id());
    if tools.contains(&(codex, true)) && is_silent {
        lines.push(format!(
            "{label} {DIM}Codex runs them only after you trust them: type /hooks in it.{RESET}"
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use traz_core::{LiveNews, LiveProcess, LiveReport};

    fn now() -> DateTime<Utc> {
        "2026-12-24T12:00:00Z".parse().unwrap()
    }

    fn agent(news: &[LiveNews]) -> LiveAgent {
        let mut report = LiveReport {
            at: now() - TimeDelta::minutes(5),
            project: Some("/work/shop".into()),
            branch: Some("feat/cart".into()),
            process: Some(LiveProcess {
                pid: 4711,
                started: "1".into(),
            }),
            ..LiveReport::new("codex", "s1", LiveNews::Opened)
        };
        let mut agent = LiveAgent::new(&report);
        for news in news {
            report.news = news.clone();
            agent.hear(&report);
            report.at += TimeDelta::minutes(2);
        }
        agent
    }

    #[test]
    fn an_agent_is_listed_with_its_task_and_place() {
        let asked = LiveNews::Asked {
            task: Some("Fix the cart".into()),
        };
        let edited = |file: &str| LiveNews::Edited { file: file.into() };
        let ask = LiveNews::NeedsUser {
            what: Some("may it run `npm test`?".into()),
        };
        assert_eq!(
            entry(&agent(&[asked.clone(), edited("a.rs"), ask]), 6, now()),
            [
                "? Codex   waiting for the user for 1m  [shop · feat/cart · PID 4711 · 1 file]",
                "          Fix the cart",
                "          may it run `npm test`?",
            ]
        );
        let closed = LiveNews::Closed { exit_code: None };
        let edits = [asked, edited("a.rs"), closed];
        assert_eq!(
            entry(&agent(&edits), 5, now())[0],
            "■ Codex  stopped 1m ago after 4m  [shop · feat/cart · 1 file]"
        );
        assert_eq!(
            entry(&agent(&[]), 5, now()),
            ["○ Codex  idle  [shop · feat/cart · PID 4711]"]
        );
    }

    #[test]
    fn the_input_of_a_hook_ends_with_the_json_in_it() {
        assert!(is_whole(br#"{"session_id":"a","tool_input":{}}"#));
        assert!(is_whole(b"{}\r\n"));
        for part in ["", "\n", "{", r#"{"tool_input":{}"#, r#"{"a":"}"#, "{}}"] {
            assert!(!is_whole(part.as_bytes()), "{part}");
        }
    }

    #[test]
    fn doctor_says_which_tools_tell_traz_what_they_do() {
        let dir = tempfile::tempdir().unwrap();
        for tool in [".codex", ".cursor", ".gemini"] {
            std::fs::create_dir_all(dir.path().join(tool)).unwrap();
        }
        let env = Env {
            home: dir.path().to_path_buf(),
            project: dir.path().join("project"),
            folder: dir.path().join("project"),
            traz_bin: "traz".into(),
            find_command: |_| None,
            folder_variable: |_| None,
            wants_live: true,
        };
        let label = "     - Live Hooks:      ";
        // Gemini CLI has none, and is left out.
        assert_eq!(
            hook_lines(&env, &[]),
            [format!(
                "{label} None in Codex, Grok Build. `traz init` adds them."
            )]
        );
        traz_integrations::setup::setup(&env, Tool::Codex);
        let trust =
            format!("{label} Codex runs them only after you trust them: type /hooks in it.");
        let grok = format!("{label} None in Grok Build. `traz setup grok` adds them.");
        let on = format!("{label} ✓ Codex");
        assert_eq!(hook_lines(&env, &[]), [on.clone(), grok.clone(), trust]);
        // Once it has said something, it is clear that they run.
        assert_eq!(hook_lines(&env, &[agent(&[])]), [on, grok]);
    }

    #[tokio::test]
    async fn only_what_needs_no_memory_runs_without_one() {
        for command in [
            Commands::Doctor,
            Commands::Hook {
                platform: "claude-code".into(),
                event: "file-edit".into(),
            },
        ] {
            let name = format!("{command:?}");
            let back = run_without_memory(command).await.unwrap();
            assert_eq!(back.map(|command| format!("{command:?}")), Some(name));
        }
    }
}
