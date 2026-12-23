use std::collections::HashMap;
use std::time::{Duration, Instant};
pub use traz_core::TuiSetting as Setting;
use traz_core::{Event, TuiSettings, TuiTheme};
use traz_db::Db;

use crate::cuby::{News, Watch};

#[derive(Debug, Clone, PartialEq)]
pub enum ConfirmAction {
    Undo(i64),
    /// Rewind as previewed. The preview fixes the branch (the one checked
    /// out when `r` was pressed) and the exact events to delete, so confirming
    /// deletes what the dialog described and nothing written since.
    Rewind(traz_db::RewindPreview),
    /// Compress old events into one epoch event. Confirming compresses
    /// exactly the previewed events, as for a rewind.
    Compress(CompressDialog),
    /// Delete a note that is already among the deleted ones, for good.
    PurgeNote {
        id: i64,
        title: String,
    },
}

/// The compress dialog's state.
#[derive(Debug, Clone, PartialEq)]
pub struct CompressDialog {
    /// What confirming would compress, for the chosen age.
    pub preview: traz_db::CompressPreview,
    /// The user's own summary, put above the generated list of the events.
    pub note: String,
    /// Typing goes into `note` instead of being read as commands.
    pub editing_note: bool,
}

/// The ages (in days) the compress dialog steps through with the arrow keys.
pub const COMPRESS_AGES: [u32; 9] = [1, 3, 7, 14, 30, 60, 90, 180, 365];

/// Longest note the dialog accepts, in characters.
pub const MAX_COMPRESS_NOTE: usize = 500;

impl CompressDialog {
    /// The next age in [`COMPRESS_AGES`] in direction `step` (+1 older,
    /// -1 younger), or the current one at either end.
    pub fn stepped_age(&self, step: i32) -> u32 {
        let days = self.preview.older_than_days();
        if step > 0 {
            COMPRESS_AGES.iter().copied().find(|&a| a > days)
        } else {
            COMPRESS_AGES.iter().rev().copied().find(|&a| a < days)
        }
        .unwrap_or(days)
    }
}

/// The rows of the settings window, in their order.
pub const SETTINGS: [Setting; 4] = [
    Setting::Theme,
    Setting::TimelineLine,
    Setting::EventIds,
    Setting::Cuby,
];

#[derive(Debug, Clone, PartialEq)]
pub enum AppMode {
    List,
    Detail(i64),
    Diff(i64),
    Search,
    Confirm(ConfirmAction),
    Settings,
    /// The notes page. What its keys do is in [`crate::notes::Focus`].
    Notes,
}

pub struct App {
    pub events: Vec<Event>,
    pub all_events: Vec<Event>,
    pub search_scores: Vec<f32>, // Similarity scores for current events
    pub selected: usize,
    pub mode: AppMode,
    pub previous_mode: Option<AppMode>, // Track where to return after Confirm/Settings mode
    pub search_query: String,
    pub status_message: Option<String>,
    pub status_message_time: Option<Instant>,
    pub scroll_offset: usize,
    pub db: Db,
    pub total_count: i64,
    /// Finds the branch a rewind is limited to. Fails if git cannot tell,
    /// in which case the rewind is refused.
    pub branch_probe: fn() -> anyhow::Result<Option<String>>,

    /// How traz looks: what the settings window changes.
    pub settings: TuiSettings,
    /// The folder where they are saved. Without one they are not.
    pub settings_dir: Option<std::path::PathBuf>,
    /// Those that were changed and are not saved yet, and why.
    pub unsaved: Vec<Setting>,
    pub not_saved: Option<String>,
    pub custom_theme_path: std::path::PathBuf,
    /// The selected row of the settings window, one of [`SETTINGS`].
    pub selected_setting: usize,
    /// The key list is shown over the current screen.
    pub show_help: bool,
    /// How many of the newest events are loaded; grows a page at a time.
    pub load_limit: u32,
    /// The database's change counter at the last check, to notice events
    /// other processes (agents, hooks, the CLI) write while traz is open.
    pub data_version: Option<i64>,
    /// When the database was last checked for changes.
    pub last_poll: Option<Instant>,
    /// The characters whose keys are down, on Windows.
    pub keys_down: Vec<char>,
    /// Events that arrived while traz was open, and when.
    pub fresh: HashMap<i64, Instant>,
    /// The events that arrived last, shown briefly.
    pub new_arrivals: Option<News>,
    /// Whether traz still records what it recorded before.
    pub watch: Watch,
    /// The internal notes and their page.
    pub notes: crate::notes::NotesPage,
    /// The page traz was started on ([`AppMode::List`] or [`AppMode::Notes`]).
    pub home: AppMode,
}

/// How often the list checks the database for changes made elsewhere.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

impl App {
    pub fn new(
        db: Db,
        events: Vec<Event>,
        total_count: i64,
        custom_theme_path: std::path::PathBuf,
    ) -> Self {
        Self {
            all_events: events.clone(),
            events,
            search_scores: Vec::new(),
            selected: 0,
            mode: AppMode::List,
            previous_mode: None,
            search_query: String::new(),
            status_message: None,
            status_message_time: None,
            scroll_offset: 0,
            db,
            total_count,
            branch_probe: traz_integrations::git::branch_for_deletion,
            settings: TuiSettings::default(),
            settings_dir: None,
            unsaved: Vec::new(),
            not_saved: None,
            custom_theme_path,
            selected_setting: 0,
            show_help: false,
            load_limit: crate::timeline::PAGE_SIZE,
            data_version: None,
            last_poll: None,
            keys_down: Vec::new(),
            fresh: HashMap::new(),
            new_arrivals: None,
            watch: Watch::default(),
            notes: Default::default(),
            home: AppMode::List,
        }
    }

    /// Leave the timeline or the notes page with Esc: go back to the page traz
    /// was started on. Returns true on that page itself, to quit.
    pub fn leave_page(&mut self) -> bool {
        let quit = self.mode == self.home;
        self.mode = self.home.clone();
        quit
    }

    /// The event with this ID, among those loaded or found by a search.
    pub fn event(&self, id: i64) -> Option<&Event> {
        self.all_events
            .iter()
            .chain(&self.events)
            .find(|e| e.id == Some(id))
    }

    /// How many events exist beyond those loaded.
    pub fn remaining(&self) -> i64 {
        (self.total_count - self.all_events.len() as i64).max(0)
    }

    /// Whether event `id` arrived recently enough to be highlighted.
    pub fn is_fresh(&self, id: i64) -> bool {
        self.fresh
            .get(&id)
            .is_some_and(|at| at.elapsed() < Duration::from_secs(crate::timeline::FRESH_SECS))
    }

    /// The events that arrived last, while that is news.
    pub fn news(&self) -> Option<&News> {
        self.new_arrivals.as_ref().filter(|news| news.is_fresh())
    }

    /// Change the selected setting to its next value, and save it.
    pub fn change_setting(&mut self) {
        let setting = SETTINGS[self.selected_setting];
        let settings = &mut self.settings;
        let changed = match setting {
            Setting::Theme => {
                settings.theme = match settings.theme {
                    TuiTheme::Dark => TuiTheme::Light,
                    TuiTheme::Light => TuiTheme::Custom,
                    TuiTheme::Custom => TuiTheme::Dark,
                };
                match settings.theme {
                    TuiTheme::Dark => "The theme is Catppuccin Dark",
                    TuiTheme::Light => "The theme is Catppuccin Light",
                    TuiTheme::Custom => {
                        write_theme_template(&self.custom_theme_path);
                        "The theme is your own, from theme.json"
                    }
                }
            }
            Setting::TimelineLine => {
                settings.timeline_line = !settings.timeline_line;
                match settings.timeline_line {
                    true => "The timeline has its line",
                    false => "The timeline has no line",
                }
            }
            Setting::EventIds => {
                settings.event_ids = !settings.event_ids;
                match settings.event_ids {
                    true => "Event IDs are shown",
                    false => "Event IDs are hidden",
                }
            }
            Setting::Cuby => {
                settings.cuby = !settings.cuby;
                match settings.cuby {
                    true => "Cuby is back",
                    false => "Cuby is off",
                }
            }
        };
        // Together with those that could not be saved before.
        if !self.unsaved.contains(&setting) {
            self.unsaved.push(setting);
        }
        let saved = match &self.settings_dir {
            Some(dir) => self.settings.save(&self.unsaved, dir),
            None => Ok(()),
        };
        self.not_saved = saved.err().map(|e| in_one_line(&e));
        if self.not_saved.is_none() {
            self.unsaved.clear();
        }
        self.set_status(&format!("✓ {changed}"));
    }

    /// Load the next page of older events, keeping the selection.
    pub async fn load_more(&mut self) -> anyhow::Result<()> {
        if self.remaining() == 0 {
            return Ok(());
        }
        self.load_limit = self.load_limit.saturating_add(crate::timeline::PAGE_SIZE);
        self.refresh(false).await
    }

    /// Re-read the loaded events. The selection stays on the same event
    /// (by ID) when it still exists, so rows arriving above it do not move
    /// it. With `mark_new`, events not seen before are highlighted.
    ///
    /// Search results are left as they are: they are re-run only when the
    /// query changes.
    pub async fn refresh(&mut self, mark_new: bool) -> anyhow::Result<()> {
        let selected_id = self.events.get(self.selected).and_then(|e| e.id);
        let known: std::collections::HashSet<i64> =
            self.all_events.iter().filter_map(|e| e.id).collect();

        let events = self.db.get_latest_events(self.load_limit).await?;
        self.total_count = self.db.count_events().await.unwrap_or(0);

        if mark_new {
            let now = Instant::now();
            let newest_known = known.iter().max().copied().unwrap_or(0);
            let arrived: Vec<&Event> = events
                .iter()
                .filter(|e| e.id.is_some_and(|id| id > newest_known))
                .collect();
            if !arrived.is_empty() {
                self.new_arrivals = Some(News::new(&arrived));
                let ids = arrived.iter().filter_map(|e| e.id);
                self.fresh.extend(ids.map(|id| (id, now)));
            }
        }
        let horizon = Duration::from_secs(crate::timeline::FRESH_SECS);
        self.fresh.retain(|_, at| at.elapsed() < horizon);

        self.all_events = events;
        if self.search_query.is_empty() {
            self.events = self.all_events.clone();
            self.search_scores.clear();
            if let Some(i) =
                selected_id.and_then(|id| self.events.iter().position(|e| e.id == Some(id)))
            {
                self.selected = i;
            }
        }
        self.selected = self.selected.min(self.events.len().saturating_sub(1));
        Ok(())
    }

    /// Every [`POLL_INTERVAL`], check whether another process changed the
    /// database, and if so refresh the list. Skipped while typing a search.
    pub async fn poll_for_changes(&mut self) -> anyhow::Result<()> {
        if self.mode == AppMode::Search
            || self
                .last_poll
                .is_some_and(|at| at.elapsed() < POLL_INTERVAL)
        {
            return Ok(());
        }
        self.last_poll = Some(Instant::now());
        let version = self.db.data_version().await?;
        let changed = self.data_version.is_some_and(|v| v != version);
        self.data_version = Some(version);
        if changed {
            self.refresh(true).await?;
            crate::notes::refresh(self).await?;
            if self.watch.stopped.is_some() {
                // It may be recording again.
                self.watch.hurry();
            }
        }
        Ok(())
    }

    /// Update the current events list based on search.
    /// If embeddings are enabled, it performs a semantic search.
    /// Otherwise, it performs a keyword search in the database.
    pub async fn filter_events(&mut self) {
        self.search_scores.clear();

        if self.search_query.is_empty() {
            self.events = self.all_events.clone();
            return;
        }

        match self
            .db
            .hybrid_search(&self.search_query, &traz_db::SearchFilters::default(), 50)
            .await
        {
            Ok(results) => {
                self.events = results.iter().map(|(e, _)| e.clone()).collect();
                self.search_scores = results.into_iter().map(|(_, s)| s).collect();
            }
            Err(e) => {
                self.set_status(&format!("Search error: {}", e));
            }
        }

        // Clamp selected index to ensure it is in bounds
        if self.events.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.events.len() {
            self.selected = self.events.len() - 1;
        }
    }

    /// Set a temporary status message that clears after 3 seconds
    pub fn set_status(&mut self, msg: &str) {
        self.status_message = Some(msg.to_string());
        self.status_message_time = Some(Instant::now());
    }

    /// Clear the status message if 3 seconds have elapsed
    pub fn check_status_message(&mut self) {
        if let Some(time) = self.status_message_time
            && time.elapsed().as_secs() >= 3
        {
            self.status_message = None;
            self.status_message_time = None;
        }
    }

    /// Reload events from the database
    /// Re-read events after this app changed them (undo, rewind, compress).
    pub async fn reload_events(&mut self) -> anyhow::Result<()> {
        self.refresh(false).await?;
        if !self.search_query.is_empty() {
            self.filter_events().await;
        }
        Ok(())
    }
}

/// An error without the lines that show the place in the file.
pub fn in_one_line(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    text.lines().next().unwrap_or_default().to_owned()
}

/// Write a `theme.json` to start from, if there is none.
fn write_theme_template(path: &std::path::Path) {
    if path.exists() {
        return;
    }
    let template = serde_json::json!({
        "bg_dark": "#1a1b26",
        "panel_bg": "#1f2335",
        "sel_bg": "#33467c",
        "text_muted": "#565f89",
        "text_main": "#c0caf5",
        "blue": "#7aa2f7",
        "green": "#9ece6a",
        "pink": "#bb9af3",
        "yellow": "#e0af68",
        "red": "#f7768e"
    });
    if let Ok(text) = serde_json::to_string_pretty(&template) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, SystemTime};

    async fn setup_test_db(test_name: &str) -> (Db, std::path::PathBuf) {
        let ts = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique_dir =
            std::env::temp_dir().join(format!("traz_tui_app_test_{}_{}", test_name, ts));
        let _ = fs::create_dir_all(&unique_dir);
        let db_path = unique_dir.join("traz.db");
        let db = Db::open(&db_path).await.unwrap();
        (db, unique_dir)
    }

    #[tokio::test]
    async fn test_app_initialization() {
        let (db, test_dir) = setup_test_db("init").await;
        let custom_theme = test_dir.join("theme.json");

        let event1 = traz_core::Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Title 1".to_string(),
            None,
            None,
            None,
        );
        let app = App::new(db, vec![event1.clone()], 1, custom_theme.clone());

        assert_eq!(app.all_events.len(), 1);
        assert_eq!(app.events.len(), 1);
        assert_eq!(app.selected, 0);
        assert_eq!(app.mode, AppMode::List);
        assert_eq!(app.search_query, "");
        assert!(app.status_message.is_none());
        assert_eq!(app.settings, TuiSettings::default());
        assert_eq!(app.custom_theme_path, custom_theme);

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(test_dir);
    }

    #[tokio::test]
    async fn test_app_status_message_lifecycle() {
        let (db, test_dir) = setup_test_db("status").await;
        let mut app = App::new(db, vec![], 0, test_dir.join("theme.json"));

        app.set_status("Hello status");
        assert_eq!(app.status_message, Some("Hello status".to_string()));
        assert!(app.status_message_time.is_some());

        // Call check_status_message immediately - shouldn't clear yet
        app.check_status_message();
        assert_eq!(app.status_message, Some("Hello status".to_string()));

        // Simulate passage of time by mutating the status time backwards by 4 seconds
        app.status_message_time = Some(Instant::now() - Duration::from_secs(4));
        app.check_status_message();

        // Now it should be cleared
        assert!(app.status_message.is_none());
        assert!(app.status_message_time.is_none());

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(test_dir);
    }

    #[tokio::test]
    async fn test_app_filtering_and_reloading() {
        let (db, test_dir) = setup_test_db("filter").await;

        // Insert events directly to DB so reloading pulls them
        let e1 = traz_core::Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Compile error solved".to_string(),
            None,
            None,
            None,
        );
        let e2 = traz_core::Event::new(
            "aider".to_string(),
            "bug_fix".to_string(),
            "Unrelated item".to_string(),
            None,
            None,
            None,
        );
        db.insert_event(&e1).await.unwrap();
        db.insert_event(&e2).await.unwrap();

        let mut app = App::new(
            db,
            vec![e1.clone(), e2.clone()],
            2,
            test_dir.join("theme.json"),
        );

        // 1. Keyword filter
        app.search_query = "error".to_string();
        app.filter_events().await;
        assert_eq!(app.events.len(), 1);
        assert_eq!(app.events[0].title, "Compile error solved");

        // 2. Clear query
        app.search_query.clear();
        app.filter_events().await;
        assert_eq!(app.events.len(), 2);

        // 3. Reload from DB
        app.reload_events().await.unwrap();
        assert_eq!(app.all_events.len(), 2);

        // Close the database first: Windows cannot delete an open file.
        drop(app);
        let _ = fs::remove_dir_all(test_dir);
    }
}
