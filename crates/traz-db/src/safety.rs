//! Safety copies: every day, a copy of a project's memory in the user's data
//! folder.
//!
//! A project's database and its backups are both in `.traz/`, which git
//! ignores. Deleting that folder, or a `git clean -xdf`, removes them together.
//! A copy in another place survives that, and `traz init` offers to bring it
//! back.
//!
//! # Where they are
//!
//! In `traz/safety/` in the user's data folder, or in `$TRAZ_SAFETY_DIR`. Every
//! project has a folder there, named after the project and a hash of its path:
//!
//! ```text
//! shop-3f9a2c1b/daily-20261223T101530123Z.db
//! shop-3f9a2c1b/project.txt                    the project's path, for people
//! ```
//!
//! The shared memory for work outside of projects has no safety copies: it is
//! in the data folder already.
//!
//! # When, and how many
//!
//! A copy is due when something was written to the database and the latest copy
//! is an hour old. These stay:
//!
//! - the last copy of each day, for the newest `safety_copies` days (default 3,
//!   `0` turns the copies off)
//! - the biggest copy
//! - for a memory that was lost, its last copy for good, and the last ones of
//!   its newest 30 days until the memory after it is a month old. The setting
//!   gets lost together with the memory, and the copies of a new, nearly empty
//!   memory must not push out those of the lost one.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Local, Utc};
use traz_core::TrazConfig;

use crate::backup::{Backup, BackupKind, create_private_dir, list_backups, sidecar};
use crate::database::Db;

/// How old the latest copy has to be before the next one is due.
const RENEW_AFTER: Duration = Duration::hours(1);

/// How old a memory has to be before only one copy is kept of the memory that
/// was lost before it.
const KEEP_LOST_FOR: Duration = Duration::days(30);

/// The most days to keep copies of until then. A tool that syncs `.traz` can
/// make a new file of the database each time, which looks like a loss.
const LOST_DAYS: usize = 30;

const PROJECT_FILE: &str = "project.txt";

/// A project whose memory is gone from its folder, but not its safety copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostMemory {
    pub project: PathBuf,
    /// The newest of its safety copies.
    pub copy: Backup,
}

impl Db {
    /// Whether this memory holds nothing, apart from deleted notes.
    pub async fn is_empty(&self) -> Result<bool> {
        let notes = self.count_notes().await?;
        Ok(self.count_events().await? == 0
            && notes.open + notes.done == 0
            && self.count_prompts().await? == 0)
    }

    /// The folder for this memory's safety copies. `None` if it has none,
    /// because it is not a project's or they are turned off.
    pub fn safety_dir(&self) -> Option<PathBuf> {
        self.safety_folder()
            .filter(|_| self.config.safety_copies > 0)
    }

    /// The same if they are turned off: older ones can still be there.
    pub(crate) fn safety_folder(&self) -> Option<PathBuf> {
        folder_of(&project_of(self.path())?, &self.config)
    }

    /// This memory's safety copies, newest first, with any other backup that
    /// somebody put into their folder.
    pub fn safety_copies(&self) -> Result<Vec<Backup>> {
        match self.safety_dir() {
            Some(dir) => copies_in(&dir),
            None => Ok(Vec::new()),
        }
    }

    /// Save a safety copy if one is due, and remove the ones that it replaces.
    /// It costs next to nothing if none is due.
    pub async fn save_safety_copy(&self) -> Result<Option<Backup>> {
        let Some(dir) = self.safety_dir() else {
            return Ok(None);
        };
        let now = Utc::now();
        if let Some(latest) = daily(&copies_in(&dir)?, now).first()
            && (now - latest.created_at < RENEW_AFTER
                || !self.written_since(latest.created_at.into()))
        {
            return Ok(None);
        }
        // The copy is of the file. On macOS and Linux that can be another
        // database than this one, which somebody deleted while it was in use.
        if Db::open(self.path()).await?.is_empty().await? {
            return Ok(None);
        }

        if let Some(all) = dir.parent().filter(|all| !all.exists()) {
            create_private_dir(all)?;
        }
        let copy = self.write_snapshot(&dir, BackupKind::Daily, None).await?;
        if let Some(project) = project_of(self.path()) {
            std::fs::write(dir.join(PROJECT_FILE), shown(&project) + "\n")
                .with_context(|| format!("Failed to write to {}", dir.display()))?;
        }
        let copies = copies_in(&dir)?;
        let days = self.config.safety_copies;
        for old in outdated(&copies, days, self.started(), Utc::now()) {
            // Too many copies are not worth an error.
            if let Err(e) = std::fs::remove_file(&old.path) {
                tracing::warn!("Could not remove {}: {e}", old.path.display());
            }
        }
        Ok(Some(copy))
    }

    /// When the database file was created, if the file system knows that.
    fn started(&self) -> Option<DateTime<Utc>> {
        let file = std::fs::metadata(self.path()).ok()?;
        Some(file.created().ok()?.into())
    }

    /// Whether something was written to the database after `time`.
    fn written_since(&self, time: SystemTime) -> bool {
        // The latest changes are in the `-wal` file. It is empty while the
        // database is only read.
        ["", "-wal"].iter().any(|suffix| {
            let file = std::fs::metadata(sidecar(self.path(), suffix));
            file.is_ok_and(|f| f.len() > 0 && f.modified().is_ok_and(|at| at > time))
        })
    }
}

/// The project of the nearest folder, from `folder` upwards, that has safety
/// copies but no memory. `config` is the one found for `folder`: its memory is
/// the shared one then, or that of a project further up.
///
/// This does not depend on `safety_copies`, which is not the project's own.
pub fn lost_memory(folder: &Path, config: &TrazConfig) -> Option<LostMemory> {
    let folder = std::fs::canonicalize(folder).ok()?;
    let found = holder_of(&config.db_path);
    folder
        .ancestors()
        .take_while(|project| Some(*project) != found.as_deref())
        .find_map(|project| {
            let copies = copies_in(&folder_of(project, config)?).ok()?;
            Some(LostMemory {
                project: shown(project).into(),
                copy: copies.into_iter().next()?,
            })
        })
}

/// The backups in `dir`, newest first. Those from the future come last: they
/// were made while the clock was wrong, and are not the newest.
fn copies_in(dir: &Path) -> Result<Vec<Backup>> {
    let now = Utc::now();
    let mut copies = list_backups(dir)?;
    copies.sort_by_key(|copy| copy.created_at > now);
    Ok(copies)
}

/// The safety copies among `copies` that count: not a backup that somebody put
/// there, and none from the future.
fn daily(copies: &[Backup], now: DateTime<Utc>) -> Vec<&Backup> {
    let counts = |copy: &&Backup| copy.kind == BackupKind::Daily && copy.created_at <= now;
    copies.iter().filter(counts).collect()
}

/// Which of `copies`, newest first, are not worth keeping. `started` is when
/// the current memory's database was created: an older copy is of a memory that
/// was lost.
fn outdated(
    copies: &[Backup],
    days: usize,
    started: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Vec<&Backup> {
    let copies = daily(copies, now);
    // A start in the future says nothing: the clock was wrong.
    let started = started.filter(|time| *time <= now);
    let biggest = copies.iter().copied().rev().max_by_key(|c| c.size_bytes);

    let [mut current, mut lost] = [Vec::new(), Vec::new()];
    copies
        .into_iter()
        .filter(|copy| {
            let (seen, days) = match started {
                Some(start) if copy.created_at < start => match now - start < KEEP_LOST_FOR {
                    true => (&mut lost, LOST_DAYS),
                    false => (&mut lost, 1),
                },
                _ => (&mut current, days),
            };
            let day = copy.created_at.with_timezone(&Local).date_naive();
            let last_of_its_day = !seen.contains(&day);
            if last_of_its_day {
                seen.push(day);
            }
            let stays = last_of_its_day && seen.len() <= days;
            !stays && Some(*copy) != biggest
        })
        .collect()
}

/// The folder that has the `.traz` folder with the database at `path`. `None`
/// if it is not a project's memory.
fn holder_of(path: &Path) -> Option<PathBuf> {
    let folder = path.parent().filter(|dir| dir.ends_with(".traz"))?;
    if path.file_name()? != "traz.db" {
        return None;
    }
    let holder = match folder.parent()? {
        here if here.as_os_str().is_empty() => Path::new("."),
        holder => holder,
    };
    std::fs::canonicalize(holder).ok()
}

/// The project that the memory at `path` belongs to. Its `.traz` can be a link:
/// to the memory of another project, which it shares then, or to a folder with
/// any name, which says nothing about a project.
fn project_of(path: &Path) -> Option<PathBuf> {
    let holder = holder_of(path)?;
    let memory = std::fs::canonicalize(path.parent()?).ok()?;
    match memory.parent() {
        Some(owner) if memory.ends_with(".traz") => Some(owner.to_owned()),
        _ => Some(holder),
    }
}

/// The folder for the copies of `project`, a canonical path.
fn folder_of(project: &Path, config: &TrazConfig) -> Option<PathBuf> {
    let path = project.to_string_lossy();
    // FNV-1a. The hash of the standard library may differ between versions.
    let hash = path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let hash = (hash ^ (hash >> 32)) as u32;
    let name = project.file_name().unwrap_or_default().to_string_lossy();
    let name: String = name
        .chars()
        .map(|c| match c {
            c if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') => c,
            _ => '-',
        })
        .take(40)
        .collect();
    let all = config.safety_dir.as_ref()?;
    Some(all.join(format!("{name}-{hash:08x}")))
}

/// A canonical path as people write it: Windows starts it with `\\?\`.
fn shown(path: &Path) -> String {
    let path = path.to_string_lossy();
    match path.strip_prefix(r"\\?\") {
        Some(plain) if !plain.starts_with("UNC") => plain.to_owned(),
        _ => path.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    /// A project with a memory of its own, and a data folder beside it.
    struct Project {
        db: Db,
        folder: PathBuf,
        data: PathBuf,
        // Last, so that it is dropped last: Windows cannot delete an open file.
        dir: tempfile::TempDir,
    }

    impl Project {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("my shop");
            let data = dir.path().join("data").join("safety");
            Self {
                db: open(&folder, &data).await,
                folder,
                data,
                dir,
            }
        }

        async fn add_event(&self, title: &str) {
            let [tool, kind] = ["cli", "note"].map(String::from);
            let event = traz_core::Event::new(tool, kind, title.into(), None, None, None);
            self.db.insert_event(&event).await.unwrap();
        }

        async fn save(&self) -> Option<Backup> {
            self.db.save_safety_copy().await.unwrap()
        }

        /// Turn a copy into one from `minutes` ago.
        fn age(&self, copy: Backup, minutes: i64) {
            let stamp = copy.created_at - Duration::minutes(minutes);
            let name = format!("daily-{}.db", stamp.format("%Y%m%dT%H%M%S%3fZ"));
            std::fs::rename(&copy.path, copy.path.with_file_name(name)).unwrap();
        }

        /// As if the memory had been started days ago. Linux has no way to
        /// change when a file was created.
        #[cfg(any(windows, target_os = "macos"))]
        fn started_days_ago(&self, days: u64) {
            #[cfg(target_os = "macos")]
            use std::os::macos::fs::FileTimesExt;
            #[cfg(windows)]
            use std::os::windows::fs::FileTimesExt;
            let time = SystemTime::now() - std::time::Duration::from_secs(days * 24 * 60 * 60);
            let file = std::fs::OpenOptions::new().write(true).open(self.db.path());
            let times = std::fs::FileTimes::new().set_created(time);
            file.unwrap().set_times(times).unwrap();
        }

        /// Delete the memory, and start a new one in the same folder.
        async fn lose_memory(self) -> Self {
            let Self {
                db,
                folder,
                data,
                dir,
            } = self;
            drop(db);
            std::fs::remove_dir_all(folder.join(".traz")).unwrap();
            Self {
                db: open(&folder, &data).await,
                folder,
                data,
                dir,
            }
        }

        async fn events_in_copies(&self) -> Vec<u64> {
            let mut events = Vec::new();
            for copy in self.db.safety_copies().unwrap() {
                let content = self.db.inspect_backup(&copy.path).await.unwrap();
                events.push(content.events);
            }
            events
        }
    }

    async fn open(project: &Path, data: &Path) -> Db {
        let mut db = Db::open(&project.join(".traz").join("traz.db"))
            .await
            .unwrap();
        db.config.safety_dir = Some(data.to_owned());
        db.config.safety_copies = 3;
        db
    }

    #[tokio::test]
    async fn a_copy_is_saved_outside_the_project() {
        let project = Project::new().await;
        assert_eq!(project.save().await, None);
        assert!(!project.data.exists(), "there was nothing to copy");

        project.add_event("a").await;
        let copy = project.save().await.unwrap();
        assert_eq!(copy.kind, BackupKind::Daily);
        assert_eq!(project.db.safety_copies().unwrap(), [copy]);
        assert!(project.db.backups().unwrap().is_empty());

        // A folder with the name of the project, and its path inside.
        let folder = project.db.safety_dir().unwrap();
        let name = folder.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("my-shop-"), "{name}");
        assert_eq!(folder.parent(), Some(project.data.as_path()));
        let path = std::fs::read_to_string(folder.join(PROJECT_FILE)).unwrap();
        assert!(!path.contains(r"\\?\"), "{path}");
        let path = std::fs::canonicalize(path.trim()).unwrap();
        assert_eq!(path, std::fs::canonicalize(&project.folder).unwrap());
        // No scratch file stays behind.
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn the_next_copy_is_due_after_an_hour() {
        let project = Project::new().await;
        project.add_event("a").await;
        let copy = project.save().await.unwrap();
        project.add_event("b").await;
        assert_eq!(project.save().await, None);
        project.age(copy, 59);
        assert_eq!(project.save().await, None);
        project.age(project.db.safety_copies().unwrap().remove(0), 1);
        assert!(project.save().await.is_some());
        assert_eq!(project.events_in_copies().await[0], 2);
    }

    #[tokio::test]
    async fn nothing_is_copied_when_nothing_was_written() {
        let project = Project::new().await;
        project.add_event("a").await;
        let now = SystemTime::now();
        // Reading does not count, nor does opening the database again.
        project.db.get_recent_events(5).await.unwrap();
        let again = open(&project.folder, &project.data).await;
        for db in [&project.db, &again] {
            assert!(!db.written_since(now));
        }
        // The clock of the file system can be some milliseconds behind: on Windows,
        // it has steps of 16.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        project.add_event("b").await;
        assert!(again.written_since(now));
    }

    /// Otherwise there would be no copies until that time, and the first one to
    /// bring back would be an old one.
    #[tokio::test]
    async fn a_copy_from_the_future_does_not_count() {
        let mut project = Project::new().await;
        project.db.config.safety_copies = 1;
        project.add_event("a").await;
        let copy = project.save().await.unwrap();
        project.age(copy, -60 * 24 * 365);
        project.add_event("b").await;
        assert!(project.save().await.is_some());
        assert_eq!(project.save().await, None);
        // It stays, in case it is today's clock that is wrong.
        assert_eq!(project.events_in_copies().await, [2, 1]);
    }

    /// `traz backup` promises that its backups are never removed.
    #[tokio::test]
    async fn a_backup_that_somebody_put_there_stays() {
        let project = Project::new().await;
        project.add_event("a").await;
        let copy = project.save().await.unwrap();
        let backup = project.db.backup().await.unwrap();
        let moved = copy.path.with_file_name(backup.file_name());
        std::fs::rename(&backup.path, &moved).unwrap();
        // It is no reason to save no copy, either.
        project.age(copy, 90);
        project.add_event("b").await;
        project.save().await.unwrap();
        assert!(moved.is_file());
        assert_eq!(project.db.safety_copies().unwrap().len(), 2 + 1);
        let found = project.db.resolve_backup(&backup.file_name()).unwrap();
        assert_eq!(found, moved);
    }

    /// Notes alone are worth a copy, too.
    #[tokio::test]
    async fn a_memory_with_only_notes_is_copied() {
        let project = Project::new().await;
        let change = crate::NoteChange {
            title: Some("a"),
            ..Default::default()
        };
        project.db.save_note(None, &change, "user").await.unwrap();
        assert!(project.save().await.is_some());
    }

    #[tokio::test]
    async fn there_are_no_copies_when_turned_off_or_outside_a_project() {
        let mut project = Project::new().await;
        project.add_event("a").await;
        project.db.config.safety_copies = 0;
        assert_eq!(project.save().await, None);
        assert_eq!(project.db.safety_dir(), None);

        // The shared memory, or one that `$TRAZ_DB` points to.
        let shared = project.dir.path().join("traz.db");
        let mut db = Db::open(&shared).await.unwrap();
        db.config.safety_dir = Some(project.data.clone());
        assert_eq!(db.safety_dir(), None);
        assert!(db.save_safety_copy().await.unwrap().is_none());
        // Another database in the project's `.traz` is not its memory.
        let test = project.folder.join(".traz").join("test.db");
        let mut db = Db::open(&test).await.unwrap();
        db.config.safety_dir = Some(project.data.clone());
        assert_eq!(db.safety_dir(), None);
        assert!(!project.data.exists());
    }

    /// `hour` o'clock on a day in the winter of 2026.
    fn at(day: u32, hour: u32) -> DateTime<Utc> {
        let first = Local.with_ymd_and_hms(2026, 1, 1, hour, 0, 0).unwrap();
        (first + Duration::days(i64::from(day) - 1)).to_utc()
    }

    /// Which copies are outdated, as "day hour". A copy is its day, its hour and
    /// its size, and the last one was just saved. The memory began at `started`.
    fn outdated(
        copies: &[(u32, u32, usize)],
        days: usize,
        started: Option<(u32, u32)>,
    ) -> Vec<String> {
        let folder = tempfile::tempdir().unwrap();
        for &(day, hour, size) in copies {
            let stamp = at(day, hour).format("%Y%m%dT%H%M%S%3fZ");
            let path = folder.path().join(format!("daily-{stamp}.db"));
            std::fs::write(path, vec![0; size]).unwrap();
        }
        let started = started.map(|(day, hour)| at(day, hour));
        let &(day, hour, _) = copies.last().unwrap();
        let copies = copies_in(folder.path()).unwrap();
        super::outdated(&copies, days, started, at(day, hour))
            .into_iter()
            .map(|copy| copy.created_at.with_timezone(&Local))
            .map(|time| time.format("%-j %-H").to_string())
            .collect()
    }

    #[test]
    fn the_last_copies_of_the_newest_days_and_the_biggest_one_are_kept() {
        let outdated = |copies: &[_]| outdated(copies, 3, None);
        assert_eq!(outdated(&[(1, 9, 5), (2, 9, 5), (3, 9, 5)]), [""; 0]);
        assert_eq!(
            outdated(&[(1, 9, 5), (1, 10, 5), (1, 12, 5)]),
            ["1 10", "1 9"]
        );
        // Days without a copy do not count.
        assert_eq!(
            outdated(&[(1, 9, 5), (4, 9, 5), (9, 9, 5), (20, 9, 5)]),
            ["1 9"]
        );
        // A memory that was lost stays, however long the new one is in use:
        // from an earlier day, and from the same day.
        let lost = [(1, 9, 90), (2, 9, 95), (3, 9, 1), (4, 9, 2), (5, 9, 3)];
        assert_eq!(outdated(&lost), ["1 9"]);
        assert_eq!(outdated(&[(1, 9, 95), (1, 10, 1), (1, 11, 2)]), ["1 10"]);
    }

    /// The setting is lost, too, so only one day may be left of many. And the
    /// new memory can soon be bigger than the lost one.
    #[test]
    fn the_copies_of_a_lost_memory_stay_for_a_month() {
        let lost = [(1, 9, 5), (2, 9, 5), (3, 9, 5), (3, 11, 6)];
        let with = |new: &[(u32, u32, usize)]| [&lost[..], new].concat();
        let started = Some((3, 12));
        // On the same day, and after four weeks.
        let copies = with(&[(3, 13, 7), (3, 14, 8)]);
        assert_eq!(outdated(&copies, 1, started), ["3 13", "3 9"]);
        let copies = with(&[(31, 9, 9), (32, 9, 9)]);
        assert_eq!(outdated(&copies, 1, started), ["31 9", "3 9"]);
        // Later, the last one stays.
        let copies = with(&[(33, 9, 9), (34, 9, 9)]);
        let expected = ["33 9", "3 9", "2 9", "1 9"];
        assert_eq!(outdated(&copies, 1, started), expected);
        // A start in the future does not count.
        let copies = with(&[(4, 9, 9)]);
        let expected = ["3 11", "3 9", "2 9", "1 9"];
        assert_eq!(outdated(&copies, 1, Some((99, 9))), expected);
        // Each day looks like a loss, when a tool that syncs makes new files.
        let copies: Vec<_> = (1..=40).map(|day| (day, 9, 5)).collect();
        let removed = outdated(&copies, 3, Some((40, 8)));
        assert_eq!(removed.len(), 40 - 1 - LOST_DAYS);
        assert_eq!(removed.last().unwrap(), "1 9");
    }

    #[tokio::test]
    async fn a_small_lost_memory_is_not_pushed_out() {
        let project = Project::new().await;
        project.add_event("lost").await;
        let lost = project.save().await.unwrap();
        project.age(lost, 61);
        let project = project.lose_memory().await;
        if project.db.started().is_none() {
            return; // Not every file system knows when a file was created.
        }
        // On the same day, and as big.
        project.add_event("new").await;
        project.save().await.unwrap();
        assert_eq!(project.events_in_copies().await, [1, 1]);
    }

    /// It is the new database that is copied. Windows does not delete an open
    /// file.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_with_a_deleted_database_saves_no_empty_copy() {
        let project = Project::new().await;
        project.add_event("a").await;
        let copy = project.save().await.unwrap();
        project.age(copy, 90);
        std::fs::remove_dir_all(project.folder.join(".traz")).unwrap();
        let new = open(&project.folder, &project.data).await;
        assert!(!project.db.is_empty().await.unwrap());
        assert_eq!(project.save().await, None);
        let copies = new.safety_copies().unwrap();
        assert_eq!(copies.len(), 1);
        let content = new.inspect_backup(&copies[0].path).await.unwrap();
        assert_eq!(content.events, 1);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test]
    async fn outdated_copies_are_removed() {
        let project = Project::new().await;
        project.started_days_ago(20);
        for minutes in [9, 7, 5, 3, 1].map(|days| days * 24 * 60) {
            project.add_event("a").await;
            project.age(project.save().await.unwrap(), minutes);
        }
        project.save().await.unwrap();
        assert_eq!(project.events_in_copies().await, [5, 5, 4]);
    }

    #[tokio::test]
    async fn a_lost_memory_is_found_and_brought_back() {
        let project = Project::new().await;
        project.add_event("a").await;
        project.add_event("b").await;
        let saved = project.save().await.unwrap();
        let Project {
            db,
            folder,
            data,
            dir,
        } = project;
        let config = db.config.clone();
        drop(db);
        std::fs::remove_dir_all(folder.join(".traz")).unwrap();

        // From the project's folder and from one inside it.
        let inside = folder.join("src").join("api");
        std::fs::create_dir_all(&inside).unwrap();
        for from in [&folder, &inside] {
            let lost = lost_memory(from, &config).unwrap();
            assert_eq!(lost.copy, saved);
            let project = std::fs::canonicalize(lost.project).unwrap();
            assert_eq!(project, std::fs::canonicalize(&folder).unwrap());
        }
        assert_eq!(lost_memory(dir.path(), &config), None);

        // The new memory of the same folder finds the copy by its name.
        let db = open(&folder, &data).await;
        let copy = db.resolve_backup(&saved.file_name()).unwrap();
        let restored = db.restore_backup(&copy).await.unwrap();
        assert_eq!(restored.restored_events, 2);
        assert!(copy.is_file(), "the copy stays");
        drop(db);
    }

    /// A folder in a project can have a memory of its own. Without it, traz uses
    /// the one of the project.
    #[tokio::test]
    async fn a_lost_memory_inside_another_project_is_found() {
        let project = Project::new().await;
        project.add_event("a").await;
        project.save().await.unwrap();
        let api = project.folder.join("api");
        let db = open(&api, &project.data).await;
        let [tool, kind, title] = ["cli", "note", "b"].map(String::from);
        let event = traz_core::Event::new(tool, kind, title, None, None, None);
        db.insert_event(&event).await.unwrap();
        let saved = db.save_safety_copy().await.unwrap().unwrap();
        let mut config = db.config.clone();
        let find = |folder: &Path, config: &TrazConfig| {
            lost_memory(folder, config).map(|lost| lost.copy.path)
        };
        config.db_path = db.path().to_owned();
        assert_eq!(find(&api, &config), None);
        drop(db);
        std::fs::remove_dir_all(api.join(".traz")).unwrap();

        config.db_path = project.db.path().to_owned();
        assert_eq!(find(&api, &config).as_ref(), Some(&saved.path));
        assert_eq!(find(&project.folder, &config), None);
        // The setting is that of the memory in use, not of the lost one.
        config.safety_copies = 0;
        assert_eq!(find(&api, &config), Some(saved.path));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_leads_to_the_copies_of_the_right_project() {
        use std::os::unix::fs::symlink;
        let project = Project::new().await;
        project.add_event("a").await;
        project.save().await.unwrap();
        // Two projects whose memories are in one other place.
        let mut names = Vec::new();
        for name in ["one", "two"] {
            let memory = project.dir.path().join("memories").join(name);
            let folder = project.dir.path().join(name);
            std::fs::create_dir_all(&memory).unwrap();
            std::fs::create_dir(&folder).unwrap();
            symlink(&memory, folder.join(".traz")).unwrap();
            let copies = open(&folder, &project.data).await.safety_dir().unwrap();
            names.push(copies.file_name().unwrap().to_str().unwrap().to_owned());
        }
        assert!(names[0].starts_with("one-") && names[1].starts_with("two-"));
        // A worktree that uses the memory of its project.
        let worktree = project.dir.path().join("worktree");
        std::fs::create_dir(&worktree).unwrap();
        symlink(project.folder.join(".traz"), worktree.join(".traz")).unwrap();
        let db = open(&worktree, &project.data).await;
        assert_eq!(db.safety_dir(), project.db.safety_dir());
        let mut config = db.config.clone();
        config.db_path = db.path().to_owned();
        assert_eq!(lost_memory(&worktree, &config), None);
    }

    #[tokio::test]
    async fn projects_with_the_same_name_have_their_own_folders() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut folders = Vec::new();
        for parent in ["a", "b"] {
            let project = dir.path().join(parent).join("shop");
            let db = open(&project, &data).await;
            folders.push(db.safety_dir().unwrap());
            // The same each time.
            assert_eq!(db.safety_dir().unwrap(), folders[folders.len() - 1]);
        }
        assert_ne!(folders[0], folders[1]);
    }
}
