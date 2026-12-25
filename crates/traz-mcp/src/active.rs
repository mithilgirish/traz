//! `traz_active`: what the coding agents are doing right now, so that they can
//! keep out of each other's way.

use std::path::PathBuf;

use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};
use traz_core::{LiveAgent, TrazConfig};
use traz_integrations::live::{self, Others};
use traz_integrations::process::{self, Process};

/// How long a finished task is listed, and how many of them at most.
const DONE_FOR: TimeDelta = TimeDelta::hours(24);
const DONE_LISTED: usize = 5;

/// Where the agents are kept, and the project that this server works for.
#[derive(Debug)]
pub(crate) struct Live {
    store: PathBuf,
    project: Option<String>,
}

impl Live {
    /// `None` if it is not kept what agents do in this project.
    pub(crate) fn of(config: &TrazConfig) -> Option<Self> {
        let dir = std::env::current_dir().unwrap_or_default();
        Some(Self {
            store: config.live_store()?,
            project: live::project_of(config, &dir),
        })
    }
}

impl Live {
    /// The other agents at work in the project.
    pub(crate) async fn others(&self) -> Result<Others> {
        let Some(project) = &self.project else {
            return Ok(Others::default());
        };
        let agents = live::known(Some(&self.store)).await?;
        let ancestors = process::ancestors();
        Ok(live::others_among(&agents, project, &ancestors, Utc::now()))
    }
}

#[cfg(test)]
impl Live {
    /// For a project that has no agents in it.
    pub(crate) fn at(store: &std::path::Path) -> Option<Self> {
        Some(Self {
            store: store.to_path_buf(),
            project: Some("/work/shop".into()),
        })
    }
}

pub(crate) fn definition() -> Value {
    json!({
        "name": "traz_active",
        "description": "See which coding agents (Claude Code, Codex, Grok Build, ...) are at work in this project right now, and what they finished in the last 24 hours: their task, status, elapsed time, branch, process id and changed files. Use it before you change files that another agent may be working on, and when the user asks what the agents are doing. An agent that crashed is listed as stale, with the files it had changed.",
        "inputSchema": { "type": "object", "properties": {} }
    })
}

/// What the agents are doing, in words for one of them.
pub(crate) async fn active(live: &Live) -> Result<String> {
    let agents = live::known(Some(&live.store)).await?;
    Ok(report(
        &agents,
        live.project.as_deref(),
        &process::ancestors(),
        Utc::now(),
    ))
}

/// `ancestors` are the programs that this server was started by.
fn report(
    agents: &[LiveAgent],
    project: Option<&str>,
    ancestors: &[Process],
    now: DateTime<Utc>,
) -> String {
    let at_work = |here: bool| {
        let is_here = move |agent: &&LiveAgent| {
            let is_here = project.is_some() && agent.project.as_deref() == project;
            agent.is_busy() && is_here == here
        };
        agents.iter().filter(is_here)
    };
    let elsewhere = at_work(false).count();
    if project.is_none() {
        return format!(
            "traz was not started in a project here, so it cannot tell which agents work \
             beside you. At work on this computer: {elsewhere}."
        );
    }

    // Programs with several chats in one process cannot tell which one asks.
    let is_me = |agent: &LiveAgent| live::is_mine(agent, ancestors);
    let me = at_work(true).filter(|agent| is_me(agent)).count() == 1;
    let is_me = |agent: &LiveAgent| me && is_me(agent);
    let line = |agent: &LiveAgent| {
        let you = if is_me(agent) { "(you) " } else { "" };
        format!("- {you}{}", live::describe(agent, now))
    };

    let mut parts = Vec::new();
    let others = at_work(true).filter(|agent| !is_me(agent)).count();
    parts.push(match others {
        0 => "No other agent is at work in this project.",
        _ => "At work in this project. The tasks of the others are not yours:",
    });
    let lines: Vec<_> = at_work(true).map(line).collect();
    parts.extend(lines.iter().map(String::as_str));

    let done = agents.iter().filter(|agent| {
        let is_here = agent.project.as_deref() == project;
        is_here && agent.status.is_over() && now - agent.last_change() < DONE_FOR
    });
    let done: Vec<_> = done.map(line).collect();
    if !done.is_empty() {
        parts.push("\nDone in the last 24 hours:");
        parts.extend(done.iter().take(DONE_LISTED).map(String::as_str));
    }
    let more = format!("- and {} more", done.len().saturating_sub(DONE_LISTED));
    if done.len() > DONE_LISTED {
        parts.push(&more);
    }
    let elsewhere_line = format!("\nAt work in other projects: {elsewhere}.");
    if elsewhere > 0 {
        parts.push(&elsewhere_line);
    }
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use traz_core::{LiveNews, LiveProcess, LiveReport, LiveStatus};
    use traz_db::LiveStore;

    fn asked(task: &str) -> LiveNews {
        LiveNews::Asked {
            task: Some(task.to_owned()),
        }
    }

    /// An agent that was asked something so many minutes ago, and then reported
    /// `news` every minute.
    fn agent(id: i64, name: &str, minutes: i64, task: &str, news: &[LiveNews]) -> LiveAgent {
        let now = Utc::now();
        let report = |news: LiveNews, minutes: i64| LiveReport {
            at: now - TimeDelta::minutes(minutes),
            project: Some("/work/shop".into()),
            branch: Some("main".into()),
            process: Some(LiveProcess {
                pid: id as u32,
                started: "1".into(),
            }),
            ..LiveReport::new(name, &format!("s{id}"), news)
        };
        let mut agent = LiveAgent::new(&report(LiveNews::Opened, minutes));
        agent.id = id;
        agent.hear(&report(asked(task), minutes));
        for (later, news) in (1..).zip(news) {
            agent.hear(&report(news.clone(), minutes - later));
        }
        agent
    }

    fn process(pid: u32) -> Process {
        Process {
            pid,
            name: "claude".into(),
            started: "1".into(),
        }
    }

    const HERE: Option<&str> = Some("/work/shop");

    #[test]
    fn an_agent_sees_what_the_others_are_doing() {
        let edits = ["a.rs", "b.rs"].map(|file| LiveNews::Edited { file: file.into() });
        let ask = LiveNews::NeedsUser {
            what: Some("may it run `npm test`?".into()),
        };
        let done = LiveNews::Finished { note: None };
        let mut elsewhere = agent(4, "cursor", 5, "Secret plan", &[]);
        elsewhere.project = Some("/work/other".into());
        let agents = [
            agent(1, "codex", 10, "Add a cart", &[ask]),
            agent(2, "claude", 20, "Take the payment", &edits),
            agent(3, "cursor", 65, "Write docs", &[done.clone(), done]),
            elsewhere,
        ];
        let text = report(&agents, HERE, &[process(900), process(2)], Utc::now());
        assert_eq!(
            text,
            "At work in this project. The tasks of the others are not yours:\n\
             - Codex: waiting for the user for 9m, \"Add a cart\" (may it run `npm test`?), \
             branch main, PID 1\n\
             - (you) Claude Code: running for 20m, \"Take the payment\", branch main, PID 2, \
             changed b.rs, a.rs\n\
             \n\
             Done in the last 24 hours:\n\
             - Grok Build: completed 1h 4m ago after 1m, \"Write docs\", branch main, PID 3\n\
             \n\
             At work in other projects: 1."
        );
    }

    #[test]
    fn it_only_says_you_if_it_is_sure() {
        let one = agent(1, "claude", 10, "One", &[]);
        let text = |agents: &[LiveAgent]| report(agents, HERE, &[process(1)], Utc::now());
        let alone = text(std::slice::from_ref(&one));
        assert!(alone.starts_with("No other agent is at work in this project.\n- (you) Claude"));
        // Two chats of one program.
        let two = LiveAgent {
            session: "other".into(),
            ..one.clone()
        };
        let both = text(&[one.clone(), two]);
        assert!(!both.contains("(you)"), "{both}");
        assert!(both.starts_with("At work in this project."), "{both}");
        // The number can be that of another program by now.
        let mut other = one;
        other.process.as_mut().unwrap().started = "2".into();
        assert!(!text(&[other]).contains("(you)"));
        assert_eq!(text(&[]), "No other agent is at work in this project.");
    }

    #[test]
    fn what_was_done_long_ago_is_not_listed() {
        let done = [LiveNews::Finished { note: None }];
        let mut agents: Vec<_> = (1..=7)
            .map(|id| agent(id, "codex", id * 60, &format!("Task {id}"), &done))
            .collect();
        agents.push(agent(8, "codex", 25 * 60, "Yesterday", &done));
        // It is open, but nothing was asked in it.
        let mut idle = agent(9, "agy", 1, "", &[]);
        idle.status = LiveStatus::Idle;
        agents.push(idle);
        let text = report(&agents, HERE, &[], Utc::now());
        assert!(text.contains("\"Task 5\"") && !text.contains("\"Task 6\""));
        assert!(text.ends_with("\n- and 2 more"), "{text}");
        assert!(!text.contains("Yesterday") && !text.contains("Antigravity"));
    }

    #[test]
    fn outside_of_a_project_it_says_only_how_many() {
        let mut somewhere = agent(1, "codex", 10, "Secret plan", &[]);
        somewhere.project = None;
        let text = report(&[somewhere], None, &[], Utc::now());
        assert!(text.ends_with("At work on this computer: 1."), "{text}");
        assert!(!text.contains("Secret plan"), "{text}");
    }

    #[tokio::test]
    async fn it_reads_the_store_of_this_computer() {
        let dir = tempfile::tempdir().unwrap();
        let live = Live {
            store: dir.path().join("live.db"),
            project: HERE.map(str::to_owned),
        };
        let nobody = "No other agent is at work in this project.";
        assert_eq!(active(&live).await.unwrap(), nobody);
        assert!(!live.store.exists(), "asking makes no file");
        let store = LiveStore::open(&live.store).await.unwrap();
        // A program that had the number of this one before.
        let mut before = LiveProcess::from(process::find(std::process::id()).unwrap());
        before.started.push('0');
        let gone = LiveReport {
            project: live.project.clone(),
            process: Some(before),
            ..LiveReport::new("codex", "s", asked("Crash"))
        };
        store.report(&gone).await.unwrap();
        let text = active(&live).await.unwrap();
        assert!(
            text.contains("- Codex: stale, last seen 0s ago, \"Crash\""),
            "{text}"
        );
    }
}
