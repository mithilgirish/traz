//! Whether traz still records what it recorded before.
//!
//! When a hook goes missing, nothing says so: no new events come in, and that
//! looks like a quiet day. [`stopped`] finds out, so that `traz tui` can say it.

use anyhow::Result;
use chrono::{DateTime, Local, TimeZone, Utc};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;
use traz_core::TrazConfig;
use traz_db::{BackupKind, Db};

use crate::claude_settings::installed_claude_hooks;
use crate::git::{HookState, custom_hooks_path, failure, git_in, git_runs, runs_traz, state_of};

/// What traz does not record any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// No git hook records commits. `traz init` installs it.
    Commits,
    /// The same, but `traz init` cannot help: git uses the hooks in another
    /// folder, or only the user can change the hook. `traz doctor` says what to do.
    CommitsWithOtherHooks,
    /// The hook failed after the last commit. `traz capture` records it.
    LastCommit,
    /// Some of the hooks that record what Claude Code does are missing.
    /// `traz setup claude` installs them.
    ClaudeCode,
}

/// What the memory says about the commits of a project.
#[derive(Debug, Clone, Default)]
pub struct Recorded {
    /// Their hashes, the newest first (see `Db::recorded_commits`).
    pub commits: Vec<String>,
    /// When something was deleted last. An older commit can be missing because
    /// of that.
    pub deleted: Option<DateTime<Utc>>,
}

impl Recorded {
    /// What `db` says, or `None` if its project does not want its commits recorded.
    pub async fn of(db: &Db) -> Result<Option<Self>> {
        if !TrazConfig::load(db.path().to_path_buf())?.git_hooks {
            return Ok(None);
        }
        // There is a backup from before each deletion.
        let backups = db.backups()?;
        let last = backups.iter().find(|b| b.kind == BackupKind::Automatic);
        Ok(Some(Self {
            commits: db.recorded_commits(COMMITS).await?,
            deleted: last.map(|backup| backup.created_at),
        }))
    }

    /// Whether the commit with this full hash is in the memory.
    fn has(&self, hash: &str) -> bool {
        // Old versions stored a short hash.
        self.commits.iter().any(|known| hash.starts_with(known))
    }
}

/// The hook that records commits.
const HOOK: &str = "post-commit";

/// For so long, a new commit may still be on its way into the memory.
const ON_ITS_WAY: Duration = Duration::from_secs(10);

/// What git writes at each commit.
const WRITTEN: [&str; 2] = ["COMMIT_EDITMSG", "logs/HEAD"];

/// A hook runs right after its commit. But a commit has the time at which the
/// editor for its message was opened, so it is up to so many seconds later.
const RIGHT_AFTER: i64 = 60 * 60;

/// The newest commits in the memory that are looked at.
const COMMITS: u32 = 500;

/// Commits to look for in a repository. More would not say more.
const SAMPLE: usize = 50;

/// What stopped being recorded in the project that `dir` is in, if anything
/// did. Without `recorded`, the project does not want its commits recorded.
///
/// It counts only if it was recorded before: hooks that nobody installed are
/// not missed. This runs git a few times, so not where somebody waits for it.
pub fn stopped(dir: &Path, recorded: Option<&Recorded>) -> Option<Stopped> {
    let repository = Repository::of(dir);
    if let (Some(repository), Some(recorded)) = (&repository, recorded)
        && let Some(stopped) = repository.stopped(recorded)
    {
        return Some(stopped);
    }
    let hooks = installed_claude_hooks(repository.as_ref().map_or(dir, |r| &r.root));
    let installed = hooks.iter().filter(|(_, installed)| *installed).count();
    (installed > 0 && installed < hooks.len()).then_some(Stopped::ClaudeCode)
}

/// Whether the commits that are made in the repository of `dir` get into the memory,
/// whoever sees to that: the hooks of another program can run traz.
pub fn records_commits(dir: &Path, recorded: &Recorded) -> bool {
    Repository::of(dir).is_some_and(|it| it.was_recorded(recorded) && !it.misses_a_commit(recorded))
}

struct Repository {
    root: PathBuf,
    /// The folder with the hooks that git runs.
    hooks: PathBuf,
    git_dir: PathBuf,
}

impl Repository {
    /// The repository that `dir` is in.
    fn of(dir: &Path) -> Option<Self> {
        let args = [
            "rev-parse",
            "--show-toplevel",
            "--git-path",
            "hooks",
            "--git-dir",
        ];
        let paths = git_in(Some(dir), &args).ok()?;
        let mut paths = paths.lines().map(|path| dir.join(path));
        Some(Self {
            root: paths.next()?,
            hooks: paths.next()?,
            git_dir: paths.next()?,
        })
    }

    fn stopped(&self, recorded: &Recorded) -> Option<Stopped> {
        let path = self.hooks.join(HOOK);
        let hook = match std::fs::read(&path) {
            Ok(hook) => Some(String::from_utf8_lossy(&hook).into_owned()),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            // Who knows what is in it.
            Err(_) => return None,
        };
        match hook.as_deref().filter(|_| git_runs(&path)) {
            Some(hook) if hook.contains("traz") && self.failed(recorded) => {
                return Some(Stopped::LastCommit);
            }
            Some(hook) if runs_traz(hook, HOOK) => return None,
            // The hook of another program can run traz, too, and so can a part
            // that is out of date. Then the last commit is in the memory.
            Some(_) if !self.misses_a_commit(recorded) => return None,
            _ => {}
        }
        if !self.was_recorded(recorded) {
            return None;
        }
        let state = hook.map(|hook| state_of(&hook, HOOK));
        let is_up_to_the_user = matches!(state, Some(HookState::LeftAlone | HookState::Skipped))
            || custom_hooks_path(&self.root).is_some();
        Some(if is_up_to_the_user {
            Stopped::CommitsWithOtherHooks
        } else {
            Stopped::Commits
        })
    }

    /// Whether commits of this repository are in the memory. It can hold those
    /// of others, too.
    fn was_recorded(&self, recorded: &Recorded) -> bool {
        let mut args = vec!["rev-list", "--no-walk", "--ignore-missing"];
        // An agent can save any text as a hash, also an option for git.
        let hashes = recorded.commits.iter().map(String::as_str);
        let hashes = hashes.filter(|hash| hash.bytes().all(|b| b.is_ascii_hexdigit()));
        args.extend(hashes.take(SAMPLE));
        args.len() > 3
            && git_in(Some(&self.root), &args).is_ok_and(|found| !found.trim().is_empty())
    }

    /// Whether the last commit that was made here, and not pulled or checked
    /// out, is missing in the memory.
    fn misses_a_commit(&self, recorded: &Recorded) -> bool {
        // The time of the commit does not say how long ago that was: see
        // `RIGHT_AFTER`.
        let is_new = |file: &&str| {
            let written = std::fs::metadata(self.git_dir.join(file)).and_then(|f| f.modified());
            written.is_ok_and(|at| at.elapsed().is_ok_and(|age| age < ON_ITS_WAY))
        };
        if WRITTEN.iter().any(is_new) {
            return false;
        }
        let args = ["log", "-g", "-n", "100", "--format=%H %ct %gs", "HEAD"];
        let log = git_in(Some(&self.root), &args).unwrap_or_default();
        let made = log.lines().find_map(|line| {
            let mut parts = line.splitn(3, ' ');
            let (hash, time, what) = (parts.next()?, parts.next()?, parts.next()?);
            let time: i64 = time.parse().ok()?;
            what.starts_with("commit").then_some((hash, time))
        });
        made.is_some_and(|(hash, time)| {
            recorded.deleted.is_none_or(|at| at.timestamp() < time) && !recorded.has(hash)
        })
    }

    /// Whether the hook failed for the last commit, and it is still missing.
    /// Nothing empties the log, so an old failure in it was for another one.
    fn failed(&self, recorded: &Recorded) -> bool {
        let Some(failed) = self.last_failure() else {
            return false;
        };
        let head = git_in(Some(&self.root), &["log", "-1", "--format=%H %ct"]);
        let head = head.unwrap_or_default();
        let Some((hash, time)) = head.trim().split_once(' ') else {
            return false;
        };
        let after = time.parse().map(|time: i64| failed.timestamp() - time);
        after.is_ok_and(|after| (0..=RIGHT_AFTER).contains(&after)) && !recorded.has(hash)
    }

    /// When the hook failed last, by the log that the hooks write.
    fn last_failure(&self) -> Option<DateTime<Utc>> {
        let log = std::fs::read(self.git_dir.join("traz-hooks.log")).ok()?;
        let log = String::from_utf8_lossy(&log);
        let time = log.lines().rev().find_map(|line| {
            let (time, what) = failure(line)?;
            let failed = what.strip_prefix(HOOK)?.starts_with(':');
            failed.then_some(time)
        })?;
        let time = Local.from_local_datetime(&time).earliest()?;
        Some(time.with_timezone(&Utc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude_settings::{Live, install_claude_hooks, settings_path};
    use crate::git::{hook_block, install_hooks};
    use chrono::TimeDelta;
    use std::fs;
    use std::process::Command;
    use std::time::SystemTime;

    /// A hook would run the traz of whoever runs the tests, which records in
    /// their own memory.
    const NO_HOOKS: [&str; 2] = ["-c", "core.hooksPath=no-hooks"];

    /// Run git as if it was `age` seconds ago.
    fn git_then(dir: &Path, age: i64, args: &[&str]) -> String {
        let time = format!("{} +0000", Utc::now().timestamp() - age);
        let out = Command::new("git")
            .args(NO_HOOKS)
            .args(args)
            .current_dir(dir)
            .env("GIT_COMMITTER_DATE", &time)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {error}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        git_then(dir, 0, args)
    }

    /// Make a commit that is `age` seconds old and return its hash.
    fn commit(dir: &Path, age: i64) -> String {
        git_then(dir, age, &["commit", "-q", "--allow-empty", "-m", "x"]);
        written(dir, age);
        git(dir, &["rev-parse", "HEAD"])
    }

    /// As if git was done with the last commit `age` seconds ago.
    fn written(dir: &Path, age: i64) {
        let then = SystemTime::now() - Duration::from_secs(age as u64);
        for file in WRITTEN {
            let file = fs::File::options()
                .append(true)
                .open(dir.join(".git").join(file));
            file.unwrap().set_modified(then).unwrap();
        }
    }

    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.email", "dev@example.com"]);
        git(dir.path(), &["config", "user.name", "Dev"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        dir
    }

    fn write_hook(dir: &Path, folder: &str, text: &str) {
        let folder = dir.join(folder);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(HOOK), text).unwrap();
        permit(&folder.join(HOOK), 0o755);
    }

    /// Who may read, write and run a file, which matters only on Unix.
    #[cfg_attr(not(unix), allow(unused_variables))]
    fn permit(file: &Path, mode: u32) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    /// What is missing in the repository at `dir`, if the commits with these
    /// hashes are in the memory.
    fn missed(dir: &Path, hashes: &[&str]) -> Option<Stopped> {
        let commits = hashes.iter().map(|h| (*h).to_owned()).collect();
        let recorded = Recorded {
            commits,
            deleted: None,
        };
        stopped(dir, Some(&recorded))
    }

    #[test]
    fn a_missing_hook_counts_only_where_commits_were_recorded() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 100);
        assert_eq!(missed(dir, &[]), None, "they never were");
        let elsewhere = "0123456789".repeat(4);
        let option = "--output=stolen";
        for unknown in [&[&*elsewhere][..], &[option], &[option, &elsewhere]] {
            assert_eq!(missed(dir, unknown), None, "{unknown:?}");
        }
        for known in [&first, &first[..7]] {
            let hashes = [&elsewhere, option, known];
            assert_eq!(missed(dir, &hashes), Some(Stopped::Commits));
        }
        assert_eq!(stopped(dir, None), None, "the project does not want them");

        // From anywhere in the project.
        let deep = dir.join("src").join("deep");
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(missed(&deep, &[&first]), Some(Stopped::Commits));
        install_hooks(dir, Path::new("/opt/traz")).unwrap();
        assert_eq!(missed(&deep, &[&first]), None);

        // The first version of traz wrote its hook without a marker. Whatever
        // is missing in the memory, it is not for want of a hook.
        write_hook(dir, ".git/hooks", "#!/bin/sh\ntraz capture || true\n");
        commit(dir, 50);
        assert_eq!(missed(dir, &[&first]), None);
        let nowhere = tempfile::tempdir().unwrap();
        assert_eq!(missed(nowhere.path(), &[&first]), None);
    }

    /// On Unix, for example after a copy that lost the permissions.
    #[cfg(unix)]
    #[test]
    fn a_hook_that_git_ignores_is_missing_until_traz_init_runs() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 100);
        let install = || install_hooks(dir, Path::new("/opt/traz")).unwrap();
        let installed = || {
            let hooks = crate::git::installed_hooks(dir).unwrap();
            hooks.iter().filter(|(_, it)| *it == HookState::On).count()
        };
        install();
        assert_eq!((missed(dir, &[&first]), installed()), (None, 4));
        permit(&dir.join(".git/hooks").join(HOOK), 0o644);
        let expected = Some(Stopped::Commits);
        assert_eq!((missed(dir, &[&first]), installed()), (expected, 3));
        install();
        assert_eq!((missed(dir, &[&first]), installed()), (None, 4));
    }

    /// The hook of another program can run traz, and nothing in it says so.
    #[test]
    fn the_last_commit_says_whether_another_hook_runs_traz() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 300);
        write_hook(dir, ".git/hooks", "#!/bin/sh\nlefthook run post-commit\n");
        assert_eq!(missed(dir, &[&first]), None);
        let second = commit(dir, 200);
        assert_eq!(missed(dir, &[&first]), Some(Stopped::Commits));
        assert_eq!(missed(dir, &[&second, &first]), None);

        // Somebody else's commit, which came with a pull, says nothing.
        let theirs = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "x"];
        let theirs = git_then(dir, 100, &theirs);
        git(dir, &["merge", "-q", "--ff-only", &theirs]);
        written(dir, 100);
        assert_eq!(git(dir, &["rev-parse", "HEAD"]), theirs);
        assert_eq!(missed(dir, &[&second]), None);

        // The hook of a commit that was made just now may still be running,
        // also if it took a while to write the message.
        commit(dir, 60);
        written(dir, 0);
        assert_eq!(missed(dir, &[&second]), None);
        written(dir, 20);
        assert_eq!(missed(dir, &[&second]), Some(Stopped::Commits));
    }

    /// Older versions of traz added their part at the end, where not every hook gets to.
    #[test]
    fn a_hook_that_ends_before_traz_is_reported_until_traz_init_runs() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 300);
        let second = commit(dir, 200);
        let traz = Path::new("/opt/traz");
        let hook = format!("#!/bin/sh\nexit 0\n{}", hook_block(HOOK, traz));
        write_hook(dir, ".git/hooks", &hook);
        assert_eq!(missed(dir, &[&first]), Some(Stopped::Commits));
        assert_eq!(missed(dir, &[&second, &first]), None, "it got there");
        install_hooks(dir, traz).unwrap();
        assert_eq!(missed(dir, &[&first]), None);

        // `traz init` cannot help with a hook in another language.
        write_hook(dir, ".git/hooks", "#!/usr/bin/env python3\nprint(1)\n");
        let expected = Some(Stopped::CommitsWithOtherHooks);
        assert_eq!(missed(dir, &[&first]), expected);
    }

    /// Say after an undo, a rewind or a compress.
    #[test]
    fn a_commit_that_was_deleted_from_the_memory_is_not_missed() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 300);
        write_hook(dir, ".git/hooks", "#!/bin/sh\nlefthook run post-commit\n");
        commit(dir, 200);
        let deleted = |age| {
            let recorded = Recorded {
                commits: vec![first.clone()],
                deleted: Some(Utc::now() - TimeDelta::seconds(age)),
            };
            stopped(dir, Some(&recorded))
        };
        assert_eq!(deleted(100), None);
        assert_eq!(deleted(250), Some(Stopped::Commits), "that was before");
    }

    /// For example with husky, which has its hooks in `.husky/_`.
    #[test]
    fn traz_init_cannot_help_where_git_uses_other_hooks() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 200);
        install_hooks(dir, Path::new("/opt/traz")).unwrap();
        git(dir, &["config", "core.hooksPath", ".husky/_"]);
        let expected = Some(Stopped::CommitsWithOtherHooks);
        assert_eq!(missed(dir, &[&first]), expected);

        write_hook(dir, ".husky/_", "#!/bin/sh\n. \"$(dirname \"$0\")/h\"\n");
        assert_eq!(missed(dir, &[&first]), None, "it is recorded");
        commit(dir, 100);
        assert_eq!(missed(dir, &[&first]), expected);
        write_hook(dir, ".husky/_", "#!/bin/sh\n/opt/traz capture\n");
        assert_eq!(missed(dir, &[&first]), None);
    }

    #[test]
    fn a_hook_that_failed_for_the_last_commit_is_reported() {
        let dir = repository();
        let dir = dir.path();
        let old = commit(dir, 3 * 60 * 60);
        let first = commit(dir, 300);
        let head = commit(dir, 200);
        install_hooks(dir, Path::new("/opt/traz")).unwrap();
        let log = |age: i64, hook: &str| {
            let time = Local::now() - TimeDelta::seconds(age);
            let time = time.format("%Y-%m-%d %H:%M:%S");
            let text = format!("{time} {hook}: Error: database is locked\n\nCaused by: é\n");
            fs::write(dir.join(".git/traz-hooks.log"), text).unwrap();
        };
        log(190, HOOK);
        let failed = Some(Stopped::LastCommit);
        assert_eq!(missed(dir, &[&first]), failed);
        assert_eq!(missed(dir, &[]), failed, "from the first one on");
        assert_eq!(missed(dir, &[&head]), None, "it is there");
        assert_eq!(stopped(dir, None), None, "the project does not want them");
        log(190, "pre-push");
        assert_eq!(missed(dir, &[&first]), None, "another hook");
        fs::write(dir.join(".git/traz-hooks.log"), "é post-commit: x\n").unwrap();
        assert_eq!(missed(dir, &[&first]), None);

        // The memory can be younger than the failure, and than the last commit.
        log(250, HOOK);
        assert_eq!(missed(dir, &[]), None, "that was for the one before");
        log(190, HOOK);
        git(dir, &["checkout", "-q", "--detach", &old]);
        assert_eq!(missed(dir, &[]), None, "nor was it for this one");
    }

    #[test]
    fn claude_code_needs_all_of_its_hooks_or_none() {
        let repository = repository();
        // In a repository and without one.
        for dir in [repository, tempfile::tempdir().unwrap()] {
            let dir = dir.path();
            assert_eq!(stopped(dir, None), None);
            install_claude_hooks(dir, Path::new("/opt/traz"), Live::No).unwrap();
            assert_eq!(stopped(dir, None), None);
            let settings = fs::read_to_string(settings_path(dir)).unwrap();
            let settings = settings.replace("hook claude summarize", "hook claude other");
            fs::write(settings_path(dir), settings).unwrap();
            assert_eq!(stopped(dir, None), Some(Stopped::ClaudeCode));
            assert_eq!(missed(dir, &[]), Some(Stopped::ClaudeCode));
        }
    }
}
