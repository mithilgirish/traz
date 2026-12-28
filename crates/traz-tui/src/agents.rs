//! The page with the coding agents: what each of them is doing on this computer
//! right now, and what they finished lately. It keeps up by itself.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use traz_core::{LiveAgent, LiveStatus};
use traz_db::LiveStore;
use traz_integrations::live;

use crate::app::{App, AppMode, in_one_line};
use crate::ui::page_below;

/// How often the agents are read while the page is shown, and for the number on
/// its tab.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const LOOK_FROM_AFAR: Duration = Duration::from_secs(3);

/// Agents that PgUp and PgDn move over.
const LIST_PAGE: usize = 5;

/// Which agents are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    All,
    /// Those that work on a task, or wait for the user in the middle of one.
    Active,
    /// Those whose task is over: completed, failed, stopped or stale.
    Finished,
}

pub const VIEWS: [View; 3] = [View::All, View::Active, View::Finished];

impl View {
    pub fn name(self) -> &'static str {
        match self {
            View::All => "All",
            View::Active => "Active",
            View::Finished => "Finished",
        }
    }

    fn has(self, agent: &LiveAgent) -> bool {
        match self {
            View::All => true,
            View::Active => agent.is_busy(),
            View::Finished => agent.status.is_over(),
        }
    }
}

/// The state of the page.
#[derive(Debug, Default)]
pub struct AgentsPage {
    /// Every agent, in the order of the list.
    pub all: Vec<LiveAgent>,
    pub view: View,
    /// Only those of this project are listed.
    pub only_here: bool,
    /// The number of the selected agent.
    pub selected: Option<i64>,
    /// The keys go to what is known about it, and not to the list.
    pub inspects: bool,
    /// The first row of that which is shown.
    pub scroll: usize,
    /// The first row of the list that is shown.
    pub list_scroll: usize,
    /// Why the agents could not be read.
    pub problem: Option<String>,
    /// It is not kept what agents are doing here, because somebody said so.
    pub is_off: bool,
    /// The file in which they are kept. There are none without it.
    pub store: Option<PathBuf>,
    /// This project, by the name that the agents have for it.
    pub project: Option<String>,
    /// When they were read last.
    looked: Option<Instant>,
}

impl AgentsPage {
    /// The agents in `view`, in the order of the list.
    pub fn listed(&self, view: View) -> Vec<&LiveAgent> {
        let agents = self.all.iter();
        agents
            .filter(|agent| view.has(agent) && self.shows(agent))
            .collect()
    }

    /// Whether the agent is in a project that is listed.
    fn shows(&self, agent: &LiveAgent) -> bool {
        !self.only_here || agent.project == self.project
    }

    /// The selected agent, if it is listed.
    pub fn agent(&self) -> Option<&LiveAgent> {
        let listed = self.listed(self.view).into_iter();
        listed.into_iter().find(|a| Some(a.id) == self.selected)
    }

    /// The place of the selected agent in the list.
    pub fn position(&self) -> Option<usize> {
        let listed = self.listed(self.view);
        listed.iter().position(|a| Some(a.id) == self.selected)
    }

    /// How many work on a task, in all projects.
    pub fn active_count(&self) -> usize {
        self.all.iter().filter(|agent| agent.is_busy()).count()
    }

    /// Whether one of them waits for the user.
    pub fn is_any_waiting(&self) -> bool {
        let is_waiting = |agent: &LiveAgent| agent.is_busy() && agent.status == LiveStatus::Waiting;
        self.all.iter().any(is_waiting)
    }

    /// Select the agent at `index` of the list, or the last one.
    fn select(&mut self, index: usize) {
        let listed = self.listed(self.view);
        let index = index.min(listed.len().saturating_sub(1));
        let id = listed.get(index).map(|agent| agent.id);
        if id != self.selected {
            self.selected = id;
            self.scroll = 0;
        }
    }

    fn turn(&mut self, by: isize) {
        let now = VIEWS.iter().position(|v| *v == self.view).unwrap_or(0);
        if let Some(view) = now.checked_add_signed(by).and_then(|i| VIEWS.get(i)) {
            self.view = *view;
            self.show_selected(0);
        }
    }

    /// Keep the selected agent if it is listed, or select the one at `index`.
    fn show_selected(&mut self, index: usize) {
        if self.agent().is_none() {
            self.list_scroll = 0;
            self.select(index);
        }
    }
}

/// Find out where the agents of this computer are kept, and which project this
/// is. Without that, there are none.
pub fn meet(app: &mut App) {
    let config = &app.db.config;
    let dir = std::env::current_dir().unwrap_or_default();
    app.agents.store = config.live_db.clone();
    app.agents.project = live::project_of(config, &dir);
    app.agents.is_off = config.live_store().is_none();
}

/// Read the agents again if it is time to.
pub async fn look(app: &mut App) {
    let every = match page_below(app) {
        AppMode::Agents => LOOK_EVERY,
        _ => LOOK_FROM_AFAR,
    };
    if app.agents.looked.is_none_or(|at| at.elapsed() >= every) {
        reload(app).await;
    }
}

/// Read the agents again. The selection stays on its agent; if that has left the
/// list, it goes to the one that took its place.
async fn reload(app: &mut App) {
    let page = &mut app.agents;
    page.looked = Some(Instant::now());
    let index = page.position().unwrap_or(0);
    match live::known(page.store.as_deref()).await {
        Ok(all) => {
            page.all = all;
            page.problem = None;
        }
        // The ones from before stay: another program can be writing right now.
        Err(e) => page.problem = Some(in_one_line(&e)),
    }
    // Somebody can turn it on again while traz is open.
    if page.all.is_empty() && page.store.is_some() {
        page.is_off = app.db.config.live_store().is_none();
    }
    if page.inspects && page.agent().is_none() {
        if page.all.iter().any(|agent| Some(agent.id) == page.selected) {
            // It is done now, and somebody is reading about it.
            page.view = View::All;
        } else {
            page.inspects = false;
        }
    }
    page.show_selected(index);
}

/// Turn to the page.
pub async fn open(app: &mut App) {
    app.mode = AppMode::Agents;
    app.agents.inspects = false;
    reload(app).await;
}

/// Handle a key on the page. Returns whether to quit.
pub async fn handle_key(app: &mut App, key: KeyEvent) -> Result<bool> {
    let page = &mut app.agents;
    let at = page.position().unwrap_or(0);
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Left | KeyCode::Char('h') if page.inspects => {
            page.inspects = false;
            page.scroll = 0;
        }
        KeyCode::Char('q') => return Ok(true),
        KeyCode::Esc => return Ok(app.leave_page()),
        KeyCode::Tab => app.turn_page(1).await,
        KeyCode::BackTab => app.turn_page(-1).await,

        KeyCode::Up | KeyCode::Char('k') if page.inspects => {
            page.scroll = page.scroll.saturating_sub(1);
        }
        // Drawing limits it to the last row.
        KeyCode::Down | KeyCode::Char('j') if page.inspects => page.scroll += 1,
        KeyCode::PageUp if page.inspects => page.scroll = page.scroll.saturating_sub(10),
        KeyCode::PageDown if page.inspects => page.scroll += 10,
        KeyCode::Up | KeyCode::Char('k') => page.select(at.saturating_sub(1)),
        KeyCode::Down | KeyCode::Char('j') => page.select(at + 1),
        KeyCode::PageUp => page.select(at.saturating_sub(LIST_PAGE)),
        KeyCode::PageDown => page.select(at + LIST_PAGE),
        KeyCode::Home | KeyCode::Char('g') if !page.inspects => page.select(0),
        KeyCode::End | KeyCode::Char('G') if !page.inspects => page.select(usize::MAX),
        KeyCode::Left | KeyCode::Char('h') => page.turn(-1),
        KeyCode::Right | KeyCode::Char('l') if !page.inspects => page.turn(1),
        KeyCode::Enter => page.inspects = page.agent().is_some(),

        KeyCode::Char('p') => only_here(app),
        KeyCode::Char('d') | KeyCode::Delete => remove(app).await,
        KeyCode::Char('c') => clear(app).await,
        KeyCode::Char('n') => crate::notes::open(app).await,
        KeyCode::Char('s') | KeyCode::Char(',') => {
            app.previous_mode = Some(AppMode::Agents);
            app.mode = AppMode::Settings;
            app.selected_setting = 0;
        }
        _ => {}
    }
    Ok(false)
}

/// List only the agents of this project, or all of them again.
fn only_here(app: &mut App) {
    let page = &mut app.agents;
    if page.project.is_none() && !page.only_here {
        app.set_status("✗ This folder is no project with a memory of its own");
        return;
    }
    page.only_here = !page.only_here;
    page.show_selected(0);
    page.inspects &= page.agent().is_some();
    app.set_status(match app.agents.only_here {
        true => "✓ Only the agents of this project",
        false => "✓ The agents of all projects",
    });
}

/// Remove the selected agent from the list.
async fn remove(app: &mut App) {
    let (Some(agent), Some(store)) = (app.agents.agent(), &app.agents.store) else {
        return;
    };
    let name = live::agent_name(&agent.agent).to_owned();
    let removed = match agent.is_open() {
        // It can still be at work, and this does not stop it.
        true => format!("✓ {name} is off the list until its next task"),
        false => format!("✓ {name} is off the list"),
    };
    let id = agent.id;
    let done = async { LiveStore::open(store).await?.remove(id).await };
    match done.await {
        Ok(_) => app.set_status(&removed),
        Err(e) => app.set_status(&format!("✗ {}", in_one_line(&e))),
    }
    reload(app).await;
}

/// Remove the agents that are done with their task, in the projects that are
/// listed.
async fn clear(app: &mut App) {
    let page = &app.agents;
    let Some(store) = page.store.as_ref().filter(|_| !page.all.is_empty()) else {
        return;
    };
    let project = page.project.as_deref().filter(|_| page.only_here);
    let done = async { LiveStore::open(store).await?.clear(project).await };
    let said = match done.await {
        Ok(0) => "No agent is done with its task".to_owned(),
        Ok(1) => "✓ Cleared 1 finished agent".to_owned(),
        Ok(n) => format!("✓ Cleared {n} finished agents"),
        Err(e) => format!("✗ {}", in_one_line(&e)),
    };
    app.set_status(&said);
    reload(app).await;
}

/// The most useful keys, for what is on the page.
pub fn hints(app: &App) -> &'static str {
    let page = &app.agents;
    if page.inspects {
        "j/k Scroll  •  d Remove  •  Esc Back  •  ? All keys"
    } else if page.all.is_empty() {
        "Tab Next page  •  ? All keys"
    } else if page.listed(View::Finished).is_empty() {
        "j/k Move  •  Enter Inspect  •  ←/→ Filter  •  p Project  •  ? All keys"
    } else {
        "j/k Move  •  Enter Inspect  •  ←/→ Filter  •  p Project  •  c Clear finished  •  ? All keys"
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::input::handle_input;
    use chrono::{TimeDelta, Utc};
    use traz_core::{LiveNews, LiveProcess, LiveReport};
    use traz_db::Db;

    /// An app on the page, with a store of its own that other programs can write
    /// to, too.
    pub(crate) struct Page {
        app: App,
        pub(crate) other: LiveStore,
        // Last, so that it is dropped last: Windows cannot delete an open file.
        _dir: tempfile::TempDir,
    }

    impl std::ops::Deref for Page {
        type Target = App;
        fn deref(&self) -> &App {
            &self.app
        }
    }

    impl std::ops::DerefMut for Page {
        fn deref_mut(&mut self) -> &mut App {
            &mut self.app
        }
    }

    pub(crate) fn asked(task: &str) -> LiveNews {
        LiveNews::Asked {
            task: Some(task.to_owned()),
        }
    }

    pub(crate) fn done() -> LiveNews {
        LiveNews::Finished { note: None }
    }

    impl Page {
        /// Without any agents.
        pub(crate) async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
            let store = dir.path().join("live.db");
            let other = LiveStore::open(&store).await.unwrap();
            let mut app = App::new(db, vec![], 0, dir.path().join("theme.json"));
            app.home = AppMode::Agents;
            app.agents.store = Some(store);
            app.agents.project = Some("/work/shop".into());
            open(&mut app).await;
            Self {
                app,
                other,
                _dir: dir,
            }
        }

        /// With one that waits, one that works, and two that are done, one of
        /// them in another project.
        pub(crate) async fn busy() -> Self {
            let mut page = Page::new().await;
            let ask = LiveNews::NeedsUser {
                what: Some("may it run `npm test`?".into()),
            };
            page.says("cursor", "/work/blog", 60, &[asked("Write a post"), done()])
                .await;
            page.says("codex", "/work/shop", 30, &[asked("Add a cart"), done()])
                .await;
            page.says("codex", "/work/blog", 20, &[asked("Fix the feed"), ask])
                .await;
            let edits = ["src/pay.rs", "src/lib.rs"].map(|file| LiveNews::Edited {
                file: file.to_owned(),
            });
            let news: Vec<_> = [asked("Take the payment")]
                .into_iter()
                .chain(edits)
                .collect();
            page.says("claude", "/work/shop", 10, &news).await;
            open(&mut page).await;
            page
        }

        /// An agent of this program's process reports `news`, one second after
        /// the other, the first so many minutes ago.
        pub(crate) async fn says(
            &mut self,
            agent: &str,
            project: &str,
            minutes: i64,
            news: &[LiveNews],
        ) {
            let chat = format!("{agent}-{minutes}");
            for (second, news) in news.iter().enumerate() {
                let ago = TimeDelta::minutes(minutes) - TimeDelta::seconds(second as i64);
                let report = LiveReport::new(agent, &chat, news.clone());
                says(&self.other, report, ago, project, "main").await;
            }
        }

        pub(crate) async fn press(&mut self, code: KeyCode) -> bool {
            handle_input(&mut self.app, code.into()).await.unwrap()
        }

        pub(crate) async fn keys(&mut self, keys: &str) {
            for key in keys.chars() {
                let code = match key {
                    '\n' => KeyCode::Enter,
                    '\t' => KeyCode::Tab,
                    '\u{1b}' => KeyCode::Esc,
                    '>' => KeyCode::Right,
                    '<' => KeyCode::Left,
                    key => KeyCode::Char(key),
                };
                assert!(!self.press(code).await, "{key:?} quits");
            }
        }

        /// The tasks that are listed, and the selected one.
        fn list(&self) -> (Vec<&str>, Option<&str>) {
            let page = &self.agents;
            let listed = page.listed(page.view).into_iter();
            let task = |agent: &LiveAgent| agent.task.clone().unwrap_or_default().leak() as &str;
            (listed.map(task).collect(), page.agent().map(task))
        }
    }

    /// An agent of this program's process said this so long ago.
    pub(crate) async fn says(
        store: &LiveStore,
        report: LiveReport,
        ago: TimeDelta,
        project: &str,
        branch: &str,
    ) {
        let report = LiveReport {
            at: Utc::now() - ago,
            project: Some(project.to_owned()),
            workspace: Some(project.to_owned()),
            branch: Some(branch.to_owned()),
            process: Some(live_process()),
            ..report
        };
        store.report(&report).await.unwrap();
    }

    /// The process that runs the tests: it is there.
    pub(crate) fn live_process() -> LiveProcess {
        let me = traz_integrations::process::find(std::process::id());
        me.unwrap().into()
    }

    #[tokio::test]
    async fn the_list_can_be_filtered() {
        let mut page = Page::busy().await;
        let all = [
            "Fix the feed",
            "Take the payment",
            "Add a cart",
            "Write a post",
        ];
        assert_eq!(page.list(), (all.to_vec(), Some(all[0])));
        assert_eq!(page.agents.active_count(), 2);
        assert!(page.agents.is_any_waiting());
        page.keys("jj").await;
        assert_eq!(page.list().1, Some("Add a cart"));
        // The selected one stays where it is listed, too.
        page.keys(">").await;
        assert_eq!(page.list(), (all[..2].to_vec(), Some(all[0])));
        page.keys(">").await;
        assert_eq!(page.list(), (all[2..].to_vec(), Some(all[2])));
        page.keys(">j").await;
        assert_eq!(page.list().1, Some("Write a post"));
        page.keys("p").await;
        assert_eq!(page.list(), (vec!["Add a cart"], Some("Add a cart")));
        page.keys("<<<").await;
        // The one that was selected among the active ones stays.
        let here = vec!["Take the payment", "Add a cart"];
        assert_eq!(page.list(), (here, Some("Take the payment")));
        page.keys("p").await;
        assert_eq!(page.list(), (all.to_vec(), Some("Take the payment")));
        page.keys("G").await;
        assert_eq!(page.list().1, Some(all[3]));
        page.keys("gk").await;
        assert_eq!(page.list().1, Some(all[0]));

        // One that was asked nothing yet is neither active nor finished.
        page.says("agy", "/work/blog", 1, &[LiveNews::Opened]).await;
        reload(&mut page).await;
        let count = VIEWS.map(|view| page.agents.listed(view).len());
        assert_eq!(count, [5, 2, 2]);

        // Outside of a project there is nothing to filter by.
        page.agents.project = None;
        page.keys("p").await;
        assert!(!page.agents.only_here);
        assert!(page.status_message.as_ref().unwrap().starts_with('✗'));
    }

    #[tokio::test]
    async fn what_happens_elsewhere_shows_by_itself() {
        let mut page = Page::busy().await;
        page.keys("j\n").await;
        assert!(page.agents.inspects);
        let (_, reads) = page.list();
        assert_eq!(reads, Some("Take the payment"));
        // Not before it is time to look.
        page.says("claude", "/work/shop", 10, &[done()]).await;
        look(&mut page).await;
        assert_eq!(page.agents.active_count(), 2);
        page.agents.looked = Instant::now().checked_sub(LOOK_EVERY);
        look(&mut page).await;
        assert_eq!(page.agents.active_count(), 1);
        assert_eq!(page.list().1, Some("Take the payment"), "it stays selected");
        assert!(page.agents.inspects);

        // An agent that is inspected stays, although it is on another tab now.
        page.keys("\u{1b}<<>\n").await;
        assert_eq!(
            (page.agents.view, page.list().1),
            (View::Active, Some("Fix the feed"))
        );
        page.says("codex", "/work/blog", 20, &[LiveNews::Stopped])
            .await;
        reload(&mut page).await;
        assert!(page.agents.inspects);
        assert_eq!(
            (page.agents.view, page.list().1),
            (View::All, Some("Fix the feed"))
        );
        // One that is gone does not.
        let id = page.agents.selected.unwrap();
        page.other.remove(id).await.unwrap();
        reload(&mut page).await;
        assert!(!page.agents.inspects);
        assert_eq!(page.list().0.len(), 3);
        assert!(page.list().1.is_some());

        // The number on the tab is up to date on other pages, but not at once.
        page.keys("\t").await;
        page.says("agy", "/work/blog", 1, &[asked("Draw it")]).await;
        page.agents.looked = Instant::now().checked_sub(LOOK_EVERY);
        look(&mut page).await;
        assert_eq!(page.agents.active_count(), 0);
        page.agents.looked = Instant::now().checked_sub(LOOK_FROM_AFAR);
        look(&mut page).await;
        assert_eq!(page.agents.active_count(), 1);
    }

    #[tokio::test]
    async fn finished_agents_are_cleared() {
        let mut page = Page::busy().await;
        // A program that had the number of this one before.
        let mut before = live_process();
        before.started.push('0');
        let gone = LiveReport {
            process: Some(before),
            ..LiveReport::new("kiro", "crashed", asked("Crash"))
        };
        page.other.report(&gone).await.unwrap();
        page.agents.looked = None;
        look(&mut page).await;
        let stale = page.agents.all.iter().find(|agent| agent.agent == "kiro");
        assert_eq!(stale.unwrap().status, LiveStatus::Stale);

        page.keys("pc").await;
        assert_eq!(
            page.status_message.as_deref(),
            Some("✓ Cleared 1 finished agent")
        );
        assert_eq!(page.list().0, ["Take the payment"]);
        page.keys("pc").await;
        assert_eq!(
            page.status_message.as_deref(),
            Some("✓ Cleared 2 finished agents")
        );
        assert_eq!(page.list().0, ["Fix the feed", "Take the payment"]);
        page.keys("c").await;
        assert_eq!(
            page.status_message.as_deref(),
            Some("No agent is done with its task")
        );
        assert_eq!(page.other.agents().await.unwrap().len(), 2);

        // One of them can go, whatever it does.
        page.keys("gd").await;
        let said = page.status_message.clone().unwrap();
        assert_eq!(said, "✓ Codex is off the list until its next task");
        assert_eq!(
            page.list(),
            (vec!["Take the payment"], Some("Take the payment"))
        );
        page.keys("d").await;
        assert!(page.agents.all.is_empty());
        page.keys("dc\njk").await;
        assert!(!page.agents.inspects);
    }

    #[tokio::test]
    async fn every_key_leads_where_it_says() {
        let mut page = Page::busy().await;
        for (keys, mode) in [
            ("n", AppMode::Notes),
            ("\u{1b}", AppMode::Agents),
            ("s", AppMode::Settings),
            ("\u{1b}", AppMode::Agents),
            ("\t", AppMode::Cuby),
            ("\t", AppMode::List),
            ("a", AppMode::Agents),
        ] {
            page.keys(keys).await;
            assert_eq!(page.mode, mode, "{keys:?}");
        }
        page.keys("?").await;
        assert!(page.show_help);
        page.keys("?\nq").await;
        assert!(!page.agents.inspects, "q closes only what is inspected");
        page.keys("\n<").await;
        assert!(!page.agents.inspects);
        assert!(page.press(KeyCode::Esc).await);
        assert!(page.press(KeyCode::Char('q')).await);
        page.app.home = AppMode::List;
        page.keys("\u{1b}").await;
        assert_eq!(page.mode, AppMode::List);
    }

    #[tokio::test]
    async fn without_a_store_there_are_none() {
        let mut page = Page::new().await;
        assert!(page.agents.all.is_empty() && page.agents.problem.is_none());
        page.agents.store = None;
        page.keys("dcp").await;
        // A file that is no store says so, and the agents from before stay.
        let mut page = Page::busy().await;
        page.agents.store = Some(page.db.path().parent().unwrap().to_path_buf());
        reload(&mut page).await;
        assert!(page.agents.problem.is_some());
        assert_eq!(page.agents.all.len(), 4);
        page.keys("c").await;
        assert!(page.status_message.as_ref().unwrap().starts_with('✗'));
    }
}
