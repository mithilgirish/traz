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
//! is an hour old. Only the last copy of a day stays, and only the newest
//! `safety_copies` days do (default 3, `0` turns the copies off). The biggest
//! copy stays, too: otherwise the copies of the new and nearly empty memory
//! that follows a lost one would push out the lost one.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use chrono::{Duration, Local, Utc};
use traz_core::TrazConfig;

use crate::backup::{Backup, BackupKind, create_private_dir, list_backups, sidecar};
use crate::database::Db;

/// How old the latest copy has to be before the next one is due.
const RENEW_AFTER: Duration = Duration::hours(1);

const PROJECT_FILE: &str = "project.txt";

/// A project whose memory is gone from its folder, but not its safety copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostMemory {
    pub project: PathBuf,
    /// The newest of its safety copies.
    pub copy: Backup,
}

impl Db {
    /// The folder for this memory's safety copies. `None` if it has none,
    /// because it is not a project's or they are turned off.
    pub fn safety_dir(&self) -> Option<PathBuf> {
        if self.config.safety_copies == 0 {
            return None;
        }
        folder_of(&project_of(self.path())?, &self.config)
    }

    /// This memory's safety copies, newest first.
    pub fn safety_copies(&self) -> Result<Vec<Backup>> {
        match self.safety_dir() {
            Some(dir) => list_backups(&dir),
            None => Ok(Vec::new()),
        }
    }

    /// Save a safety copy if one is due, and remove the ones that it replaces.
    /// It costs next to nothing if none is due.
    pub async fn save_safety_copy(&self) -> Result<Option<Backup>> {
        let Some(dir) = self.safety_dir() else {
            return Ok(None);
        };
        // A clock that was wrong once can leave a copy from the future.
        let now = Utc::now();
        let copies = list_backups(&dir)?;
        if let Some(latest) = copies.iter().find(|copy| copy.created_at <= now)
            && (now - latest.created_at < RENEW_AFTER
                || !self.written_since(latest.created_at.into()))
        {
            return Ok(None);
        }
        let notes = self.count_notes().await?;
        if self.count_events().await? == 0 && notes.open + notes.done == 0 {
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
        for old in outdated(&list_backups(&dir)?, self.config.safety_copies) {
            std::fs::remove_file(&old.path)
                .with_context(|| format!("Failed to remove {}", old.path.display()))?;
        }
        Ok(Some(copy))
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
/// copies. Call it where no project's memory was found: then that one is lost.
pub fn lost_memory(folder: &Path, config: &TrazConfig) -> Option<LostMemory> {
    if config.safety_copies == 0 {
        return None;
    }
    let folder = std::fs::canonicalize(folder).ok()?;
    folder.ancestors().find_map(|project| {
        let copies = list_backups(&folder_of(project, config)?).ok()?;
        Some(LostMemory {
            project: shown(project).into(),
            copy: copies.into_iter().next()?,
        })
    })
}

/// Which of `copies`, newest first, are not worth keeping.
fn outdated(copies: &[Backup], days: usize) -> Vec<&Backup> {
    let day = |copy: &Backup| copy.created_at.with_timezone(&Local).date_naive();
    let biggest = copies.iter().rev().max_by_key(|copy| copy.size_bytes);
    let mut seen = Vec::new();
    copies
        .iter()
        .filter(|copy| {
            let last_of_its_day = !seen.contains(&day(copy));
            if last_of_its_day {
                seen.push(day(copy));
            }
            let recent = last_of_its_day && seen.len() <= days;
            !recent && Some(*copy) != biggest
        })
        .collect()
}

/// The project that the database at `path` belongs to: the folder that has the
/// `.traz` folder.
fn project_of(path: &Path) -> Option<PathBuf> {
    let folder = path.parent().filter(|dir| dir.ends_with(".traz"))?;
    let folder = std::fs::canonicalize(folder).ok()?;
    folder.parent().map(Path::to_owned)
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
        project.add_event("b").await;
        assert!(again.written_since(now));
    }

    /// Otherwise there would be no copies until that time.
    #[tokio::test]
    async fn a_copy_from_the_future_does_not_count() {
        let project = Project::new().await;
        project.add_event("a").await;
        let copy = project.save().await.unwrap();
        project.age(copy, -60 * 24 * 365);
        assert!(project.save().await.is_some());
        assert_eq!(project.save().await, None);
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
        assert!(!project.data.exists());
    }

    #[test]
    fn the_last_copies_of_the_newest_days_and_the_biggest_one_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let outdated = |copies: &[(u32, u32, usize)]| {
            let folder = tempfile::tempdir_in(&dir).unwrap();
            for &(day, hour, size) in copies {
                let time = Local.with_ymd_and_hms(2026, 1, day, hour, 0, 0).unwrap();
                let stamp = time.to_utc().format("%Y%m%dT%H%M%S%3fZ");
                let path = folder.path().join(format!("daily-{stamp}.db"));
                std::fs::write(path, vec![0; size]).unwrap();
            }
            let copies = list_backups(folder.path()).unwrap();
            super::outdated(&copies, 3)
                .into_iter()
                .map(|copy| copy.created_at.with_timezone(&Local))
                .map(|time| time.format("%-d %-H").to_string())
                .collect::<Vec<_>>()
        };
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

    #[tokio::test]
    async fn outdated_copies_are_removed() {
        let project = Project::new().await;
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
