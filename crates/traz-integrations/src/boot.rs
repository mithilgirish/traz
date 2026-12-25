//! What an agent should know before it starts: whether it is safe to change
//! files, and where the work stopped.
//!
//! `traz_boot` and `traz boot` show all of it. Claude Code gets the first part
//! at the start of a session, before the latest events.

use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use traz_core::note::one_line;
use traz_core::tokenopt::compact_relative_time;
use traz_core::{Event, TokenBudget};
use traz_db::Db;

use crate::git::{BranchScope, Followed, branch_scope_in, followed_in};
use crate::live::Others;

/// How long the text is at most if nobody asks for another length, in tokens.
pub const MAX_TOKENS: usize = 400;

/// Most events that are listed.
const WORK: u32 = 5;

/// Most agents that are named.
const NAMED: usize = 3;

/// How much is said about one of them, in characters.
const OTHER: usize = 240;

/// After this long without a fetch, the remote branch can be another one.
const FRESH: TimeDelta = TimeDelta::hours(24);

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
    /// The branch that this one follows, if it follows one. `None` if git could
    /// not tell, or if no branch is checked out.
    followed: Option<Option<Followed>>,
    others: Others,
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
    pub async fn read(db: &Db, dir: &Path, others: Result<Others>) -> Self {
        let mut boot = Self::default();
        boot.scope = boot.known("Git", branch_scope_in(Some(dir), "git").map_err(Into::into));
        if let Some(BranchScope::Branch(branch)) = &boot.scope {
            let followed = followed_in(dir, branch);
            boot.followed = boot.known("the remote branch", followed);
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

    /// All of it in about `max_tokens`. What an agent has to check first and that
    /// there is a checkpoint is always said, however few they are, and so is what
    /// did not fit.
    pub fn text(&self, max_tokens: usize) -> String {
        let mut text = self.header();
        text.push_str(&self.check_first());
        text.push_str(&self.where_it_stopped());
        let mut work = String::new();
        if !self.work.is_empty() {
            work.push_str("\nLATEST WORK\n");
        }
        match self.commits {
            0 => {}
            1 => work.push_str("- 1 newer commit (git log)\n"),
            commits => work.push_str(&format!("- {commits} newer commits (git log)\n")),
        }
        let mut end = match self.open_notes {
            0 => String::new(),
            open => format!("\nOPEN NOTES: {open} (traz_notes lists them)\n"),
        };
        end.push_str(&self.not_checked());
        let left_out = |count| format!("- {count} more did not fit (traz_recent lists them)\n");

        let mut budget = TokenBudget::new(max_tokens);
        for part in [&text, &work, &end, &left_out(WORK as usize)] {
            budget.consume(part);
        }
        let mut fits = |text: &str| {
            let fits = budget.would_fit(text);
            if fits {
                budget.consume(text);
            }
            fits
        };
        let words = [CHECKPOINT, TITLE].map(|max| self.words_of_checkpoint(max));
        text.extend(words.into_iter().find(|words| fits(words)));
        if self.checkpoint.is_some() {
            text.push('\n');
        }
        // An agent can only use the IDs if it knows what takes them.
        let has_events = self.checkpoint.is_some() || !self.work.is_empty();
        let more = Some(MORE).filter(|part| has_events && fits(part));
        let lines = self.work.iter().map(|event| self.line(event));
        let lines: Vec<_> = lines.take_while(|line| fits(line)).collect();
        work.extend(lines.iter().map(String::as_str));
        if lines.len() < self.work.len() {
            work.push_str(&left_out(self.work.len() - lines.len()));
        }
        text.push_str(&work);
        if !has_events && self.unknown.is_empty() {
            text.push_str("\nNothing is saved in this memory yet.\n");
        }
        text.push_str(&end);
        text.extend(more);
        text
    }

    /// The part that stands before the latest events, for an agent that gets
    /// those anyway.
    pub fn before_events(&self) -> String {
        let mut text = self.header() + &self.check_first();
        if self.checkpoint.is_some() {
            text.push_str(&self.where_it_stopped());
            text.push_str(&self.words_of_checkpoint(TITLE));
            text.push('\n');
        }
        text + &self.not_checked() + "\n"
    }

    /// Where the agent is. Also what its files were compared with, or that they
    /// were not: without a warning, it would think that they are up to date.
    fn header(&self) -> String {
        let place = match &self.scope {
            Some(BranchScope::Branch(name)) => format!("branch {name}"),
            Some(BranchScope::Detached(commit)) => {
                let short: String = commit.chars().take(7).collect();
                format!("on no branch, at commit {short}, so not compared with a remote")
            }
            Some(BranchScope::NotARepository) => "not in a Git repository".to_owned(),
            None => return "traz\n".to_owned(),
        };
        let compared = match &self.followed {
            Some(None) => {
                ", which follows no other, so nobody knows if it is up to date".to_owned()
            }
            Some(Some(followed)) if warning_about(followed).is_none() => {
                let fetched = followed.fetched.map_or(String::new(), |fetched| {
                    format!(" (last fetch {})", ago(&fetched))
                });
                format!(", with all commits of {}{fetched}", followed.name)
            }
            _ => String::new(),
        };
        format!("traz · {place}{compared}\n")
    }

    /// What an agent should look at before it changes files.
    fn check_first(&self) -> String {
        let mut text = String::new();
        if let Some(Some(followed)) = &self.followed
            && let Some(warning) = warning_about(followed)
        {
            text.push_str(&format!("- {warning}\n"));
        }
        let others = &self.others.lines;
        if !others.is_empty() {
            text.push_str(if self.others.maybe_me {
                "- At work in this project. One of them may be you, the others are not:\n"
            } else {
                "- At work in this project, on tasks that are not yours:\n"
            });
            for other in others.iter().take(NAMED) {
                text.push_str(&format!("  - {}\n", shortened(other, OTHER)));
            }
            if others.len() > NAMED {
                let more = others.len() - NAMED;
                text.push_str(&format!("  - and {more} more (traz_active lists them)\n"));
            }
        }
        section("CHECK FIRST", &text)
    }

    /// The latest checkpoint, without its words and the end of the line.
    fn where_it_stopped(&self) -> String {
        let Some((checkpoint, newer)) = &self.checkpoint else {
            return String::new();
        };
        let newer = match *newer {
            0 => String::new(),
            1 => ", 1 newer event".to_owned(),
            newer => format!(", {newer} newer events"),
        };
        section(
            "WHERE IT STOPPED",
            &format!("- {}{newer}", self.origin(checkpoint)),
        )
    }

    /// The first `max` characters of the latest checkpoint, or fewer if it is old.
    fn words_of_checkpoint(&self, max: usize) -> String {
        let Some((checkpoint, newer)) = &self.checkpoint else {
            return String::new();
        };
        let max = if *newer < OLD { max } else { TITLE };
        let words = checkpoint.summary.as_deref().unwrap_or(&checkpoint.title);
        format!(": {}", shortened(words, max))
    }

    /// An event with what was done.
    fn line(&self, event: &Event) -> String {
        // The title of a turn is what the user asked, which could be taken for a
        // request. The summary is the reply.
        let words = match (event.event_type.as_str(), &event.summary) {
            ("task", Some(reply)) => shortened(reply, TITLE),
            ("task", None) => format!("the user asked \"{}\"", shortened(&event.title, TITLE)),
            _ => shortened(&event.title, TITLE),
        };
        format!("- {}: {words}\n", self.origin(event))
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

/// The latest checkpoint on `branch`, or else on those it came from. If they have
/// none, the latest one at all: the work can have been on a branch that was
/// merged.
async fn latest_checkpoint(db: &Db, branch: Option<&str>) -> Result<Option<(Event, u64)>> {
    if let Some(branch) = branch {
        // `main` always counts as one that it came from, and can have a newer one.
        let own = db.latest_checkpoint(Some(&[branch.to_owned()])).await?;
        if own.is_some() {
            return Ok(own);
        }
        let branches = db.get_ancestor_branches(branch).await?;
        let earlier = db.latest_checkpoint(Some(&branches)).await?;
        if earlier.is_some() {
            return Ok(earlier);
        }
    }
    db.latest_checkpoint(None).await
}

/// What to do before changing files, if they are not up to date with the branch
/// that is `followed`, or if nobody has looked for long.
fn warning_about(followed: &Followed) -> Option<String> {
    let commits = |count: u64| match count {
        1 => "1 commit".to_owned(),
        count => format!("{count} commits"),
    };
    let name = &followed.name;
    if followed.is_gone {
        return Some(format!(
            "{name}, the branch that yours follows, was deleted. Its work may be merged already: \
             ask the user where new work belongs."
        ));
    }
    if followed.behind > 0 {
        let ahead = match followed.ahead {
            0 => String::new(),
            ahead => format!(" and {} ahead of it", commits(ahead)),
        };
        let fetched = followed.fetched.map_or(String::new(), |fetched| {
            format!(" (last fetch {})", ago(&fetched))
        });
        return Some(format!(
            "Your files are {} behind {name}{ahead}{fetched}. Work listed below may be missing \
             from them: pull, or ask the user, before you change code.",
            commits(followed.behind)
        ));
    }
    let is_fresh = |fetched: DateTime<Utc>| Utc::now() - fetched < FRESH;
    if !followed.is_remote || followed.fetched.is_some_and(is_fresh) {
        return None;
    }
    let fetched = match followed.fetched {
        Some(fetched) => format!("{name} was last fetched {}", ago(&fetched)),
        None => format!("it is not known when {name} was last fetched"),
    };
    Some(format!(
        "Your files may be out of date: {fetched}. `git fetch` gets the news and leaves your \
         files alone."
    ))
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
pub(crate) fn shortened(text: &str, max: usize) -> String {
    let text = one_line(text);
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text,
    }
}

#[cfg(test)]
mod tests;
