//! What an agent should know before it starts: whether it is safe to change
//! files, and where the work stopped.
//!
//! `traz_boot` and `traz boot` show all of it. Claude Code gets the first part
//! at the start of a session, before the latest events.

use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, Utc};
use traz_core::note::one_line;
use traz_core::tokenopt::compact_relative_time;
use traz_core::{Event, TokenBudget};
use traz_db::Db;

use crate::git::{Behind, BranchScope, behind_in, branch_scope_in};

/// How long the text is at most if nobody asks for another length, in tokens.
pub const MAX_TOKENS: usize = 400;

/// Most events that are listed.
const WORK: u32 = 5;

/// Most agents that are named.
const NAMED: usize = 3;

/// How much of a title is shown, in characters.
const TITLE: usize = 120;

/// How much of a checkpoint is shown while it is new.
const CHECKPOINT: usize = 400;

/// With so many newer events, a checkpoint no longer says where the work is.
const OLD: u64 = 10;

/// How much is said about a part that could not be read.
const REASON: usize = 100;

const MORE: &str = "\ntraz_show with an ID shows all of an event, and traz_recent more of them.\n";

/// The state of a project, as far as it matters to an agent that starts.
#[derive(Debug, Default)]
pub struct Boot {
    /// `None` if git could not tell.
    scope: Option<BranchScope>,
    behind: Option<Behind>,
    /// The other agents at work, each in one line.
    others: Vec<String>,
    /// The latest one, and how many events are newer.
    checkpoint: Option<(Event, u64)>,
    work: Vec<Event>,
    /// Commits that are newer than all of `work`.
    commits: u64,
    open_notes: u64,
    /// What could not be read, and why. Without this, it would look as if there
    /// was nothing to say.
    unknown: Vec<String>,
}

impl Boot {
    /// Reads the state of the project at `dir`. `others` are the agents at work
    /// there besides the one that asks. Changes nothing, and asks no remote.
    pub async fn read(db: &Db, dir: &Path, others: Result<Vec<String>>) -> Self {
        let mut boot = Self::default();
        boot.scope = boot.known("Git", branch_scope_in(Some(dir), "git").map_err(Into::into));
        if let Some(BranchScope::Branch(_)) = boot.scope {
            boot.behind = behind_in(dir);
        }
        boot.others = boot.known("other agents", others).unwrap_or_default();
        let branch = boot.branch();
        let checkpoint = latest_checkpoint(db, branch.as_deref()).await;
        boot.checkpoint = boot.known("checkpoints", checkpoint).flatten();
        let work = db.latest_work(WORK).await;
        (boot.work, boot.commits) = boot.known("events", work).unwrap_or_default();
        let notes = db.count_notes().await.map(|count| count.open);
        boot.open_notes = boot.known("internal notes", notes).unwrap_or_default();
        boot
    }

    /// What was read, or `None` after keeping the reason.
    fn known<T>(&mut self, what: &str, read: Result<T>) -> Option<T> {
        read.map_err(|e| {
            let reason = shortened(&format!("{e:#}"), REASON);
            self.unknown.push(format!("{what} ({reason})"));
        })
        .ok()
    }

    /// The branch as events name it.
    fn branch(&self) -> Option<String> {
        self.scope.as_ref().and_then(BranchScope::branch_name)
    }

    /// All of it in about `max_tokens`. What an agent has to check first is
    /// always there, however few they are.
    pub fn text(&self, max_tokens: usize) -> String {
        let mut start = match &self.scope {
            Some(BranchScope::Branch(name)) => format!("traz · branch {name}\n"),
            Some(BranchScope::Detached(commit)) => {
                let short: String = commit.chars().take(7).collect();
                format!("traz · on no branch, at commit {short}\n")
            }
            Some(BranchScope::NotARepository) => "traz · not in a Git repository\n".to_owned(),
            None => "traz\n".to_owned(),
        };
        start.push_str(&self.check_first());
        let unknown = self.not_checked();
        let notes = match self.open_notes {
            0 => String::new(),
            open => format!("\nOPEN NOTES: {open} (traz_notes lists them)\n"),
        };

        let mut budget = TokenBudget::new(max_tokens);
        budget.consume(&start);
        budget.consume(&unknown);
        let mut fits = |text: &str| {
            let fits = budget.would_fit(text);
            if fits {
                budget.consume(text);
            }
            fits
        };
        let mut text = start;
        let stopped = self.where_it_stopped(CHECKPOINT);
        let short = self.where_it_stopped(TITLE);
        text.extend([stopped, short].into_iter().find(|part| fits(part)));
        let notes = Some(notes).filter(|part| fits(part));
        // An agent can only use the IDs if it knows what takes them.
        let has_events = self.checkpoint.is_some() || !self.work.is_empty();
        let more = Some(MORE).filter(|part| has_events && fits(part));
        let mut heading = Some("\nLATEST WORK\n");
        for line in self.latest_work() {
            let line = format!("{}{line}", heading.unwrap_or_default());
            if !fits(&line) {
                break;
            }
            heading = None;
            text.push_str(&line);
        }
        if !has_events && self.unknown.is_empty() {
            text.push_str("\nNothing is saved in this memory yet.\n");
        }
        text.extend(notes);
        text.push_str(&unknown);
        text.extend(more);
        text
    }

    /// The part that stands before the latest events, for an agent that gets
    /// those anyway. Empty if there is nothing to say.
    pub fn before_events(&self) -> String {
        let parts = [
            self.check_first(),
            self.where_it_stopped(TITLE),
            self.not_checked(),
        ];
        let text = parts.concat();
        match text.trim_start() {
            "" => String::new(),
            text => format!("{text}\n"),
        }
    }

    /// What an agent should look at before it changes files.
    fn check_first(&self) -> String {
        let mut text = String::new();
        if let Some(behind) = &self.behind {
            text.push_str(&format!("- {}\n", describe_behind(behind)));
        }
        if !self.others.is_empty() {
            text.push_str("- At work in this project, on tasks that are not yours:\n");
            for other in self.others.iter().take(NAMED) {
                text.push_str(&format!("  - {}\n", one_line(other)));
            }
            if self.others.len() > NAMED {
                let more = self.others.len() - NAMED;
                text.push_str(&format!("  - and {more} more (traz_active lists them)\n"));
            }
        }
        section("CHECK FIRST", &text)
    }

    /// The latest checkpoint, with `max` characters of it.
    fn where_it_stopped(&self, max: usize) -> String {
        let Some((checkpoint, newer)) = &self.checkpoint else {
            return String::new();
        };
        let max = if *newer < OLD { max } else { TITLE };
        let words = checkpoint.summary.as_deref().unwrap_or(&checkpoint.title);
        let newer = match *newer {
            0 => String::new(),
            1 => ", 1 newer event".to_owned(),
            newer => format!(", {newer} newer events"),
        };
        let line = format!(
            "- {}{newer}: {}\n",
            self.origin(checkpoint),
            shortened(words, max)
        );
        section("WHERE IT STOPPED", &line)
    }

    /// The latest events, one line each.
    fn latest_work(&self) -> Vec<String> {
        let commits = match self.commits {
            0 => None,
            1 => Some("- 1 newer commit (git log)\n".to_owned()),
            commits => Some(format!("- {commits} newer commits (git log)\n")),
        };
        let line = |event: &Event| {
            let title = shortened(&event.title, TITLE);
            format!("- {}: {title}\n", self.origin(event))
        };
        commits
            .into_iter()
            .chain(self.work.iter().map(line))
            .collect()
    }

    fn not_checked(&self) -> String {
        match self.unknown.join(", ") {
            unknown if unknown.is_empty() => unknown,
            unknown => format!("\nCOULD NOT BE READ: {unknown}\n"),
        }
    }

    /// Such as `#192 bug_fix, 3h ago, cursor`, with the branch if it is another.
    fn origin(&self, event: &Event) -> String {
        let mut origin = format!(
            "#{} {}, {}, {}",
            event.id.unwrap_or_default(),
            event.event_type,
            ago(&event.timestamp),
            event.owner()
        );
        if let Some(branch) = &event.branch_name
            && self.branch().as_ref() != Some(branch)
        {
            origin.push_str(&format!(", branch {branch}"));
        }
        // Stored text can hold line breaks, and must not pass for traz's words.
        one_line(&origin)
    }
}

/// The latest checkpoint on `branch` or those it came from. If they have none,
/// the latest one at all: the work can have been on a branch that was merged.
async fn latest_checkpoint(db: &Db, branch: Option<&str>) -> Result<Option<(Event, u64)>> {
    if let Some(branch) = branch {
        let mut branches = db.get_ancestor_branches(branch).await?;
        branches.push(branch.to_owned());
        let checkpoint = db.latest_checkpoint(Some(&branches)).await?;
        if checkpoint.is_some() {
            return Ok(checkpoint);
        }
    }
    db.latest_checkpoint(None).await
}

fn describe_behind(behind: &Behind) -> String {
    let commits = |count: u64| match count {
        1 => "1 commit".to_owned(),
        count => format!("{count} commits"),
    };
    let missing = commits(behind.commits);
    let upstream = &behind.upstream;
    let ahead = match behind.ahead {
        0 => String::new(),
        ahead => format!(" and {} ahead of it", commits(ahead)),
    };
    let fetched = behind.fetched.map_or(String::new(), |fetched| {
        format!(" (last fetch {})", ago(&fetched))
    });
    format!(
        "Your files are {missing} behind {upstream}{ahead}{fetched}. Work listed below may be \
         missing from them: pull, or ask the user, before you change code."
    )
}

/// `lines` below a heading, or nothing if there are none.
fn section(heading: &str, lines: &str) -> String {
    match lines {
        "" => String::new(),
        lines => format!("\n{heading}\n{lines}"),
    }
}

fn ago(time: &DateTime<Utc>) -> String {
    match compact_relative_time(time).as_str() {
        "now" => "just now".to_owned(),
        span => format!("{span} ago"),
    }
}

/// `text` on one line, cut after `max` characters.
fn shortened(text: &str, max: usize) -> String {
    let text = one_line(text);
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text,
    }
}

#[cfg(test)]
mod tests;
