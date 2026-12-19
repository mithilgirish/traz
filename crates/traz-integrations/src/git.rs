use anyhow::{Context, Result};
use std::path::Path;
use std::process::Command;
use traz_core::Event;

/// Longest diff stored with a captured commit, in bytes. Bigger diffs are cut
/// (with a note) so one generated file cannot bloat the database.
pub const MAX_COMMIT_DIFF: usize = 200_000;

/// Most commits one `traz capture --range` records (the newest ones).
pub const MAX_RANGE_COMMITS: usize = 200;

/// Most files stored with one event (the database's limit).
const MAX_EVENT_FILES: usize = 100;

/// Run git with `args` in `dir` (the current directory if `None`) and
/// return its stdout.
fn git_in(dir: Option<&Path>, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    let out = cmd
        .args(args)
        .output()
        .with_context(|| format!("Failed to run `git {}`. Is git installed?", args.join(" ")))?;
    if !out.status.success() {
        anyhow::bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Capture the latest git commit (`HEAD`) as a traz `Event`.
pub fn capture_latest_commit() -> Result<Event> {
    capture_commit("HEAD")
}

/// Capture commit `rev` as a traz `Event`: its subject and body, author,
/// commit time, branch, changed files and diff (against its first parent,
/// for merges).
///
/// Every field is fitted to the database's limits, so a large commit (many
/// files, a long message, a huge diff) is recorded trimmed instead of being
/// rejected.
pub fn capture_commit(rev: &str) -> Result<Event> {
    capture_commit_in(None, rev)
}

/// [`capture_commit`] in the repository at `dir`.
pub fn capture_commit_in(dir: Option<&Path>, rev: &str) -> Result<Event> {
    let git = |args: &[&str]| git_in(dir, args);
    let rev_arg = format!("{rev}^{{commit}}");
    let full = git(&["rev-parse", "--verify", "--quiet", &rev_arg])
        .with_context(|| format!("No commit named `{rev}`"))?
        .trim()
        .to_string();
    let info = git(&[
        "log",
        "-1",
        "--no-color",
        "--format=%h%x00%s%x00%an%x00%cI%x00%b",
        &full,
    ])?;
    let mut parts = info.splitn(5, '\0');
    let short = parts.next().unwrap_or_default().trim().to_string();
    let subject = parts.next().unwrap_or_default().trim().to_string();
    let author = parts.next().unwrap_or("unknown").trim().to_string();
    let committed = parts.next().unwrap_or_default().trim().to_string();
    let body = parts.next().unwrap_or_default().trim().to_string();

    let branch = branch_scope_in(dir, "git")
        .ok()
        .and_then(|scope| scope.branch_name());
    let co_authors: Vec<String> = body
        .lines()
        .filter_map(|l| {
            let (key, value) = l.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case("co-authored-by")
                .then(|| value.trim().to_string())
        })
        .collect();

    // A merge's changes are what it brought into its first parent; any
    // other commit is compared with its parent (or nothing, for the first).
    let parents = git(&["rev-list", "--parents", "-n", "1", &full])?;
    let first_parent = parents.split_whitespace().nth(1).map(str::to_owned);
    let is_merge = parents.split_whitespace().count() > 2;
    let changes = |extra: &[&str]| -> Result<String> {
        match (&first_parent, is_merge) {
            (Some(parent), true) => {
                let mut args = vec!["diff", "--no-color"];
                args.extend_from_slice(extra);
                args.extend([parent.as_str(), full.as_str()]);
                git(&args)
            }
            _ => {
                let mut args = vec!["show", "--format=", "--no-color"];
                args.extend_from_slice(extra);
                args.push(&full);
                git(&args)
            }
        }
    };

    let files: Vec<String> = changes(&["--name-only"])?
        .lines()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect();

    let mut summary = String::new();
    if !body.is_empty() {
        summary.push_str(&body);
        summary.push_str("\n\n");
    }
    summary.push_str(&format!("author: {author}"));
    if let Some(ref b) = branch {
        summary.push_str(&format!("\nbranch: {b}"));
    }
    let total_files = files.len();
    let files: Vec<String> = files
        .into_iter()
        .take(MAX_EVENT_FILES)
        .map(|f| crate::hooks::clamp_text(f, 480))
        .collect();
    if total_files > files.len() {
        summary.push_str(&format!(
            "\nfiles: {total_files} changed; the first {} are listed",
            files.len()
        ));
    }

    let title = if short.is_empty() {
        subject
    } else {
        format!("{short} — {subject}")
    };
    let mut event = Event::new(
        "git".to_string(),
        "commit".to_string(),
        crate::hooks::clamp_text(title, 480),
        Some(crate::hooks::clamp_text(summary, 9_500)),
        (!files.is_empty()).then_some(files),
        None,
    )
    .with_branch(branch.clone())
    .with_metadata(serde_json::json!({
        "commit": full,
        "commit_hash": short,
        "branch": branch,
        "author": author,
        "co_authors": co_authors,
    }));
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(&committed) {
        event.timestamp = at.with_timezone(&chrono::Utc);
    }

    let patch = changes(&["-U3"]).unwrap_or_default();
    let patch = patch.trim();
    if !patch.is_empty() {
        event = event.with_diff(crate::hooks::clamp_text(patch.to_string(), MAX_COMMIT_DIFF));
    }
    Ok(event)
}

/// The commits in `range` (anything `git rev-list` accepts, such as
/// `ORIG_HEAD..HEAD`), oldest first, without merge commits (their changes are
/// in the commits they merge), at most [`MAX_RANGE_COMMITS`] (the newest).
pub fn commits_in_range(range: &str) -> Result<Vec<String>> {
    commits_in_range_in(None, range)
}

/// [`commits_in_range`] in the repository at `dir`.
pub fn commits_in_range_in(dir: Option<&Path>, range: &str) -> Result<Vec<String>> {
    let max = format!("--max-count={MAX_RANGE_COMMITS}");
    let mut commits: Vec<String> = git_in(dir, &["rev-list", "--no-merges", &max, range, "--"])?
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    commits.reverse();
    Ok(commits)
}

/// The root of the git repository containing the current directory.
pub fn repo_root_of_cwd() -> Option<std::path::PathBuf> {
    git_in(None, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(|p| std::path::PathBuf::from(p.trim()))
        .filter(|p| !p.as_os_str().is_empty())
}

/// The branch checked out in the repository at `dir`, as stored in events.
pub fn branch_name_in(dir: &Path) -> Option<String> {
    branch_scope_in(Some(dir), "git")
        .ok()
        .and_then(|scope| scope.branch_name())
}

/// The uncommitted changes to `files` (relative to `root`) against `HEAD`,
/// at most [`MAX_COMMIT_DIFF`] bytes, or `None` if there are none.
pub fn diff_of_files(root: &Path, files: &[String]) -> Option<String> {
    let mut args = vec!["diff", "HEAD", "--no-color", "--"];
    args.extend(files.iter().map(String::as_str));
    let diff = git_in(Some(root), &args).ok()?;
    let diff = diff.trim();
    (!diff.is_empty()).then(|| crate::hooks::clamp_text(diff.to_string(), MAX_COMMIT_DIFF))
}

/// Files with uncommitted changes (staged, unstaged or untracked), relative
/// to the repository root.
pub fn uncommitted_files() -> Result<Vec<String>> {
    Ok(
        git_in(None, &["status", "--porcelain", "--untracked-files=all"])?
            .lines()
            .filter_map(|l| l.get(3..))
            .map(|p| {
                p.rsplit(" -> ")
                    .next()
                    .unwrap_or(p)
                    .trim_matches('"')
                    .to_string()
            })
            .filter(|p| !p.is_empty())
            .take(100)
            .collect(),
    )
}

/// Get uncommitted changes (staged and unstaged) in the repository as a diff patch.
pub fn get_uncommitted_diff() -> Result<Option<String>> {
    let output = Command::new("git")
        .args(["diff", "HEAD", "--no-color"])
        .output()
        .context("Failed to run git diff")?;

    if !output.status.success() {
        // Head might not exist yet if completely empty repo
        let init_output = Command::new("git")
            .args(["diff", "--no-color"])
            .output()
            .context("Failed to run git diff fallback")?;
        if init_output.status.success() {
            let s = String::from_utf8_lossy(&init_output.stdout)
                .trim()
                .to_string();
            if s.is_empty() {
                return Ok(None);
            }
            return Ok(Some(s));
        }
        return Ok(None);
    }

    let diff = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if diff.is_empty() {
        Ok(None)
    } else {
        Ok(Some(diff))
    }
}

/// Where the current directory is, for scoping memory to a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchScope {
    /// Confirmed to be outside any git repository: no `.git` in this
    /// directory or its ancestors, and `GIT_DIR` unset.
    NotARepository,
    /// On this branch, including a branch with no commits yet.
    Branch(String),
    /// On a detached HEAD at this full commit ID.
    Detached(String),
}

impl BranchScope {
    /// The value stored in an event's `branch_name`: the branch name,
    /// `(detached at <full commit ID>)`, or `None` outside a repository.
    ///
    /// The detached form contains spaces, which git forbids in branch names,
    /// so it can never equal a real branch's name.
    pub fn branch_name(&self) -> Option<String> {
        match self {
            BranchScope::NotARepository => None,
            BranchScope::Branch(name) => Some(name.clone()),
            BranchScope::Detached(commit) => Some(format!("(detached at {commit})")),
        }
    }
}

/// The current branch could not be determined: git is missing, failed, or
/// gave an answer that could not be understood, inside what looks like a
/// repository. Not the same as being outside a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchDetectionError(String);

impl std::fmt::Display for BranchDetectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Could not determine the current git branch: {}", self.0)
    }
}

impl std::error::Error for BranchDetectionError {}

/// Determine the [`BranchScope`] of the current directory.
pub fn current_branch_scope() -> std::result::Result<BranchScope, BranchDetectionError> {
    branch_scope_in(None, "git")
}

/// The branch scope events are stored under in the current directory, as
/// [`BranchScope::branch_name`] describes it.
///
/// For writes, which never delete anything: if the branch cannot be
/// determined (see [`BranchDetectionError`]) this is also `None`. Operations
/// that delete memory must use [`branch_for_deletion`] instead.
pub fn get_current_branch_normalized() -> Option<String> {
    current_branch_scope()
        .ok()
        .and_then(|scope| scope.branch_name())
}

/// The branch scope for an operation that deletes memory scoped to the
/// current branch. Unlike [`get_current_branch_normalized`], a failure to
/// determine the branch is an error rather than `None`, which would aim the
/// deletion at events that have no branch.
pub fn branch_for_deletion() -> Result<Option<String>> {
    current_branch_scope()
        .map(|scope| scope.branch_name())
        .map_err(|e| {
            anyhow::anyhow!(
                "{e}. This operation deletes memory on the current branch, so nothing was \
                 deleted. Run `git status` here to see what is wrong, then retry."
            )
        })
}

/// Get the name of the current git branch, as [`get_current_branch_normalized`]
/// describes it. Fails outside a git repository.
pub fn get_current_branch() -> Result<String> {
    get_current_branch_normalized().context("Not on a git branch (not a git repository?)")
}

fn branch_scope_in(
    dir: Option<&Path>,
    git_program: &str,
) -> std::result::Result<BranchScope, BranchDetectionError> {
    let fail = |msg: String| Err(BranchDetectionError(msg));
    let start = match dir {
        Some(dir) => dir.to_path_buf(),
        None => match std::env::current_dir() {
            Ok(dir) => dir,
            Err(e) => return fail(format!("cannot read the current directory: {e}")),
        },
    };
    // Decided without git, so a missing or broken git can't make a
    // repository look like "no repository".
    if !inside_repository(&start)? {
        return Ok(BranchScope::NotARepository);
    }

    let git = |args: &[&str]| {
        let mut cmd = Command::new(git_program);
        cmd.args(args).current_dir(&start);
        cmd.output()
            .map_err(|e| BranchDetectionError(format!("cannot run `{git_program}`: {e}")))
    };
    let describe = |what: &str, output: &std::process::Output| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let code = output
            .status
            .code()
            .map_or_else(|| "a signal".to_string(), |c| c.to_string());
        format!("`git {what}` exited with {code}: {}", stderr.trim())
    };

    // `symbolic-ref` names the branch even before its first commit. With
    // `--quiet` it exits 0 on a branch, 1 on a detached HEAD, and 128 on
    // any error (which inside a repository means git is broken here).
    let symbolic = git(&["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    match symbolic.status.code() {
        Some(0) => {
            let name = String::from_utf8_lossy(&symbolic.stdout).trim().to_string();
            if name.is_empty() {
                return fail("`git symbolic-ref` printed no branch name".into());
            }
            Ok(BranchScope::Branch(name))
        }
        Some(1) => {
            let commit = git(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?;
            if !commit.status.success() {
                return fail(describe("rev-parse HEAD", &commit));
            }
            let id = String::from_utf8_lossy(&commit.stdout).trim().to_string();
            let is_object_id =
                matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit());
            if !is_object_id {
                return fail(format!(
                    "`git rev-parse HEAD` printed {id:?}, not a commit ID"
                ));
            }
            Ok(BranchScope::Detached(id.to_ascii_lowercase()))
        }
        _ => fail(describe("symbolic-ref HEAD", &symbolic)),
    }
}

/// Whether `start` is inside something git would treat as a repository:
/// `GIT_DIR` is set, or `start` or an ancestor contains `.git` (a directory,
/// or a file for worktrees and submodules), or looks like a git directory
/// itself (bare repositories). Errors other than "not found" are not
/// guessed at.
fn inside_repository(start: &Path) -> std::result::Result<bool, BranchDetectionError> {
    if std::env::var_os("GIT_DIR").is_some_and(|v| !v.is_empty()) {
        return Ok(true);
    }
    let present = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(BranchDetectionError(format!(
            "cannot check {}: {e}",
            path.display()
        ))),
    };
    for dir in start.ancestors() {
        if present(&dir.join(".git"))? {
            return Ok(true);
        }
        if present(&dir.join("HEAD"))?
            && present(&dir.join("objects"))?
            && present(&dir.join("refs"))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The git hooks traz installs, in the order they are installed.
pub const HOOK_NAMES: [&str; 4] = ["post-commit", "post-merge", "post-checkout", "pre-push"];

/// The hook scripts earlier versions installed, recognised so an upgrade
/// replaces them instead of adding a second copy.
const LEGACY_HOOKS: [(&str, &str); 3] = [
    ("post-commit", "traz capture 2>/dev/null || true"),
    (
        "post-checkout",
        "traz: auto-capture branch switches as engineering events",
    ),
    (
        "pre-push",
        "traz: auto-capture git pushes as engineering events",
    ),
];

/// `path` quoted for a POSIX shell. On Windows the path uses forward
/// slashes, which Git's shell understands.
fn shell_quote(path: &Path) -> String {
    let text = path.display().to_string();
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    };
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The traz part of hook `name`, between markers so it can be found and
/// replaced. It runs `traz_bin` (falling back to `traz` on the PATH, for
/// when the binary moves), logs failures to `.git/traz-hooks.log`, and
/// never fails the git command.
pub fn hook_block(name: &str, traz_bin: &Path) -> String {
    let action = match name {
        "post-commit" => "run capture",
        // After a pull or merge: record the commits it brought in (for
        // example PRs merged on GitHub). Commits already recorded are skipped.
        "post-merge" => {
            "if git rev-parse -q --verify ORIG_HEAD >/dev/null; then\n  run capture --range ORIG_HEAD..HEAD\nfi"
        }
        // Only branch switches ($3 = 1) to a different commit or branch, not
        // file checkouts.
        "post-checkout" => {
            "if [ \"$3\" = 1 ] && [ \"$1\" != \"$2\" ]; then\n  \
             branch=$(git branch --show-current)\n  \
             run add --tool git --event-type branch_switch \\\n    \
             --title \"Switched to ${branch:-a detached HEAD}\" \\\n    \
             --summary \"From $1 to $2\"\nfi"
        }
        "pre-push" => {
            "branch=$(git branch --show-current)\n\
             # Strip credentials embedded in the remote URL (https://user:token@host/...).\n\
             remote=$(printf '%s' \"$2\" | sed -E 's#^([a-zA-Z][a-zA-Z0-9+.-]*://)[^/@]*@#\\1#')\n\
             commits=$(git log \"origin/$branch..HEAD\" --oneline 2>/dev/null | head -10)\n\
             run add --tool git --event-type pre_push \\\n  \
             --title \"Pushed $branch to ${remote:-$1}\" \\\n  \
             --summary \"${commits:-No new commits, or no upstream branch.}\""
        }
        other => panic!("traz does not install a {other} hook"),
    };
    format!(
        "# >>> traz {name} >>>\n\
         # traz records this in your engineering timeline. Failures are logged\n\
         # to .git/traz-hooks.log and never stop git.\n\
         TRAZ={bin}; [ -x \"$TRAZ\" ] || TRAZ=traz\n\
         run() {{\n  \
           if ! out=$(\"$TRAZ\" \"$@\" 2>&1 >/dev/null); then\n    \
             printf '%s {name}: %s\\n' \"$(date '+%Y-%m-%d %H:%M:%S')\" \"$out\" \\\n      \
               >>\"$(git rev-parse --git-dir)/traz-hooks.log\"\n  \
           fi\n\
         }}\n\
         {action}\n\
         # <<< traz {name} <<<\n",
        bin = shell_quote(traz_bin),
    )
}

/// Write traz's block into hook file `hook_path`: replace an earlier traz
/// block, replace a whole hook an older traz wrote, or else append to the
/// existing hook (keeping what is there) or create it.
fn write_hook(hook_path: &Path, name: &str, block: &str) -> Result<()> {
    let begin = format!("# >>> traz {name} >>>");
    let end = format!("# <<< traz {name} <<<");
    let existing = std::fs::read_to_string(hook_path).unwrap_or_default();
    let legacy = LEGACY_HOOKS
        .iter()
        .any(|(n, marker)| *n == name && existing.contains(marker))
        && existing.lines().filter(|l| l.starts_with("#!")).count() <= 1
        && existing.len() < 2_000
        && !existing.contains(&begin);

    let content = if let (Some(b), Some(e)) = (existing.find(&begin), existing.find(&end)) {
        let after = e + end.len();
        let after = after + usize::from(existing[after..].starts_with('\n'));
        format!("{}{}{}", &existing[..b], block, &existing[after..])
    } else if existing.trim().is_empty() || legacy {
        format!("#!/bin/sh\n{block}")
    } else {
        let mut content = existing.clone();
        if !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(block);
        content
    };

    if let Some(parent) = hook_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(hook_path, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(hook_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(hook_path, perms)?;
    }
    Ok(())
}

/// The hooks directory of the repository at `repo_path` (respecting
/// `core.hooksPath` and worktrees).
pub fn hooks_dir(repo_path: &Path) -> Result<std::path::PathBuf> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-path", "hooks"])
        .current_dir(repo_path)
        .output()
        .context("Failed to run `git rev-parse --git-path hooks`")?;
    if !output.status.success() {
        anyhow::bail!("Not a git repository: {}", repo_path.display());
    }
    let dir = std::path::PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    Ok(if dir.is_absolute() {
        dir
    } else {
        repo_path.join(dir)
    })
}

/// Install hook `name` in the repository at `repo_path`, running `traz_bin`.
pub fn install_hook(repo_path: &Path, name: &str, traz_bin: &Path) -> Result<std::path::PathBuf> {
    let path = hooks_dir(repo_path)?.join(name);
    write_hook(&path, name, &hook_block(name, traz_bin))?;
    Ok(path)
}

/// Install every hook in [`HOOK_NAMES`]; returns their paths.
pub fn install_hooks(repo_path: &Path, traz_bin: &Path) -> Result<Vec<std::path::PathBuf>> {
    HOOK_NAMES
        .iter()
        .map(|name| install_hook(repo_path, name, traz_bin))
        .collect()
}

/// Which of [`HOOK_NAMES`] are installed in the repository at `repo_path`.
pub fn installed_hooks(repo_path: &Path) -> Result<Vec<(&'static str, bool)>> {
    let dir = hooks_dir(repo_path)?;
    Ok(HOOK_NAMES
        .iter()
        .map(|name| {
            let text = std::fs::read_to_string(dir.join(name)).unwrap_or_default();
            (*name, text.contains(&format!("# >>> traz {name} >>>")))
        })
        .collect())
}

/// The last line of the hook error log, if any hook has failed.
pub fn last_hook_error(repo_path: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(repo_path)
        .output()
        .ok()?;
    let dir = std::path::PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let dir = if dir.is_absolute() {
        dir
    } else {
        repo_path.join(dir)
    };
    std::fs::read_to_string(dir.join("traz-hooks.log"))
        .ok()?
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    #[test]
    fn hook_blocks_run_traz_by_path_log_failures_and_never_fail() {
        let bin = Path::new("/opt/my tools/it's/traz");
        for name in HOOK_NAMES {
            let block = hook_block(name, bin);
            assert!(
                block.starts_with(&format!("# >>> traz {name} >>>\n")),
                "{block}"
            );
            assert!(
                block.ends_with(&format!("# <<< traz {name} <<<\n")),
                "{block}"
            );
            assert!(
                block.contains(r"TRAZ='/opt/my tools/it'\''s/traz'"),
                "{block}"
            );
            assert!(block.contains("|| TRAZ=traz"), "falls back to the PATH");
            assert!(block.contains("traz-hooks.log"), "failures are logged");
            assert!(
                !block.contains("2>/dev/null ||"),
                "errors are not discarded"
            );
            assert!(!block.contains("exit 1"));
        }
        assert!(hook_block("post-commit", bin).contains("run capture\n"));
        assert!(
            hook_block("post-merge", bin).contains("run capture --range ORIG_HEAD..HEAD"),
            "a pull records the commits it brings in"
        );
        assert!(
            hook_block("post-checkout", bin).contains(r#"[ "$3" = 1 ]"#),
            "file checkouts are not recorded"
        );
        // Credentials embedded in remote URLs must be stripped before logging.
        assert!(hook_block("pre-push", bin).contains("sed -E"));
    }

    /// A fresh directory under the system temp dir, removed on drop.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("traz_{label}_{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Run git in `dir` with a fixed identity and no signing, so the test
    /// doesn't depend on the machine's git configuration.
    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=traz-test",
                "-c",
                "user.email=traz-test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn scope(dir: &TempDir) -> std::result::Result<BranchScope, BranchDetectionError> {
        branch_scope_in(Some(&dir.0), "git")
    }

    /// The system temp dir must not itself be inside a repository for the
    /// outside-a-repository tests.
    fn temp_dir_is_outside_any_repository(dir: &TempDir) -> bool {
        let outside = !inside_repository(&dir.0).unwrap();
        if !outside {
            eprintln!("skipping: the temp dir is inside a git repository");
        }
        outside
    }

    #[test]
    fn outside_a_repository_is_confirmed_without_git() {
        let dir = TempDir::new("branch_norepo");
        if !temp_dir_is_outside_any_repository(&dir) {
            return;
        }
        assert_eq!(scope(&dir), Ok(BranchScope::NotARepository));
        // No git needed to know there is no repository.
        assert_eq!(
            branch_scope_in(Some(&dir.0), "traz-test-no-such-git"),
            Ok(BranchScope::NotARepository)
        );
        assert_eq!(BranchScope::NotARepository.branch_name(), None);
    }

    #[test]
    fn branch_without_commits_is_the_branch_name() {
        let dir = TempDir::new("branch_unborn");
        git(&dir.0, &["init", "-q"]);
        git(&dir.0, &["checkout", "-q", "-b", "feat/unborn"]);
        assert_eq!(scope(&dir), Ok(BranchScope::Branch("feat/unborn".into())));
    }

    #[test]
    fn branch_on_a_branch_and_detached() {
        let dir = TempDir::new("branch_detached");
        git(&dir.0, &["init", "-q"]);
        git(&dir.0, &["checkout", "-q", "-b", "feat/x"]);
        git(&dir.0, &["commit", "-q", "--allow-empty", "-m", "first"]);
        assert_eq!(scope(&dir), Ok(BranchScope::Branch("feat/x".into())));

        let sha = git(&dir.0, &["rev-parse", "HEAD"]);
        git(&dir.0, &["checkout", "-q", "--detach"]);
        let detached = scope(&dir).unwrap();
        assert_eq!(detached, BranchScope::Detached(sha.clone()));
        assert_eq!(detached.branch_name(), Some(format!("(detached at {sha})")));

        // Another commit while detached is a different scope.
        git(&dir.0, &["commit", "-q", "--allow-empty", "-m", "second"]);
        let moved = scope(&dir).unwrap();
        assert!(matches!(moved, BranchScope::Detached(_)));
        assert_ne!(moved, detached);
    }

    #[test]
    fn detached_scope_cannot_collide_with_a_branch_name() {
        let dir = TempDir::new("branch_collide");
        git(&dir.0, &["init", "-q"]);
        git(&dir.0, &["commit", "-q", "--allow-empty", "-m", "first"]);
        let sha = git(&dir.0, &["rev-parse", "HEAD"]);
        git(&dir.0, &["checkout", "-q", "--detach"]);
        let detached = scope(&dir).unwrap().branch_name().unwrap();

        // A branch named like the old `detached@<sha12>` form is just a branch.
        let lookalike = format!("detached@{}", &sha[..12]);
        git(&dir.0, &["checkout", "-q", "-b", lookalike.as_str()]);
        let branch = scope(&dir).unwrap().branch_name().unwrap();
        assert_eq!(branch, lookalike);
        assert_ne!(branch, detached);

        // Git refuses a branch with the detached form's name.
        let status = Command::new("git")
            .args(["check-ref-format", "--branch", detached.as_str()])
            .current_dir(&dir.0)
            .output()
            .unwrap()
            .status;
        assert!(
            !status.success(),
            "{detached:?} must not be a valid branch name"
        );
    }

    #[test]
    fn broken_git_inside_a_repository_is_an_error_not_no_repository() {
        let dir = TempDir::new("branch_broken");
        git(&dir.0, &["init", "-q"]);
        git(&dir.0, &["commit", "-q", "--allow-empty", "-m", "first"]);

        // git missing or not runnable.
        let err = branch_scope_in(Some(&dir.0), "traz-test-no-such-git").unwrap_err();
        assert!(err.to_string().contains("cannot run"), "{err}");

        // git present but failing (here: an unparsable config file).
        let config = dir.0.join(".git").join("config");
        let mut text = fs::read_to_string(&config).unwrap();
        text.push_str("[core\n");
        fs::write(&config, text).unwrap();
        let err = scope(&dir).unwrap_err();
        assert!(err.to_string().contains("exited with 128"), "{err}");

        // Also from a subdirectory.
        let sub = dir.0.join("src");
        fs::create_dir_all(&sub).unwrap();
        assert!(branch_scope_in(Some(&sub), "git").is_err());
    }

    #[test]
    fn test_hook_installation_outside_git_repo_fails() {
        let dir = TempDir::new("nogit");
        assert!(install_hook(&dir.0, "post-commit", Path::new("traz")).is_err());
        assert!(!dir.0.join("hooks").exists());
    }

    /// A new git repository in a temp folder, with a committer identity.
    fn repo() -> TempDir {
        let dir = TempDir::new("git_repo");
        run_git(&dir.0, &["init", "-q", "-b", "main"]);
        run_git(&dir.0, &["config", "user.email", "dev@example.com"]);
        run_git(&dir.0, &["config", "user.name", "Dev"]);
        run_git(&dir.0, &["config", "commit.gpgsign", "false"]);
        dir
    }

    fn run_git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(dir: &Path, file: &str, text: &str, message: &str) -> String {
        fs::write(dir.join(file), text).unwrap();
        run_git(dir, &["add", "-A"]);
        run_git(dir, &["commit", "-q", "-m", message]);
        run_git(dir, &["rev-parse", "HEAD"])
    }

    #[test]
    fn installing_hooks_is_idempotent_keeps_other_hooks_and_upgrades_old_ones() {
        let dir = repo();
        let bin = Path::new("/usr/local/bin/traz");
        let paths = install_hooks(&dir.0, bin).unwrap();
        assert_eq!(paths.len(), HOOK_NAMES.len());
        assert!(installed_hooks(&dir.0).unwrap().iter().all(|(_, on)| *on));

        let post_commit = dir.0.join(".git/hooks/post-commit");
        let first = fs::read_to_string(&post_commit).unwrap();
        assert!(first.starts_with("#!/bin/sh\n# >>> traz post-commit >>>"));
        install_hooks(&dir.0, bin).unwrap();
        assert_eq!(
            fs::read_to_string(&post_commit).unwrap(),
            first,
            "no duplicate"
        );

        // A new binary path replaces the block rather than adding another.
        install_hook(&dir.0, "post-commit", Path::new("/new/traz")).unwrap();
        let moved = fs::read_to_string(&post_commit).unwrap();
        assert_eq!(moved.matches("# >>> traz post-commit >>>").count(), 1);
        assert!(moved.contains("TRAZ='/new/traz'"));

        // Someone else's hook is kept, with traz's block added after it.
        fs::write(&post_commit, "#!/bin/sh\necho 'hello'\n").unwrap();
        install_hook(&dir.0, "post-commit", bin).unwrap();
        let appended = fs::read_to_string(&post_commit).unwrap();
        assert!(appended.starts_with("#!/bin/sh\necho 'hello'\n# >>> traz post-commit >>>"));

        // The hook an older traz wrote is replaced, not run twice.
        fs::write(
            &post_commit,
            "#!/bin/sh\n# traz: auto-capture git commits as engineering events\ntraz capture 2>/dev/null || true\n",
        )
        .unwrap();
        install_hook(&dir.0, "post-commit", bin).unwrap();
        let upgraded = fs::read_to_string(&post_commit).unwrap();
        assert!(!upgraded.contains("2>/dev/null || true"), "{upgraded}");
        assert!(upgraded.contains("# >>> traz post-commit >>>"));
    }

    #[test]
    fn a_captured_commit_has_its_files_diff_author_time_and_co_authors() {
        let dir = repo();
        commit(&dir.0, "a.txt", "one\n", "first");
        let full = commit(
            &dir.0,
            "b.rs",
            "fn main() {}\n",
            "feat: add b\n\nWhy it was needed.\n\nCo-Authored-By: Claude <noreply@anthropic.com>",
        );
        let event = capture_commit_in(Some(&dir.0), "HEAD").unwrap();
        assert_eq!(event.tool, "git");
        assert_eq!(event.event_type, "commit");
        assert!(event.title.ends_with(" — feat: add b"), "{}", event.title);
        assert_eq!(event.files.as_deref(), Some(&["b.rs".to_string()][..]));
        let summary = event.summary.unwrap();
        assert!(summary.starts_with("Why it was needed."), "{summary}");
        assert!(summary.contains("author: Dev"));
        assert!(summary.contains("branch: main"));
        assert!(event.diff.unwrap().contains("+fn main() {}"));
        assert_eq!(event.branch_name.as_deref(), Some("main"));
        let meta = event.metadata.unwrap();
        assert_eq!(meta["commit"], full.as_str());
        assert_eq!(meta["co_authors"][0], "Claude <noreply@anthropic.com>");
        let committed = run_git(&dir.0, &["log", "-1", "--format=%cI"]);
        assert_eq!(
            event.timestamp,
            chrono::DateTime::parse_from_rfc3339(&committed).unwrap()
        );
    }

    #[test]
    fn large_commits_are_trimmed_to_fit_instead_of_rejected() {
        let dir = repo();
        for i in 0..130 {
            fs::write(dir.0.join(format!("f{i}.txt")), "x\n").unwrap();
        }
        let long_subject = "s".repeat(700);
        run_git(&dir.0, &["add", "-A"]);
        run_git(&dir.0, &["commit", "-q", "-m", &long_subject]);
        let event = capture_commit_in(Some(&dir.0), "HEAD").unwrap();
        assert_eq!(event.files.as_ref().unwrap().len(), 100);
        assert!(event.title.len() <= 480);
        assert!(
            event
                .summary
                .unwrap()
                .contains("130 changed; the first 100 are listed")
        );
    }

    #[test]
    fn a_range_lists_new_commits_oldest_first_without_merges() {
        let dir = repo();
        let base = commit(&dir.0, "a.txt", "1\n", "base");
        run_git(&dir.0, &["checkout", "-q", "-b", "topic"]);
        let t1 = commit(&dir.0, "t.txt", "1\n", "topic 1");
        let t2 = commit(&dir.0, "t.txt", "2\n", "topic 2");
        run_git(&dir.0, &["checkout", "-q", "main"]);
        let m1 = commit(&dir.0, "m.txt", "1\n", "main 1");
        run_git(&dir.0, &["merge", "-q", "--no-edit", "topic"]);

        let range = format!("{base}..HEAD");
        let mut got = commits_in_range_in(Some(&dir.0), &range).unwrap();
        got.sort();
        let mut want = vec![t1.clone(), t2.clone(), m1];
        want.sort();
        assert_eq!(got, want, "the merge commit itself is left out");
        let ordered = commits_in_range_in(Some(&dir.0), &format!("{base}..topic")).unwrap();
        assert_eq!(ordered, vec![t1, t2]);
        // A merge commit captured on its own shows its first-parent diff.
        let merge = capture_commit_in(Some(&dir.0), "HEAD").unwrap();
        assert_eq!(merge.files.as_deref(), Some(&["t.txt".to_string()][..]));
    }
}
