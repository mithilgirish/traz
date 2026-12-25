//! What a project did, counted for the things in Cuby's room.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeDelta, Utc};
use traz_db::Headline;

use crate::cuby::name_of;
use crate::timeline::{is_agent, local_day};

/// A thing in the room. It stands for one kind of work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thing {
    /// A book for every decision.
    Books,
    /// A firefly for every bug that was fixed.
    Fireflies,
    /// It grows with the features.
    Plant,
    /// The board with the open notes.
    Notes,
}

/// The things from the left to the right.
pub const THINGS: [Thing; 4] = [Thing::Books, Thing::Fireflies, Thing::Plant, Thing::Notes];

impl Thing {
    /// The text under it.
    pub fn label(self, count: usize) -> String {
        let (none, one, many) = match self {
            Thing::Books => ("no decisions yet", "1 decision", "decisions"),
            Thing::Fireflies => ("no bugs fixed yet", "1 bug fixed", "bugs fixed"),
            Thing::Plant => ("no features yet", "1 feature", "features"),
            Thing::Notes => ("no open notes", "1 note", "notes"),
        };
        match count {
            0 => none.into(),
            1 => one.into(),
            _ => format!("{count} {many}"),
        }
    }

    /// What Cuby says when there are `more` of it.
    pub fn came(self, more: usize) -> String {
        let (one, many) = match self {
            Thing::Books => ("One more decision.", "more decisions."),
            Thing::Fireflies => ("One more bug fixed.", "more bugs fixed."),
            Thing::Plant => ("One more feature.", "more features."),
            Thing::Notes => ("One more note.", "more notes."),
        };
        match more {
            0 | 1 => one.into(),
            _ => format!("{more} {many}"),
        }
    }

    /// What Cuby says when the last one of `count` is in its place.
    pub fn landed(self, count: usize) -> String {
        let one = match self {
            Thing::Books => "book",
            Thing::Fireflies => "firefly",
            Thing::Plant => "leaf",
            Thing::Notes => "note",
        };
        match (self, count) {
            (Thing::Notes, 2..) => format!("Now {count} notes are on the board."),
            (_, 0 | 1) => format!("Our first {one}!"),
            _ => format!("That is {one} number {count}!"),
        }
    }

    /// What it is for, in two lengths. Cuby says it while there is none.
    pub fn explained(self) -> [&'static str; 2] {
        match self {
            Thing::Books => [
                "Every decision that is saved is a book here.",
                "Every book here is a decision.",
            ],
            Thing::Fireflies => [
                "Every bug that you fix is a firefly in this jar.",
                "Every firefly here is a fixed bug.",
            ],
            Thing::Plant => [
                "This plant grows with every new feature.",
                "It grows with every feature.",
            ],
            Thing::Notes => [
                "Your open notes hang here. Press n to write one.",
                "Your notes hang here. Press n.",
            ],
        }
    }
}

/// What an event of this type is, in the room.
fn kind_of(event_type: &str) -> Option<Thing> {
    // `bugfix`, `bug-fix` and `Bug fix` are all the same.
    let letters = event_type.chars().filter(|c| c.is_alphanumeric());
    let name: String = letters.flat_map(char::to_lowercase).collect();
    match name.as_str() {
        "decision" => Some(Thing::Books),
        "bugfix" | "fix" | "hotfix" => Some(Thing::Fireflies),
        "feature" | "feat" => Some(Thing::Plant),
        _ => None,
    }
}

/// The title without the number that the title of a commit begins with:
/// "1a2b3c4 — fix: the login".
pub fn without_number(title: &str) -> &str {
    let is_number = |s: &str| s.len() >= 4 && s.bytes().all(|b| b.is_ascii_hexdigit());
    match title.split_once(" — ") {
        Some((number, message)) if is_number(number) => message,
        _ => title,
    }
}

/// What a commit is, by the start of its message: "fix(db): …" and "Fix the
/// login", or "feat: …".
fn kind_of_commit(message: &str) -> Option<Thing> {
    let end = message.find(|c: char| !c.is_alphanumeric())?;
    let (word, rest) = message.split_at(end);
    match word.to_lowercase().as_str() {
        "fix" | "fixes" | "fixed" | "bugfix" | "hotfix" => Some(Thing::Fireflies),
        // "Feature flags for the shop" is no new feature.
        "feat" | "feature" if rest.starts_with([':', '(', '!']) => Some(Thing::Plant),
        _ => None,
    }
}

/// What a project did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The events behind the books, the fireflies and the plant, oldest first.
    events: [Vec<i64>; 3],
    pub total: usize,
    /// The first event ever, and the newest ID.
    pub first: Option<(i64, DateTime<Utc>)>,
    pub last_id: i64,
    /// The day with the most events, and how many.
    pub busiest: Option<(NaiveDate, usize)>,
    /// The agent with the most events, and how many.
    pub helper: Option<(String, usize)>,
}

impl Facts {
    /// Count all events of a project, which come oldest first.
    ///
    /// Agents say what they did with the type of an event. A commit tells it
    /// with its message, for those who work without agents or do not have them
    /// save everything. But most work ends in both, and then it counts once: an
    /// event of an agent takes the place of one commit of the same kind that was
    /// made around the same time.
    pub fn new(headlines: &[Headline]) -> Self {
        const AROUND: TimeDelta = TimeDelta::hours(3);
        let said = |thing| -> Vec<DateTime<Utc>> {
            let events = headlines.iter();
            let events = events.filter(|h| kind_of(&h.event_type) == Some(thing));
            events.map(|h| h.timestamp).collect()
        };
        let said = [
            Vec::new(),
            said(Thing::Fireflies),
            said(Thing::Plant),
            Vec::new(),
        ];
        // The first event of each kind that has no commit yet. Both come oldest
        // first, so what is too old for this commit is too old for the next one.
        let mut free = [0; 4];
        let mut is_said = |thing: Thing, at: DateTime<Utc>| {
            let (times, free) = (&said[thing as usize], &mut free[thing as usize]);
            while times.get(*free).is_some_and(|time| *time < at - AROUND) {
                *free += 1;
            }
            let is_said = times.get(*free).is_some_and(|time| *time <= at + AROUND);
            *free += usize::from(is_said);
            is_said
        };

        let mut facts = Self {
            total: headlines.len(),
            first: headlines.first().map(|h| (h.id, h.timestamp)),
            last_id: headlines.iter().map(|h| h.id).max().unwrap_or_default(),
            ..Self::default()
        };
        // A squash merge is the commit of its branch once more, with "(#12)".
        let mut messages = HashSet::new();
        let mut days: HashMap<NaiveDate, usize> = HashMap::new();
        let mut helpers: HashMap<&str, usize> = HashMap::new();
        for h in headlines {
            let thing = kind_of(&h.event_type).or_else(|| {
                let is_commit = matches!(h.event_type.as_str(), "commit" | "git_commit");
                let message = without_number(&h.title);
                let thing = kind_of_commit(message).filter(|_| is_commit)?;
                let message = message.split(" (#").next().unwrap_or_default();
                let is_new = messages.insert(message.to_lowercase());
                (is_new && !is_said(thing, h.timestamp)).then_some(thing)
            });
            if let Some(events) = thing.and_then(|thing| facts.events.get_mut(thing as usize)) {
                events.push(h.id);
            }
            *days.entry(local_day(&h.timestamp)).or_default() += 1;
            if is_agent(&h.tool) {
                *helpers.entry(&h.tool).or_default() += 1;
            }
        }
        // Of two that are as good, the later day and the first name.
        facts.busiest = days.into_iter().max_by_key(|(day, n)| (*n, *day));
        let best = helpers
            .into_iter()
            .max_by(|a, b| (a.1, b.0).cmp(&(b.1, a.0)));
        facts.helper = best.map(|(tool, n)| (tool.to_owned(), n));
        facts
    }

    /// The events behind a thing, oldest first. The notes are none.
    pub fn events(&self, thing: Thing) -> &[i64] {
        self.events.get(thing as usize).map_or(&[], Vec::as_slice)
    }

    /// The day of the project, which began with day 1.
    pub fn day(&self, today: NaiveDate) -> Option<i64> {
        let (_, first) = self.first.as_ref()?;
        Some((today - local_day(first)).num_days().max(0) + 1)
    }

    /// Things to tell while Cuby is petted, each in a few lengths. The title of
    /// the first event is `first`.
    pub fn stories(&self, first: Option<&str>, today: NaiveDate) -> Vec<Vec<String>> {
        let date = |day: NaiveDate| match day.year() == today.year() {
            true => day.format("%b %-d").to_string(),
            false => day.format("%b %-d, %Y").to_string(),
        };
        let mut stories = Vec::new();
        if let (Some((_, at)), Some(title)) = (self.first, first) {
            let day = date(local_day(&at));
            stories.push(vec![
                format!("My first memory is from {day}: {title}"),
                format!("My first memory is from {day}."),
            ]);
        }
        if let Some((tool, n)) = self.helper.as_ref().filter(|(_, n)| *n > 1) {
            let name = name_of(tool);
            stories.push(vec![
                format!("{name} gave me the most memories: {n}."),
                format!("{name} gave me {n} memories."),
            ]);
        }
        if let Some((day, n)) = self.busiest.filter(|(_, n)| *n > 1) {
            let day = date(day);
            stories.push(vec![
                format!("The busiest day so far was {day}, with {n} memories."),
                format!("Busiest day: {day}, {n} memories."),
            ]);
        }
        if let Some(days) = self.day(today).filter(|days| *days > 1) {
            stories.push(vec![
                format!("We have known each other for {days} days now."),
                format!("This is day {days}."),
            ]);
        }
        stories
    }
}

/// What happened since `seen`, in a few lengths. None if nothing did.
pub fn since(headlines: &[Headline], seen: DateTime<Utc>) -> Option<Vec<String>> {
    let new = &headlines[headlines.partition_point(|h| h.timestamp <= seen)..];
    let by_agents: Vec<_> = new.iter().filter(|h| is_agent(&h.tool)).collect();
    let Some(first) = by_agents.first() else {
        let new = match new.len() {
            0 => return None,
            1 => "One new memory".into(),
            n => format!("{n} new memories"),
        };
        return Some(vec![
            format!("{new} since your last visit."),
            format!("{new}."),
        ]);
    };
    let who = match (by_agents.iter().all(|h| h.tool == first.tool), &*first.tool) {
        (false, _) => "your agents".into(),
        (true, "unknown") => "an agent".into(),
        (true, tool) => name_of(tool),
    };
    let did = |thing, one: &str, many: [&str; 2]| {
        let events = by_agents
            .iter()
            .filter(|h| kind_of(&h.event_type) == Some(thing));
        match events.count() {
            0 => None,
            1 => Some(one.to_owned()),
            n => Some(format!("{} {n} {}", many[0], many[1])),
        }
    };
    let mut parts: Vec<String> = [
        did(Thing::Fireflies, "fixed a bug", ["fixed", "bugs"]),
        did(Thing::Plant, "built a feature", ["built", "features"]),
        did(Thing::Books, "made a decision", ["made", "decisions"]),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        parts.push(match by_agents.len() {
            1 => "saved a memory".into(),
            n => format!("saved {n} memories"),
        });
    }
    let mut forms = Vec::new();
    if let [first, second, ..] = &parts[..] {
        forms.push(format!("While you were away, {who} {first} and {second}."));
    }
    forms.push(format!("While you were away, {who} {}.", parts[0]));
    let mut name = who.chars();
    let start = name.next().map(|c| c.to_uppercase().to_string());
    let start = start.unwrap_or_default() + name.as_str();
    forms.push(format!("{start} {}.", parts[0]));
    Some(forms)
}

/// How long ago something was, for "Nothing new for …".
pub fn how_long(time: TimeDelta) -> String {
    let (n, unit) = match (time.num_days(), time.num_hours()) {
        (0, 0) => (time.num_minutes().max(1), "minute"),
        (0, hours) => (hours, "hour"),
        (days, _) => (days, "day"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// Today, where the user is.
pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Events so many hours ago, the oldest first.
    fn headlines(events: &[(&str, &str, &str, i64)]) -> Vec<Headline> {
        let now = Utc::now();
        let headline =
            |(n, (tool, kind, title, hours)): (usize, &(&str, &str, &str, i64))| Headline {
                id: n as i64 + 1,
                tool: tool.to_string(),
                event_type: kind.to_string(),
                title: title.to_string(),
                timestamp: now - TimeDelta::hours(*hours),
            };
        events.iter().enumerate().map(headline).collect()
    }

    #[test]
    fn every_spelling_of_a_type_counts() {
        let facts = Facts::new(&headlines(&[
            ("codex", "bug_fix", "a", 9),
            ("codex", "bugfix", "b", 8),
            ("codex", "Bug-Fix", "c", 7),
            ("codex", "feature", "d", 6),
            ("codex", "feat", "e", 5),
            ("codex", "decision", "f", 4),
            ("codex", "refactor", "g", 3),
        ]));
        assert_eq!(facts.events(Thing::Fireflies), [1, 2, 3]);
        assert_eq!(facts.events(Thing::Plant), [4, 5]);
        assert_eq!(facts.events(Thing::Books), [6]);
        assert!(facts.events(Thing::Notes).is_empty());
        assert_eq!((facts.total, facts.last_id), (7, 7));
    }

    #[test]
    fn a_commit_tells_what_it_is_with_its_message() {
        for (message, kind) in [
            ("fix: login", Some(Thing::Fireflies)),
            ("fix(db)!: login", Some(Thing::Fireflies)),
            ("Fixed the login", Some(Thing::Fireflies)),
            ("feat(ui): dark mode", Some(Thing::Plant)),
            ("feature: dark mode", Some(Thing::Plant)),
            ("Feature flags for the shop", None),
            ("Prefix the names", None),
            ("fixtures for the tests", None),
            ("docs: how to fix it", None),
            ("fix", None),
            ("", None),
        ] {
            assert_eq!(kind_of_commit(message), kind, "{message}");
        }
        // Only commits: a note may start with any word.
        let facts = Facts::new(&headlines(&[
            ("git", "commit", "fix: a", 9),
            ("git", "commit", "1a2b3c4 — feat: b", 8),
            ("cli", "note", "fix: c", 7),
        ]));
        assert_eq!(facts.events(Thing::Fireflies), [1]);
        assert_eq!(facts.events(Thing::Plant), [2]);
        for (title, message) in [
            ("1a2b3c4 — fix: a — or b", "fix: a — or b"),
            ("Shops — a list", "Shops — a list"),
            ("fix: a", "fix: a"),
        ] {
            assert_eq!(without_number(title), message);
        }
    }

    #[test]
    fn the_same_work_counts_once() {
        let facts = Facts::new(&headlines(&[
            // The commit before the agent saved it, and the one after it.
            ("git", "commit", "fix: logout", 90),
            ("codex", "bug_fix", "Logout kept the cookie", 88),
            ("codex", "bug_fix", "Login did not", 80),
            ("git", "commit", "fix: login", 78),
            // One event, but two commits.
            ("codex", "bug_fix", "Typos", 70),
            ("git", "commit", "fix: typos", 69),
            ("git", "commit", "fix: more typos", 68),
            // Too long ago, or something else.
            ("git", "commit", "fix: the cart", 45),
            ("codex", "bug_fix", "Prices", 41),
            ("codex", "feature", "Dark mode", 39),
            // The branch, and its squash merge.
            ("git", "commit", "1a2b3c4 — fix: totals", 30),
            ("git", "commit", "5d6e7f8 — Fix: totals (#12)", 20),
        ]));
        assert_eq!(facts.events(Thing::Fireflies), [2, 3, 5, 7, 8, 9, 11]);
        assert_eq!(facts.events(Thing::Plant), [10]);
    }

    #[test]
    fn a_project_has_days_and_stories() {
        let mut facts = Facts::default();
        let today = today();
        assert_eq!(facts.day(today), None);
        assert!(facts.stories(None, today).is_empty());

        facts = Facts::new(&headlines(&[("cli", "note", "Hello", 0)]));
        assert_eq!(facts.day(today), Some(1));
        let stories = facts.stories(Some("Hello"), today);
        // Nothing is said about one event, or one day, but that it is the first.
        assert_eq!(stories.len(), 1);
        assert!(stories[0][0].ends_with(": Hello"), "{stories:?}");

        facts = Facts::new(&headlines(&[
            ("cursor", "note", "First steps", 24 * 40),
            ("claude-code", "note", "b", 24 * 9),
            ("claude-code", "note", "c", 24 * 9),
            ("codex", "note", "d", 24 * 2),
            ("git", "commit", "e", 24),
        ]));
        assert_eq!(facts.day(today), Some(41));
        assert_eq!(facts.helper, Some(("claude-code".into(), 2)));
        assert_eq!(facts.busiest.unwrap().1, 2);
        let stories = facts
            .stories(Some("First steps"), today)
            .concat()
            .join("\n");
        for part in [
            "First steps",
            "Claude Code gave me 2 memories.",
            "with 2 memories.",
            "This is day 41.",
        ] {
            assert!(stories.contains(part), "{part}: {stories}");
        }
        let last_year = today.with_year(today.year() - 1).unwrap_or(today) - TimeDelta::days(3);
        facts.busiest = Some((last_year, 5));
        let stories = facts.stories(None, today).concat().join("\n");
        assert!(stories.contains(&last_year.year().to_string()), "{stories}");
    }

    #[test]
    fn cuby_tells_what_happened_while_you_were_away() {
        let seen = Utc::now() - TimeDelta::minutes(5 * 60 + 30);
        let away = |events: &[(&str, &str, &str, i64)]| {
            let forms = since(&headlines(events), seen).unwrap_or_default();
            forms.first().cloned().unwrap_or_default()
        };
        let old = ("cursor", "bug_fix", "old", 7);
        assert_eq!(away(&[]), "");
        assert_eq!(away(&[old]), "");
        let fix = ("cursor", "bug_fix", "a", 5);
        assert_eq!(
            away(&[old, fix]),
            "While you were away, Grok Build fixed a bug."
        );
        assert_eq!(
            away(&[old, fix, fix, ("cursor", "decision", "b", 4)]),
            "While you were away, Grok Build fixed 2 bugs and made a decision."
        );
        assert_eq!(
            away(&[
                fix,
                ("claude-code", "feature", "b", 4),
                ("git", "commit", "c", 3)
            ]),
            "While you were away, your agents fixed a bug and built a feature."
        );
        let task = ("claude-code", "task", "a", 2);
        assert_eq!(
            away(&[task]),
            "While you were away, Claude Code saved a memory."
        );
        let unknown = ("unknown", "feature", "a", 2);
        assert_eq!(
            away(&[unknown]),
            "While you were away, an agent built a feature."
        );
        // What you did yourself was not while you were away.
        let commit = ("git", "commit", "fix: a", 2);
        assert_eq!(away(&[commit]), "One new memory since your last visit.");
        assert_eq!(
            away(&[commit, commit]),
            "2 new memories since your last visit."
        );

        // Each form is shorter than the one before.
        let forms = since(&headlines(&[fix, ("codex", "feature", "b", 4)]), seen).unwrap();
        assert_eq!(forms.last().unwrap(), "Your agents fixed a bug.");
        assert!(forms.windows(2).all(|two| two[0].len() > two[1].len()));
    }

    #[test]
    fn a_time_is_told_in_its_biggest_unit() {
        for (minutes, text) in [
            (0, "1 minute"),
            (59, "59 minutes"),
            (60, "1 hour"),
            (60 * 23, "23 hours"),
            (60 * 24, "1 day"),
            (60 * 24 * 9, "9 days"),
        ] {
            assert_eq!(how_long(TimeDelta::minutes(minutes)), text);
        }
    }
}
