//! Whether traz still records what it recorded before.
//!
//! When a hook goes missing, nothing says so: no new events come in, and that
//! looks like a quiet day. [`stopped`] finds out, so that `traz tui` can say it.

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::claude_settings::installed_claude_hooks;
use crate::git::{custom_hooks_path, git_in};

/// What traz does not record any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// No git hook records commits. `traz init` installs it.
    Commits,
    /// The same, but git uses the hooks in another folder, which traz leaves
    /// alone. `traz doctor` says what to do.
    CommitsWithOtherHooks,
    /// The hook failed after the last commit. `traz capture` records it.
    LastCommit,
    /// Some of the hooks that record what Claude Code does are missing.
    /// `traz setup claude` installs them.
    ClaudeCode,
}

/// The hook that records commits.
const HOOK: &str = "post-commit";

/// For so many seconds, a new commit may still be on its way into the memory.
const ON_ITS_WAY: i64 = 10;

/// Commits to look for in a repository. More would not say more.
const SAMPLE: usize = 50;

/// What stopped being recorded in the project that `dir` is in, if anything
/// did. `recorded` are the commits in the memory, the newest first (see
/// `Db::recorded_commits`).
///
/// It counts only if it was recorded before: hooks that nobody installed are
/// not missed. This runs git a few times, so not where somebody waits for it.
pub fn stopped(dir: &Path, recorded: &[(String, DateTime<Utc>)]) -> Option<Stopped> {
    let repository = Repository::of(dir);
    if let Some(stopped) = repository.as_ref().and_then(|r| r.stopped(recorded)) {
        return Some(stopped);
    }
    let hooks = installed_claude_hooks(repository.as_ref().map_or(dir, |r| &r.root));
    let installed = hooks.iter().filter(|(_, installed)| *installed).count();
    (installed > 0 && installed < hooks.len()).then_some(Stopped::ClaudeCode)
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

    fn stopped(&self, recorded: &[(String, DateTime<Utc>)]) -> Option<Stopped> {
        let hook = match std::fs::read(self.hooks.join(HOOK)) {
            Ok(hook) => Some(String::from_utf8_lossy(&hook).into_owned()),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            // Who knows what is in it.
            Err(_) => return None,
        };
        match hook {
            Some(hook) if hook.contains("traz") => {
                return self.failed(recorded).then_some(Stopped::LastCommit);
            }
            // The hook of another program can run traz, too. Then the last
            // commit is in the memory.
            Some(_) if !self.misses_a_commit(recorded) => return None,
            _ => {}
        }
        if !self.was_recorded(recorded) {
            return None;
        }
        Some(match custom_hooks_path(&self.root) {
            Some(_) => Stopped::CommitsWithOtherHooks,
            None => Stopped::Commits,
        })
    }

    /// Whether commits of this repository are in the memory. It can hold those
    /// of others, too.
    fn was_recorded(&self, recorded: &[(String, DateTime<Utc>)]) -> bool {
        let mut args = vec!["rev-list", "--no-walk", "--ignore-missing"];
        // An agent can save any text as a hash, also an option for git.
        let hashes = recorded.iter().map(|(hash, _)| hash.as_str());
        let hashes = hashes.filter(|hash| hash.bytes().all(|b| b.is_ascii_hexdigit()));
        args.extend(hashes.take(SAMPLE));
        args.len() > 3
            && git_in(Some(&self.root), &args).is_ok_and(|found| !found.trim().is_empty())
    }

    /// Whether the last commit that was made here, and not pulled or checked
    /// out, is missing in the memory.
    fn misses_a_commit(&self, recorded: &[(String, DateTime<Utc>)]) -> bool {
        let args = ["log", "-g", "-n", "100", "--format=%H %ct %gs", "HEAD"];
        let log = git_in(Some(&self.root), &args).unwrap_or_default();
        let made = log.lines().find_map(|line| {
            let mut parts = line.splitn(3, ' ');
            let (hash, time, what) = (parts.next()?, parts.next()?, parts.next()?);
            let time: i64 = time.parse().ok()?;
            what.starts_with("commit").then_some((hash, time))
        });
        made.is_some_and(|(hash, time)| {
            Utc::now().timestamp() - time >= ON_ITS_WAY && !is_recorded(hash, recorded)
        })
    }

    /// Whether the hook failed after everything that is recorded, so that the
    /// last commit is missing.
    fn failed(&self, recorded: &[(String, DateTime<Utc>)]) -> bool {
        let Some(failed) = self.last_failure() else {
            return false;
        };
        recorded.iter().all(|(_, at)| *at < failed)
            && git_in(Some(&self.root), &["rev-parse", "HEAD"])
                .is_ok_and(|head| !is_recorded(head.trim(), recorded))
    }

    /// When the hook failed last, by the log that the hooks write.
    fn last_failure(&self) -> Option<DateTime<Utc>> {
        let log = std::fs::read(self.git_dir.join("traz-hooks.log")).ok()?;
        let log = String::from_utf8_lossy(&log);
        let time = log.lines().rev().find_map(|line| {
            // "2026-12-23 09:41:00 post-commit: what went wrong"
            let (time, what) = line.split_at_checked(19)?;
            let failed = what.strip_prefix(' ')?.strip_prefix(HOOK)?.starts_with(':');
            let time = NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S").ok()?;
            failed.then_some(time)
        })?;
        let time = Local.from_local_datetime(&time).earliest()?;
        Some(time.with_timezone(&Utc))
    }
}

/// Whether the commit with this full hash is among `recorded`.
fn is_recorded(hash: &str, recorded: &[(String, DateTime<Utc>)]) -> bool {
    // Old versions stored a short hash.
    recorded.iter().any(|(known, _)| hash.starts_with(known))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude_settings::{install_claude_hooks, settings_path};
    use crate::git::install_hooks;
    use chrono::TimeDelta;
    use std::fs;
    use std::process::Command;

    /// Run git as if it was `age` seconds ago.
    fn git_then(dir: &Path, age: i64, args: &[&str]) -> String {
        let time = format!("{} +0000", Utc::now().timestamp() - age);
        let out = Command::new("git")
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
        git(dir, &["rev-parse", "HEAD"])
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
    }

    /// As in the memory: the commits with these hashes, recorded an hour ago.
    fn memory(hashes: &[&str]) -> Vec<(String, DateTime<Utc>)> {
        let at = Utc::now() - TimeDelta::hours(1);
        hashes.iter().map(|h| ((*h).to_owned(), at)).collect()
    }

    #[test]
    fn a_missing_hook_counts_only_where_commits_were_recorded() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 100);
        assert_eq!(stopped(dir, &[]), None, "they never were");
        let elsewhere = "0123456789".repeat(4);
        let option = "--output=stolen";
        for unknown in [&[&*elsewhere][..], &[option], &[option, &elsewhere]] {
            assert_eq!(stopped(dir, &memory(unknown)), None, "{unknown:?}");
        }
        for known in [&first, &first[..7]] {
            let memory = memory(&[&elsewhere, option, known]);
            assert_eq!(stopped(dir, &memory), Some(Stopped::Commits));
        }

        // From anywhere in the project.
        let deep = dir.join("src").join("deep");
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(stopped(&deep, &memory(&[&first])), Some(Stopped::Commits));
        install_hooks(dir, Path::new("/opt/traz")).unwrap();
        assert_eq!(stopped(&deep, &memory(&[&first])), None);

        // The first version of traz wrote its hook without a marker. Whatever
        // is missing in the memory, it is not for want of a hook.
        write_hook(dir, ".git/hooks", "#!/bin/sh\ntraz capture || true\n");
        commit(dir, 50);
        assert_eq!(stopped(dir, &memory(&[&first])), None);
        let nowhere = tempfile::tempdir().unwrap();
        assert_eq!(stopped(nowhere.path(), &memory(&[&first])), None);
    }

    /// The hook of another program can run traz, and nothing in it says so.
    #[test]
    fn the_last_commit_says_whether_another_hook_runs_traz() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 300);
        write_hook(dir, ".git/hooks", "#!/bin/sh\nlefthook run post-commit\n");
        assert_eq!(stopped(dir, &memory(&[&first])), None);
        let second = commit(dir, 200);
        assert_eq!(stopped(dir, &memory(&[&first])), Some(Stopped::Commits));
        assert_eq!(stopped(dir, &memory(&[&second, &first])), None);

        // Somebody else's commit, which came with a pull, says nothing.
        let theirs = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "x"];
        let theirs = git_then(dir, 100, &theirs);
        git(dir, &["merge", "-q", "--ff-only", &theirs]);
        assert_eq!(git(dir, &["rev-parse", "HEAD"]), theirs);
        assert_eq!(stopped(dir, &memory(&[&second])), None);

        // The hook of a commit that was made just now may still be running.
        commit(dir, 0);
        assert_eq!(stopped(dir, &memory(&[&second])), None);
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
        assert_eq!(stopped(dir, &memory(&[&first])), expected);

        write_hook(dir, ".husky/_", "#!/bin/sh\n. \"$(dirname \"$0\")/h\"\n");
        assert_eq!(stopped(dir, &memory(&[&first])), None, "it is recorded");
        commit(dir, 100);
        assert_eq!(stopped(dir, &memory(&[&first])), expected);
        write_hook(dir, ".husky/_", "#!/bin/sh\n/opt/traz capture\n");
        assert_eq!(stopped(dir, &memory(&[&first])), None);
    }

    #[test]
    fn a_hook_that_failed_for_the_last_commit_is_reported() {
        let dir = repository();
        let dir = dir.path();
        let first = commit(dir, 300);
        let head = commit(dir, 200);
        install_hooks(dir, Path::new("/opt/traz")).unwrap();
        let log = |minutes: i64, hook: &str| {
            let time = Local::now() - TimeDelta::minutes(minutes);
            let time = time.format("%Y-%m-%d %H:%M:%S");
            let text = format!("{time} {hook}: Error: database is locked\n\nCaused by: é\n");
            fs::write(dir.join(".git/traz-hooks.log"), text).unwrap();
        };
        log(5, HOOK);
        // The memory is an hour old.
        let failed = Some(Stopped::LastCommit);
        assert_eq!(stopped(dir, &memory(&[&first])), failed);
        assert_eq!(stopped(dir, &[]), failed, "from the first one on");
        assert_eq!(stopped(dir, &memory(&[&head])), None, "it is there");
        log(90, HOOK);
        assert_eq!(stopped(dir, &memory(&[&first])), None, "long ago");
        log(5, "pre-push");
        assert_eq!(stopped(dir, &memory(&[&first])), None, "another hook");
        fs::write(dir.join(".git/traz-hooks.log"), "é post-commit: x\n").unwrap();
        assert_eq!(stopped(dir, &memory(&[&first])), None);
    }

    #[test]
    fn claude_code_needs_all_of_its_hooks_or_none() {
        let repository = repository();
        // In a repository and without one.
        for dir in [repository, tempfile::tempdir().unwrap()] {
            let dir = dir.path();
            assert_eq!(stopped(dir, &[]), None);
            install_claude_hooks(dir, Path::new("/opt/traz")).unwrap();
            assert_eq!(stopped(dir, &[]), None);
            let settings = fs::read_to_string(settings_path(dir)).unwrap();
            let settings = settings.replace("hook claude summarize", "hook claude other");
            fs::write(settings_path(dir), settings).unwrap();
            assert_eq!(stopped(dir, &[]), Some(Stopped::ClaudeCode));
        }
    }
}
