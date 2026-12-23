//! Cuby in the header: a face in the logo that shows at a glance how traz is
//! doing, and a sentence where that needs words.

use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeDelta, Utc};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use traz_core::{Event, TrazConfig};
use traz_db::{BackupKind, Db};
use traz_integrations::recording::{Recorded, Stopped, stopped};
use traz_integrations::setup::Tool;

use crate::app::{App, AppMode};
use crate::timeline::{FRESH_SECS, is_agent};
use crate::ui::{Theme, page_below};

/// Without a new event for so long, Cuby falls asleep.
const TIRED_AFTER: TimeDelta = TimeDelta::hours(1);

/// How Cuby is doing, and so how traz is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Fine,
    /// Something was saved a moment ago.
    Happy,
    /// Nothing was saved for a while.
    Asleep,
    /// The search found nothing.
    Dizzy,
    /// The question on the screen is whether to delete something.
    Scared,
    /// traz does not record what it recorded before.
    Dead,
}

impl Mood {
    pub fn eyes(self) -> &'static str {
        match self {
            Mood::Fine => "■ ■",
            Mood::Happy => "^ ^",
            Mood::Asleep => "- -",
            Mood::Dizzy => "@ @",
            Mood::Scared => "O O",
            Mood::Dead => "X X",
        }
    }

    pub fn meaning(self) -> &'static str {
        match self {
            Mood::Fine => "all good, traz is recording",
            Mood::Happy => "something was just saved",
            Mood::Asleep => "nothing new for an hour",
            Mood::Dizzy => "the search found nothing",
            Mood::Scared => "careful, this deletes something",
            Mood::Dead => "traz is not recording",
        }
    }

    pub fn color(self, theme: &Theme) -> Color {
        match self {
            Mood::Fine | Mood::Happy | Mood::Asleep | Mood::Dizzy => theme.blue,
            Mood::Scared => theme.yellow,
            Mood::Dead => theme.red,
        }
    }
}

/// The mood for what is on the screen. The most important reason counts.
pub fn mood(app: &App) -> Mood {
    let found_nothing = match page_below(app) {
        AppMode::Notes => {
            let notes = &app.notes;
            notes.draft.is_none() && !notes.query.is_empty() && notes.listed(notes.view).is_empty()
        }
        AppMode::Cuby => {
            let answer = app.room.answer.as_ref();
            answer.is_some_and(|answer| answer.events.is_empty())
        }
        _ => !app.search_query.is_empty() && app.events.is_empty(),
    };
    if app.watch.stopped.is_some() {
        Mood::Dead
    } else if matches!(app.mode, AppMode::Confirm(_)) {
        Mood::Scared
    } else if found_nothing {
        Mood::Dizzy
    } else if app.news().is_some() || app.notes.any_fresh() {
        Mood::Happy
    } else if is_tired(app) {
        Mood::Asleep
    } else {
        Mood::Fine
    }
}

/// Whether nothing was saved for a while.
pub fn is_tired(app: &App) -> bool {
    last_saved(app).is_some_and(|at| Utc::now() - at > TIRED_AFTER)
}

/// When the last event was saved, or happened: an event that is written later
/// than it happened is new, too.
pub fn last_saved(app: &App) -> Option<DateTime<Utc>> {
    let times = |e: &Event| e.created_at.map_or(e.timestamp, |at| at.max(e.timestamp));
    app.all_events.iter().map(times).max()
}

/// The logo with Cuby's face, and the colour it ends with.
pub fn logo(app: &App, theme: &Theme) -> (Vec<Span<'static>>, Color) {
    let name = |color| {
        Span::styled(
            " TRAZ ",
            Style::default()
                .bg(color)
                .fg(theme.bg_dark)
                .add_modifier(Modifier::BOLD),
        )
    };
    if !app.settings.cuby {
        return (vec![name(theme.blue)], theme.blue);
    }
    let mood = mood(app);
    let color = mood.color(theme);
    let eyes = match page_below(app) {
        // The one in the room and this one are the same.
        AppMode::Cuby => crate::room::eyes(app).text(),
        _ => mood.eyes(),
    };
    let face = Style::default()
        .bg(theme.bg_dark)
        .fg(theme.text_main)
        .add_modifier(Modifier::BOLD);
    let logo = vec![
        Span::styled(" ", Style::default().bg(color)),
        Span::styled(format!(" {eyes} "), face),
        name(color),
    ];
    (logo, color)
}

/// What Cuby says.
pub struct Sentence {
    /// The sentence in a few lengths, the longest first. None if there is
    /// nothing to say.
    pub forms: Vec<String>,
    pub is_good: bool,
}

/// What Cuby has to say in the header. Without Cuby, new events are only
/// counted.
pub fn sentence(app: &App) -> Sentence {
    let news = app.news();
    let forms = match (app.watch.stopped, news) {
        // It says everything there.
        _ if page_below(app) == AppMode::Cuby => Vec::new(),
        _ if !app.settings.cuby => {
            let count = news.map(|news| format!("+{} new", news.count));
            return Sentence {
                forms: count.into_iter().collect(),
                is_good: true,
            };
        }
        (Some(stopped), _) => complaint(stopped),
        (None, Some(news)) => news.says.clone(),
        (None, None) => Vec::new(),
    };
    Sentence {
        forms: forms.iter().map(|form| format!("“{form}”")).collect(),
        is_good: app.watch.stopped.is_none(),
    }
}

/// What is wrong, in a few lengths, and the command that helps.
pub fn complaint(stopped: Stopped) -> Vec<String> {
    let (long, short, command) = match stopped {
        Stopped::Commits => (
            "I can't see your commits.",
            "I can't see commits.",
            "traz init",
        ),
        Stopped::CommitsWithOtherHooks => (
            "I can't see your commits.",
            "I can't see commits.",
            "traz doctor",
        ),
        Stopped::LastCommit => (
            "I missed your last commit.",
            "I missed a commit.",
            "traz capture",
        ),
        Stopped::ClaudeCode => (
            "I can't see everything Claude Code does.",
            "I miss things.",
            "traz setup claude",
        ),
    };
    vec![
        format!("{long} Run {command}"),
        format!("{short} Run {command}"),
        format!("Run {command}"),
    ]
}

/// Events that somebody else wrote while traz is open.
pub struct News {
    pub count: usize,
    /// The sentence about them, in a few lengths.
    pub says: Vec<String>,
    since: Instant,
}

impl News {
    pub fn new(events: &[&Event]) -> Self {
        Self {
            count: events.len(),
            says: thanks(events),
            since: Instant::now(),
        }
    }

    /// Whether they are still news. The events are highlighted as long.
    pub fn is_fresh(&self) -> bool {
        self.since.elapsed() < Duration::from_secs(FRESH_SECS)
    }
}

fn thanks(events: &[&Event]) -> Vec<String> {
    // For example 12 commits that came with a pull.
    let commits = events.iter().all(|e| is_commit(e));
    // The agent, if one wrote them all.
    let agent = events.first().map(|e| e.tool.as_str());
    let agent = agent.filter(|tool| is_agent(tool) && events.iter().all(|e| e.tool == *tool));
    let agent = agent.map(name_of);
    let long = match (events, agent) {
        ([event], agent) => {
            let id = event.id.unwrap_or_default();
            let long = match agent {
                Some(agent) => format!("{agent} saved #{id}."),
                // It can be somebody else's, from a pull.
                None if commits => format!("The new commit is #{id}."),
                None => format!("I saved #{id}."),
            };
            return vec![format!("Got it! {long}"), long, format!("#{id} is new.")];
        }
        (_, Some(agent)) => format!("{agent} saved {} memories.", events.len()),
        _ if commits => format!("{} new commits.", events.len()),
        _ => format!("{} new memories.", events.len()),
    };
    let short = format!("{} are new.", events.len());
    vec![format!("Got it! {long}"), long, short]
}

fn is_commit(event: &Event) -> bool {
    !is_agent(&event.tool) && matches!(event.event_type.as_str(), "commit" | "git_commit")
}

/// The name that people know an agent by.
pub fn name_of(tool: &str) -> String {
    match Tool::from_client(tool) {
        Some(tool) => tool.name().to_owned(),
        // Its program did not say who it is.
        None if tool == "unknown" => "An agent".to_owned(),
        None => crate::timeline::clip(tool, 24),
    }
}

/// Looks now and then whether traz still records.
#[derive(Default)]
pub struct Watch {
    /// What it does not record any more.
    pub stopped: Option<Stopped>,
    /// The look that is going on, and when the last one ended.
    looking: Option<JoinHandle<Option<Stopped>>>,
    looked: Option<Instant>,
}

/// It looks this often…
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// …and while something is wrong, more often: somebody may be fixing it.
const LOOK_AGAIN: Duration = Duration::from_secs(10);

/// Commits to compare with the repository.
const COMMITS: u32 = 500;

impl Watch {
    /// Look again without a wait.
    pub fn hurry(&mut self) {
        self.looked = None;
    }

    fn is_due(&self) -> bool {
        let wait = match self.stopped {
            Some(_) => LOOK_AGAIN,
            None => LOOK_EVERY,
        };
        self.looking.is_none() && self.looked.is_none_or(|at| at.elapsed() >= wait)
    }
}

/// See whether traz still records. git takes a moment, so it runs apart from
/// the screen and the keys, and does not hold up quitting.
pub async fn watch(app: &mut App) {
    if !app.pages().contains(&AppMode::Cuby) || app.notes.single {
        app.watch.stopped = None;
        return;
    }
    if app.watch.looking.as_ref().is_some_and(|l| l.is_finished()) {
        let found = app.watch.looking.take().and_then(|l| l.join().ok());
        app.watch.stopped = found.flatten();
        app.watch.looked = Some(Instant::now());
    }
    if !app.watch.is_due() {
        return;
    }
    app.watch.looked = Some(Instant::now());
    let Some(dir) = project_dir(app.db.path()) else {
        return;
    };
    // Without an answer, say because somebody is writing in the settings, what
    // the last look found stays.
    if let Ok(recorded) = recorded(&app.db).await {
        let look = move || stopped(&dir, recorded.as_ref());
        app.watch.looking = Some(std::thread::spawn(look));
    }
}

/// What the memory says about the commits, if the project wants them recorded.
async fn recorded(db: &Db) -> anyhow::Result<Option<Recorded>> {
    if !TrazConfig::load(db.path().to_path_buf())?.git_hooks {
        return Ok(None);
    }
    // There is a backup from before each deletion.
    let backups = db.backups()?;
    let last = backups.iter().find(|b| b.kind == BackupKind::Automatic);
    Ok(Some(Recorded {
        commits: db.recorded_commits(COMMITS).await?,
        deleted: last.map(|backup| backup.created_at),
    }))
}

/// The folder to look at: where traz was started, if that is in the project
/// with the memory at `db`. The memory that is not in a project holds events
/// from everywhere, so it says nothing about one.
fn project_dir(db: &Path) -> Option<PathBuf> {
    let memory = db.parent().filter(|dir| dir.ends_with(".traz"))?;
    let project = memory.parent()?;
    let here = std::env::current_dir().ok();
    let here = here.filter(|dir| dir.starts_with(project));
    Some(here.unwrap_or_else(|| project.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: i64, tool: &str, kind: &str) -> Event {
        let mut event = Event::new(tool.into(), kind.into(), "x".into(), None, None, None);
        event.id = Some(id);
        event
    }

    #[test]
    fn cuby_says_who_saved_what() {
        let says = |events: &[(&str, &str)]| {
            let events: Vec<_> = (13..).zip(events).collect();
            let events: Vec<_> = events
                .iter()
                .map(|(id, (tool, kind))| event(*id, tool, kind))
                .collect();
            thanks(&events.iter().collect::<Vec<_>>())
        };
        let claude = ("claude-code", "bug_fix");
        let codex = ("codex-mcp-client", "feature");
        let commit = ("git", "commit");
        assert_eq!(
            says(&[claude]),
            [
                "Got it! Claude Code saved #13.",
                "Claude Code saved #13.",
                "#13 is new."
            ]
        );
        for (events, expected) in [
            (&[codex][..], "Got it! Codex saved #13."),
            (&[("zed", "note")], "Got it! zed saved #13."),
            (&[("unknown", "note")], "Got it! An agent saved #13."),
            (&[commit], "Got it! The new commit is #13."),
            (&[("git", "pre_push")], "Got it! I saved #13."),
            (&[("cli", "bug_fix")], "Got it! I saved #13."),
            (&[claude, claude], "Got it! Claude Code saved 2 memories."),
            (&[commit; 12], "Got it! 12 new commits."),
            (&[claude, codex], "Got it! 2 new memories."),
            (&[claude, commit, commit], "Got it! 3 new memories."),
        ] {
            let forms = says(events);
            assert_eq!(forms[0], expected);
            let lengths: Vec<_> = forms.iter().map(|form| form.len()).collect();
            assert!(lengths.is_sorted_by(|a, b| a > b), "{forms:?}");
        }
        let long = name_of(&"x".repeat(60));
        assert_eq!((long.chars().count(), long.ends_with('…')), (24, true));
    }

    #[test]
    fn only_the_memory_of_a_project_says_something_about_it() {
        assert_eq!(project_dir(Path::new("/data/traz/traz.db")), None);
        assert_eq!(project_dir(Path::new("traz.db")), None);
        let elsewhere = project_dir(Path::new("/some/project/.traz/traz.db"));
        assert_eq!(elsewhere, Some(PathBuf::from("/some/project")));
        // From a folder in the project, git looks at the repository there.
        let here = std::env::current_dir().unwrap();
        let above = here.parent().unwrap().join(".traz").join("traz.db");
        assert_eq!(project_dir(&above), Some(here));
    }

    /// The whole way: a project whose commits were recorded, without the hooks.
    #[tokio::test]
    async fn cuby_notices_that_commits_are_not_recorded_any_more() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let mut git = std::process::Command::new("git");
            let identity = ["-c", "user.name=Dev", "-c", "user.email=dev@example.com"];
            // A hook would run the traz of whoever runs the tests.
            git.args(["-c", "core.hooksPath=no-hooks"]);
            let out = git.args(identity).args(args).current_dir(dir.path());
            let out = out.output().unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        let sign = "commit.gpgsign=false";
        git(&["-c", sign, "commit", "-q", "--allow-empty", "-m", "x"]);
        let db = Db::open(&dir.path().join(".traz").join("traz.db"))
            .await
            .unwrap();
        let commit = serde_json::json!({"commit": git(&["rev-parse", "HEAD"])});
        db.insert_event(&event(1, "git", "commit").with_metadata(commit))
            .await
            .unwrap();
        let mut app = App::new(db, vec![], 0, dir.path().join("theme.json"));

        async fn look(app: &mut App) -> Option<Stopped> {
            app.watch.hurry();
            watch(app).await;
            while app.watch.looking.is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
                watch(app).await;
            }
            app.watch.stopped
        }
        assert_eq!(look(&mut app).await, Some(Stopped::Commits));
        assert_eq!(mood(&app), Mood::Dead);
        assert!(!sentence(&app).is_good);
        assert!(sentence(&app).forms[0].ends_with("Run traz init”"));

        // Somebody runs `traz init --no-hooks`, and then `traz init`.
        let mut config = TrazConfig::load(app.db.path().to_path_buf()).unwrap();
        config.set_git_hooks(false).unwrap();
        assert_eq!(look(&mut app).await, None);
        config.set_git_hooks(true).unwrap();
        assert_eq!(look(&mut app).await, Some(Stopped::Commits));
        let traz = Path::new("/opt/traz");
        traz_integrations::git::install_hooks(dir.path(), traz).unwrap();
        assert_eq!(look(&mut app).await, None);
        assert_eq!(mood(&app), Mood::Fine);

        // The hook fails for a commit. That does not matter to a project that
        // does not want the hooks, even if they are there.
        git(&["-c", sign, "commit", "-q", "--allow-empty", "-m", "y"]);
        let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let log = format!("{time} post-commit: Error: database is locked\n");
        std::fs::write(dir.path().join(".git/traz-hooks.log"), log).unwrap();
        assert_eq!(look(&mut app).await, Some(Stopped::LastCommit));
        config.set_git_hooks(false).unwrap();
        assert_eq!(look(&mut app).await, None);

        // Without Cuby there is nobody to say it, so nobody looks.
        app.watch.stopped = Some(Stopped::Commits);
        app.settings.cuby = false;
        watch(&mut app).await;
        assert_eq!(app.watch.stopped, None);
        assert!(app.watch.looking.is_none());
        // Unless somebody asked for its room.
        app.home = AppMode::Cuby;
        config.set_git_hooks(true).unwrap();
        git_hooks_are_gone(dir.path());
        assert_eq!(look(&mut app).await, Some(Stopped::Commits));
    }

    fn git_hooks_are_gone(project: &Path) {
        std::fs::remove_file(project.join(".git/hooks/post-commit")).unwrap();
    }

    #[tokio::test]
    async fn what_was_deleted_last_is_known_from_its_backup() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        let id = db.insert_event(&event(1, "git", "commit")).await.unwrap();
        db.backup().await.unwrap();
        let before = recorded(&db).await.unwrap().unwrap();
        assert_eq!(before.deleted, None, "somebody only made a backup");
        let start = Utc::now() - TimeDelta::seconds(1);
        db.delete_event(id).await.unwrap();
        let after = recorded(&db).await.unwrap().unwrap();
        assert!(after.deleted.is_some_and(|at| at > start));

        // With a mistake in the settings, there is nothing to go by.
        std::fs::write(dir.path().join("config.toml"), "git_hooks = maybe").unwrap();
        assert!(recorded(&db).await.is_err());
    }

    #[test]
    fn a_look_waits_for_the_last_one() {
        let ago = |seconds| Some(Instant::now() - Duration::from_secs(seconds));
        let watch = |stopped, looked| Watch {
            stopped,
            looked,
            looking: None,
        };
        assert!(watch(None, None).is_due());
        assert!(!watch(None, ago(30)).is_due());
        assert!(watch(None, ago(61)).is_due());
        let trouble = Some(Stopped::LastCommit);
        assert!(!watch(trouble, ago(5)).is_due());
        assert!(watch(trouble, ago(11)).is_due());
    }
}
