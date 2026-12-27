use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDateTime, Utc};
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

/// Git, set to write file names as they are, not as `"caf\303\251.txt"`.
fn git_command() -> Command {
    let mut cmd = Command::new("git");
    cmd.args(["-c", "core.quotepath=off"]);
    // Otherwise what git thinks of a signature comes before what was asked for.
    cmd.args(["-c", "log.showSignature=false"]);
    cmd
}

/// Options of `git diff` and `git show` for a patch that looks the same with
/// anybody's settings: diff.noprefix leaves out the `a/`, diff.external calls
/// another program.
const PATCH: [&str; 4] = [
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// Run git with `args` in `dir` (the current directory if `None`) and
/// return its stdout.
pub(crate) fn git_in(dir: Option<&Path>, args: &[&str]) -> Result<String> {
    let mut cmd = git_command();
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    output_of(cmd, args)
}

/// Run `git` with `args` and return its stdout.
fn output_of(mut git: Command, args: &[&str]) -> Result<String> {
    let out = git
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

/// The full hash of commit `rev` in the current repository.
pub fn resolve_commit(rev: &str) -> Result<String> {
    Ok(git_in(
        None,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .with_context(|| format!("No commit named `{rev}`"))?
    .trim()
    .to_string())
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
                let mut args = vec!["diff"];
                args.extend(PATCH);
                args.extend_from_slice(extra);
                args.extend([parent.as_str(), full.as_str()]);
                git(&args)
            }
            _ => {
                let mut args = vec!["show", "--format="];
                args.extend(PATCH);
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

/// How many commits the branch checked out at `dir` has, up to `limit`. Those of a
/// branch that was merged into it count as one.
pub fn newest_commits(dir: &Path, limit: usize) -> usize {
    let max = format!("--max-count={limit}");
    let count = ["rev-list", "--first-parent", "--count", &max, "HEAD"];
    git_in(Some(dir), &count)
        .ok()
        .and_then(|count| count.trim().parse().ok())
        .unwrap_or(0)
}

/// The root of the git repository containing the current directory.
pub fn repo_root_of_cwd() -> Option<std::path::PathBuf> {
    repo_root(None)
}

/// The root of the git repository that `dir` is in.
pub fn repo_root_in(dir: &Path) -> Option<std::path::PathBuf> {
    repo_root(Some(dir))
}

fn repo_root(dir: Option<&Path>) -> Option<std::path::PathBuf> {
    git_in(dir, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(|p| std::path::PathBuf::from(p.trim()))
        .filter(|p| !p.as_os_str().is_empty())
}

/// The address of the remote `origin` of the repository at `dir`. It can hold a password,
/// so it must not be shown or stored as it is.
pub fn origin_of(dir: &Path) -> Option<String> {
    let url = git_in(Some(dir), &["remote", "get-url", "origin"]).ok()?;
    let url = url.trim();
    (!url.is_empty()).then(|| url.to_owned())
}

/// The branch checked out in the repository at `dir`, as stored in events.
pub fn branch_name_in(dir: &Path) -> Option<String> {
    branch_scope_in(Some(dir), "git")
        .ok()
        .and_then(|scope| scope.branch_name())
}

/// The branch that others start from in the repository of the current directory, if
/// its remote names one: `trunk` if `origin/HEAD` is `origin/trunk`.
pub fn main_branch() -> Option<String> {
    main_branch_in(&std::env::current_dir().ok()?)
}

/// Every command asks for it, also those that an AI tool waits for. So git runs only
/// if there is no other way.
fn main_branch_in(dir: &Path) -> Option<String> {
    let (_, git) = crate::live::repository_of(dir)?;
    // All worktrees of a repository share its remotes.
    let shared = match std::fs::read_to_string(git.join("commondir")) {
        Ok(folder) => git.join(folder.trim()),
        Err(_) => git,
    };
    if shared.join("reftable").is_dir() {
        // Then git keeps them in a format of its own.
        let args = ["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"];
        let head = git_in(Some(dir), &args).ok()?;
        let branch = head.trim().strip_prefix("refs/remotes/origin/")?;
        return Some(branch.to_owned());
    }
    let remotes = shared.join("refs").join("remotes");
    let named_by = |remote: &str| {
        let head = std::fs::read_to_string(remotes.join(remote).join("HEAD")).ok()?;
        let branch = head.trim().strip_prefix("ref: refs/remotes/")?;
        let branch = branch.strip_prefix(remote)?.strip_prefix('/')?;
        Some(branch.to_owned())
    };
    named_by("origin").or_else(|| {
        // `git clone -o` gives the remote another name.
        let folders = std::fs::read_dir(&remotes).ok()?.flatten();
        let mut names: Vec<_> = folders
            .filter_map(|folder| folder.file_name().into_string().ok())
            .collect();
        names.sort();
        names.iter().find_map(|name| named_by(name))
    })
}

/// The short ID of the commit checked out in the repository at `dir`.
pub fn commit_in(dir: &Path) -> Option<String> {
    let id = git_in(Some(dir), &["rev-parse", "--short", "HEAD"]).ok()?;
    Some(id.trim().to_owned()).filter(|id| !id.is_empty())
}

/// The branch that another one follows, as git knew it at the last fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followed {
    /// Such as `origin/main`.
    pub name: String,
    /// Whether it is on a remote, and not in this repository.
    pub is_remote: bool,
    /// Whether it was deleted.
    pub is_gone: bool,
    /// How many of its commits the other branch does not have.
    pub behind: u64,
    /// How many commits the other branch has that it does not.
    pub ahead: u64,
    /// When git last asked a remote for news, if that is known.
    pub fetched: Option<DateTime<Utc>>,
}

/// The branch that `branch` follows in the repository at `dir`, if it follows
/// one. This asks no remote, so it knows only what was fetched.
pub fn followed_in(dir: &Path, branch: &str) -> Result<Option<Followed>> {
    let git = |args: &[&str]| {
        let mut cmd = git_command();
        // A partial clone would get missing objects from its remote.
        cmd.env("GIT_NO_LAZY_FETCH", "1").current_dir(dir);
        output_of(cmd, args)
    };
    let format = "--format=%(upstream)%00%(upstream:track,nobracket)";
    let state = git(&["for-each-ref", format, &format!("refs/heads/{branch}")])?;
    // A branch without commits is not there yet.
    let (full, state) = state.trim_end().split_once('\0').unwrap_or_default();
    if full.is_empty() {
        return Ok(None);
    }
    // Such as "gone" or "ahead 1, behind 14", or nothing if they are the same.
    let count = |word: &str| {
        let mut parts = state.split(", ");
        parts.find_map(|part| part.strip_prefix(word)?.trim().parse::<u64>().ok())
    };
    let (is_gone, behind, ahead) = (state == "gone", count("behind"), count("ahead"));
    let is_known = is_gone || state.is_empty() || behind.is_some() || ahead.is_some();
    anyhow::ensure!(is_known, "`git for-each-ref` said {state:?}");
    let remote = full.strip_prefix("refs/remotes/");
    let fetched = match remote {
        Some(_) => last_fetch(&dir.join(git(&["rev-parse", "--git-common-dir"])?.trim_end())),
        None => None,
    };
    let local = full.strip_prefix("refs/heads/").unwrap_or(full);
    Ok(Some(Followed {
        name: remote.unwrap_or(local).to_owned(),
        is_remote: remote.is_some(),
        is_gone,
        behind: behind.unwrap_or(0),
        ahead: ahead.unwrap_or(0),
        fetched,
    }))
}

/// When git last fetched into the repository that it keeps in the folder `git`.
fn last_fetch(git: &Path) -> Option<DateTime<Utc>> {
    // Each worktree has its own file, but what was fetched is there for all.
    let worktrees = std::fs::read_dir(git.join("worktrees"));
    let worktrees = worktrees.into_iter().flatten().flatten();
    let folders = worktrees
        .map(|worktree| worktree.path())
        .chain([git.to_owned()]);
    let fetched = folders.filter_map(|folder| {
        let file = std::fs::metadata(folder.join("FETCH_HEAD")).ok()?;
        // Git empties it first, so it stays empty if the remote did not answer.
        (file.len() > 0).then(|| file.modified().ok()).flatten()
    });
    fetched.max().map(DateTime::from)
}

/// The uncommitted changes to `files` (relative to `root`) against `HEAD`,
/// including new files git does not track yet, at most [`MAX_COMMIT_DIFF`]
/// bytes, or `None` if there are none.
pub fn diff_of_files(root: &Path, files: &[String]) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let mut args = vec!["diff", "HEAD"];
    args.extend(PATCH);
    args.push("--");
    args.extend(files.iter().map(String::as_str));
    let mut diff = git_in(Some(root), &args).unwrap_or_default();

    let mut untracked = vec!["ls-files", "--others", "--exclude-standard", "--"];
    untracked.extend(files.iter().map(String::as_str));
    for file in git_in(Some(root), &untracked).unwrap_or_default().lines() {
        if diff.len() >= MAX_COMMIT_DIFF {
            break;
        }
        // `git diff --no-index` exits 1 when the files differ, so read its
        // output directly instead of through `git_in`.
        if let Ok(out) = git_command()
            .args(["diff", "--no-index"])
            .args(PATCH)
            .args(["--", "/dev/null", file])
            .current_dir(root)
            .output()
        {
            diff.push_str(&String::from_utf8_lossy(&out.stdout));
        }
    }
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
    let output = git_command()
        .args(["diff", "HEAD"])
        .args(PATCH)
        .output()
        .context("Failed to run git diff")?;

    if !output.status.success() {
        // Head might not exist yet if completely empty repo
        let init_output = git_command()
            .arg("diff")
            .args(PATCH)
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

pub(crate) fn branch_scope_in(
    dir: Option<&Path>,
    git_program: &str,
) -> std::result::Result<BranchScope, BranchDetectionError> {
    let fail = |msg: String| Err(BranchDetectionError(msg));
    // The folders above a relative path are not in it.
    let start = match dir {
        Some(dir) => std::path::absolute(dir),
        None => std::env::current_dir(),
    };
    let start = match start {
        Ok(dir) => dir,
        Err(e) => return fail(format!("cannot read the current directory: {e}")),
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

/// The scripts earlier versions of traz installed, without their `#!`
/// line. An upgrade removes exactly this text, wherever it is in the hook
/// (older versions appended it to existing hooks), and keeps the rest.
const LEGACY_HOOKS: [(&str, &str); 3] = [
    (
        "post-commit",
        "# traz: auto-capture git commits as engineering events\n\
         traz capture 2>/dev/null || true\n",
    ),
    (
        "post-checkout",
        r#"# traz: auto-capture branch switches as engineering events
prev_ref="$1"
new_ref="$2"
flag="$3"

current_branch=$(git branch --show-current)

# Use jq to safely serialize JSON strings, preventing JSON injection via branch names
if command -v jq >/dev/null 2>&1; then
  metadata=$(jq -n --arg prev "$prev_ref" --arg new "$new_ref" --arg type "$flag" '{prev_ref: $prev, new_ref: $new, checkout_type: $type}')
else
  # Unsafe fallback
  metadata="{\"prev_ref\":\"$prev_ref\",\"new_ref\":\"$new_ref\",\"checkout_type\":\"$flag\"}"
fi

traz add --tool git --event-type branch_switch \
  --title "Switched to $current_branch" \
  --summary "From $prev_ref to $new_ref" \
  --metadata "$metadata" 2>/dev/null || true
"#,
    ),
    (
        "pre-push",
        r#"# traz: auto-capture git pushes as engineering events
current_branch=$(git branch --show-current)
# Strip any credentials embedded in the remote URL (https://user:token@host/...)
# before it is stored in the traz database.
remote_url=$(git remote get-url origin 2>/dev/null | sed -E 's#^([a-zA-Z][a-zA-Z0-9+.-]*://)[^/@]*@#\1#' || echo "unknown")
commits=$(git log "origin/$current_branch..HEAD" --oneline 2>/dev/null | head -10)

traz add --tool git --event-type pre_push \
  --title "Pre-push: $current_branch → ${remote_url:-unknown}" \
  --summary "${commits:-No upstream branch or no new commits.}" 2>/dev/null || true
"#,
    ),
];

/// `existing` without the script an older traz added to hook `name`.
fn without_legacy(existing: &str, name: &str) -> String {
    let Some((_, old)) = LEGACY_HOOKS.iter().find(|(n, _)| *n == name) else {
        return existing.to_string();
    };
    if existing.contains(old) {
        return existing.replacen(old, "", 1);
    }
    // A hook saved with Windows line endings: match it that way, and
    // otherwise leave the file exactly as it is.
    let crlf = old.replace('\n', "\r\n");
    if existing.contains(&crlf) {
        return existing.replacen(&crlf, "", 1);
    }
    existing.to_string()
}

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

/// The lines around the traz part of hook `name`, so it can be found and
/// replaced.
fn markers(name: &str) -> (String, String) {
    (
        format!("# >>> traz {name} >>>"),
        format!("# <<< traz {name} <<<"),
    )
}

/// The name of the program at `path`.
fn program(path: &str) -> &str {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file.trim_end_matches('"').trim_end_matches(".exe")
}

/// The shells that understand traz's part.
const SHELLS: [&str; 13] = [
    "sh", "bash", "rbash", "dash", "ash", "ksh", "lksh", "mksh", "oksh", "pdksh", "rksh", "yash",
    "zsh",
];

/// The name of the program that runs a script with this `#!` line.
fn interpreter(line: &str) -> &str {
    let mut words = line.split_whitespace();
    let path = match words.next().map_or("", program) {
        "nix-shell" => words.skip_while(|word| *word != "-i").nth(1),
        // Its options and variables come first.
        "env" => loop {
            match words.next() {
                Some("-u") => _ = words.next(),
                Some(word) if word.starts_with('-') || word.contains('=') => {}
                word => break word,
            }
        },
        // The path can have spaces, and `busybox sh` runs `sh`.
        _ => (line.split_whitespace())
            .take_while(|word| !word.starts_with('-'))
            .last(),
    };
    program(path.unwrap_or_default())
}

/// Whether hook `text` is a script for one of [`SHELLS`]. Without a `#!` line, git
/// runs it with `sh`.
fn is_for_a_shell(text: &str) -> bool {
    let names_a_shell = |line: &str| {
        // Without a version, as in `bash-5.2` and `ksh93`.
        let name = interpreter(line).split('-').next().unwrap_or_default();
        SHELLS.contains(&name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'))
    };
    // For `nix-shell`, a second line names the program.
    let mut first = text.lines().map_while(|line| line.strip_prefix("#!"));
    !text.starts_with("#!") || first.any(names_a_shell)
}

/// The lines of the script `text` that are not comments.
fn code_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with('#'))
}

/// Whether the script `text` calls traz to record something.
fn calls_traz(text: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || r"_-./\".contains(c);
    let lines = code_lines(text).filter(|line| !line.trim_start().starts_with("//"));
    let words = lines.flat_map(|line| line.split(move |c| !is_part(c)));
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let is_call = |it: &[&str]| program(it[0]) == "traz" && ["capture", "add"].contains(&it[1]);
    words.windows(2).any(is_call)
}

/// A line of a shell script without its comment and what is between quotes.
fn unquoted(line: &str) -> String {
    let mut bare = String::new();
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && quote != Some('\'') {
            // The next one has no meaning.
            chars.next();
            continue;
        }
        match quote {
            Some(end) if c != end => continue,
            Some(_) => quote = None,
            None if c == '#' && (bare.is_empty() || bare.ends_with(char::is_whitespace)) => break,
            None if c == '\'' || c == '"' => quote = Some(c),
            None => {}
        }
        bare.push(c);
    }
    bare
}

/// The words of each command in the shell script `text`, and whether it runs
/// because the one before it failed (`||`). This is a guess, since only a shell can
/// really read a script. Nothing may get lost if it is wrong.
fn commands(text: &str) -> Vec<(bool, Vec<String>)> {
    let before_a_command = ["if", "elif", "then", "else", "while", "until", "do", "!"];
    let mut commands = Vec::new();
    let text: Vec<&str> = code_lines(text).collect();
    let text = text.join("\n").replace("\\\n", " ");
    for line in text.lines().map(unquoted) {
        for (i, part) in line.split("||").enumerate() {
            let mut after_a_failure = i > 0;
            for command in part.split([';', '&', '|', '(', ')', '{', '}']) {
                let words = command.split_whitespace();
                let words = words.skip_while(|word| before_a_command.contains(word));
                let words: Vec<String> = words.map(str::to_owned).collect();
                if !words.is_empty() {
                    commands.push((after_a_failure, words));
                    after_a_failure = false;
                }
            }
        }
    }
    commands
}

/// Whether the first line of the hook `own` tells the shell to stop at an error, or
/// at a variable that is not set.
fn stops_at_an_error(own: &str) -> bool {
    let first = own.lines().next().unwrap_or_default();
    let mut options = first.split_whitespace().skip(1);
    first.starts_with("#!") && options.any(|it| it.starts_with('-') && it.contains(['e', 'u']))
}

/// Whether the commands `above` traz's part in hook `name` seem to skip it at times.
/// In a `pre-push` that is right after a failure, because git does not push then.
/// In the others, git is done whatever the hook says.
fn can_skip_traz(above: &str, name: &str) -> bool {
    let failures_count = name != "pre-push";
    let commands = commands(above);
    let ends = |(after_a_failure, words): &(bool, Vec<String>)| {
        // `NAME=value` can come before the command.
        let words = words.iter().map(String::as_str);
        let mut words = words.skip_while(|word| word.contains('=')).peekable();
        let command = words.next().unwrap_or_default();
        let next = words.peek().copied().unwrap_or_default();
        match command {
            "exit" if failures_count => true,
            "exit" if matches!(next, "" | "$?") => !after_a_failure,
            "exit" => !next.parse::<i64>().is_ok_and(|status| status % 256 != 0),
            // `exec 2>&1` only says where the output goes.
            "exec" => {
                let next = next.trim_start_matches(|c: char| c.is_ascii_digit());
                !next.is_empty() && !next.starts_with(['<', '>'])
            }
            "set" if failures_count => {
                words.any(|it| it == "errexit" || (it.starts_with('-') && it.contains('e')))
            }
            _ => false,
        }
    };
    commands.iter().any(ends)
        || (failures_count && stops_at_an_error(above) && !commands.is_empty())
}

/// Whether anything in the hook `own` hints that it can end before its last line, also
/// in a file that it reads. It is better to be wrong than to miss one.
fn may_end_early(own: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || "_-./".contains(c);
    let mut words = code_lines(own).flat_map(|line| line.split(move |c| !is_part(c)));
    let hints = [
        "exit", "return", "exec", "set", "setopt", "eval", "source", ".",
    ];
    // `${NAME:?}` ends the shell if there is no such variable.
    stops_at_an_error(own) || own.contains(":?") || words.any(|word| hints.contains(&word))
}

/// Whether the commands in `own` seem to replace the commit, or to say which memory it
/// goes to. Then traz has to come after them.
fn matters_to_traz(own: &str) -> bool {
    let hints = ["--amend", "TRAZ_DB", ".env", "direnv"];
    code_lines(own).any(|line| hints.iter().any(|it| line.contains(it)))
}

/// Whether traz's part goes below the commands of hook `name`, which are in `own`.
/// It goes above them if one of them could skip it.
fn goes_last(own: &str, name: &str) -> bool {
    // In a `pre-push`, the commands decide whether git pushes.
    name == "pre-push" || !may_end_early(own) || matters_to_traz(own)
}

/// What is above and below traz's part in the hook `text`. Without one, everything
/// is above it. The error is what to say after the name of the file.
fn around_traz(text: &str, name: &str) -> Result<(String, String)> {
    let own = without_legacy(text, name);
    let (begin, end) = markers(name);
    match (own.find(&begin), own.find(&end)) {
        (Some(b), Some(e)) if e > b => {
            let below = &own[e + end.len()..];
            let line_end = ["\r\n", "\n"].iter().find(|it| below.starts_with(**it));
            let below = &below[line_end.map_or(0, |it| it.len())..];
            Ok((own[..b].to_owned(), below.to_owned()))
        }
        (None, None) => Ok((own, String::new())),
        _ => anyhow::bail!(
            "has an incomplete traz section (one of its `# >>> traz` / \
             `# <<< traz` lines is missing); remove what is left of it and run \
             `traz init` again"
        ),
    }
}

/// The hook `name` with this `text` as `traz init` writes it, with the traz at `bin`
/// (quoted for a shell).
fn with_traz(text: &str, name: &str, bin: &str) -> Result<String> {
    let (above, below) = around_traz(text, name)?;
    let is_at_the_end = below.trim().is_empty();
    if !is_for_a_shell(text) {
        // At the end of a script for another program, it is an error.
        return Ok(if is_at_the_end {
            above
        } else {
            text.to_owned()
        });
    }
    let part = block(name, bin);
    // Older versions added their part to the end. Elsewhere, it stays, unless it is
    // before all commands and has to come after them.
    let is_too_early = name != "pre-push"
        && commands(&above).is_empty()
        && matters_to_traz(&below)
        && !can_skip_traz(&below, name);
    if !is_at_the_end && !is_too_early {
        return Ok(above + &part + &below);
    }
    let mut own = if is_at_the_end { above } else { above + &below };
    if own.trim().is_empty() {
        own = "#!/bin/sh".to_owned();
    }
    if !own.ends_with('\n') {
        own.push('\n');
    }
    if goes_last(&own, name) {
        return Ok(own + &part);
    }
    let first = own.split_inclusive('\n');
    let first = first.take_while(|line| line.starts_with("#!"));
    let (first, rest) = own.split_at(first.map(str::len).sum());
    Ok(format!("{first}{part}{rest}"))
}

/// Whether a git hook runs traz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookState {
    On,
    /// `traz init` installs it.
    Missing,
    /// It has a part of traz that is not what `traz init` would write today.
    OutOfDate,
    /// It is not a shell script, and does not run traz. Only the user can
    /// change that.
    LeftAlone,
    /// It seems that it can end before it gets to traz's part, which cannot go above
    /// that. Only the user can change it.
    Skipped,
}

/// The state of hook `name` with this `text`, if git runs it. A part that is out of
/// date can work, but nobody knows: older versions put it where not every hook gets
/// to, and the commands may have changed since.
pub(crate) fn state_of(text: &str, name: &str) -> HookState {
    let begin = markers(name).0;
    let has_part = text.contains(&begin);
    // Not in a string of several lines, as far as traz can tell.
    let is_open = |above: &str, quote: &str| above.matches(quote).count() % 2 == 1;
    let is_on_its_own = (text.split_once(&format!("\n{begin}")))
        .is_some_and(|(above, _)| !["'''", "\"\"\"", "`"].iter().any(|it| is_open(above, it)));
    let bin = text
        .split_once(&begin)
        .and_then(|(_, part)| part.split_once("\nTRAZ="))
        .and_then(|(_, line)| line.split_once("; [ -x "));
    let bin = bin.map_or("", |(bin, _)| bin);
    let is_as_today = with_traz(text, name, bin).is_ok_and(|today| today == text);
    if is_for_a_shell(text) && !has_part && without_legacy(text, name) == text {
        HookState::Missing
    } else if !is_as_today {
        HookState::OutOfDate
    } else if !is_for_a_shell(text) && (is_on_its_own || (!has_part && !calls_traz(text))) {
        HookState::LeftAlone
    } else if is_for_a_shell(text)
        && around_traz(text, name).is_ok_and(|(above, _)| can_skip_traz(&above, name))
    {
        HookState::Skipped
    } else {
        HookState::On
    }
}

/// Whether hook `name` with this `text` runs traz, as far as one can see. Without
/// markers, it can be one that the user or the first version of traz wrote.
pub(crate) fn runs_traz(text: &str, name: &str) -> bool {
    if text.contains(&markers(name).0) {
        state_of(text, name) == HookState::On
    } else {
        calls_traz(text)
    }
}

/// The traz part of hook `name`, between markers so it can be found and
/// replaced. It runs `traz_bin` (falling back to `traz` on the PATH, for
/// when the binary moves), logs failures to `.git/traz-hooks.log`, and
/// never fails the git command.
pub fn hook_block(name: &str, traz_bin: &Path) -> String {
    block(name, &shell_quote(traz_bin))
}

/// [`hook_block`] with a path that is quoted for a shell.
fn block(name: &str, bin: &str) -> String {
    let action = match name {
        "post-commit" => "run capture",
        // After a pull or merge: record the commits it brought in (for
        // example PRs merged on GitHub), in the background so a large pull
        // is not held up. Commits already recorded are skipped.
        "post-merge" => {
            "if old=$(git rev-parse -q --verify ORIG_HEAD) && new=$(git rev-parse -q --verify HEAD); then\n  \
             ( run capture --range \"$old..$new\" ) </dev/null >/dev/null 2>&1 &\n\
             fi"
        }
        // Only branch switches ($3 = 1), not file checkouts: to another
        // commit, or to another branch on the same commit (`checkout -b`).
        "post-checkout" => {
            "if [ \"$3\" = 1 ] && { [ \"$1\" != \"$2\" ] || \
             [ \"$(git rev-parse --abbrev-ref @{-1} 2>/dev/null)\" != \"$(git branch --show-current)\" ]; }; then\n  \
             branch=$(git branch --show-current)\n  \
             run add --tool git --event-type branch_switch \\\n    \
             --title \"Switched to ${branch:-a detached HEAD}\" \\\n    \
             --summary \"From $1 to $2\"\nfi"
        }
        "pre-push" => {
            "branch=$(git branch --show-current)\n\
             # Strip credentials embedded in the remote URL (https://user:token@host/...).\n\
             remote=$(printf '%s' \"$2\" | sed -E 's#^([a-zA-Z][a-zA-Z0-9+.-]*://)[^/]*@#\\1#')\n\
             commits=$(git log \"$1/$branch..HEAD\" --oneline 2>/dev/null | head -10)\n\
             # A push the hook's own checks rejected is not recorded.\n\
             [ \"$__traz_rc\" = 0 ] && run add --tool git --event-type pre_push \\\n  \
             --title \"Pushed $branch to ${remote:-$1}\" \\\n  \
             --summary \"${commits:-No new commits, or no upstream branch.}\""
        }
        other => panic!("traz does not install a {other} hook"),
    };
    let (begin, end) = markers(name);
    // In a shell of its own, so nothing in it changes or ends the rest of the hook.
    format!(
        "{begin}\n\
         # traz records this in your engineering timeline. Failures are logged\n\
         # to .git/traz-hooks.log and never stop git; the hook's own exit\n\
         # status is kept. If you change a hook, run `traz init` again.\n\
         __traz_rc=$?\n\
         (\n\
         TRAZ={bin}; [ -x \"$TRAZ\" ] || TRAZ=traz\n\
         run() {{\n  \
           if ! out=$(\"$TRAZ\" \"$@\" 2>&1 >/dev/null); then\n    \
             printf '%s {name}: %s\\n' \"$(date '+%Y-%m-%d %H:%M:%S')\" \"$out\" \\\n      \
               >>\"$(git rev-parse --git-dir)/traz-hooks.log\"\n  \
           fi\n\
         }}\n\
         {action}\n\
         ) || true\n\
         (exit $__traz_rc)\n\
         {end}\n"
    )
}

/// Whether git tracks `file` (relative to `project_dir`), so that everybody
/// who works on the project has it.
pub(crate) fn is_tracked(project_dir: &Path, file: &str) -> bool {
    git_in(
        Some(project_dir),
        &["ls-files", "--error-unmatch", "--", file],
    )
    .is_ok()
}

/// Whether git leaves `file` (relative to `project_dir`) out of commits.
pub(crate) fn is_ignored(project_dir: &Path, file: &str) -> bool {
    git_in(Some(project_dir), &["check-ignore", "-q", file]).is_ok()
}

/// Keep `file` (relative to `project_dir`), which holds this computer's paths,
/// out of commits. Uses the repository's private `.git/info/exclude`, so
/// nothing shared changes. Best effort: without git there is nothing to
/// commit.
pub(crate) fn keep_out_of_git(project_dir: &Path, file: &str, why: &str) {
    let git = |args: &[&str]| git_in(Some(project_dir), args);
    if is_ignored(project_dir, file) {
        return;
    }
    let Ok(exclude) = git(&["rev-parse", "--git-path", "info/exclude"]) else {
        return;
    };
    // Relative to the folder that git ran in, unless it is absolute.
    let exclude = project_dir.join(exclude.trim());
    let Ok(mut text) = read_existing(&exclude) else {
        return;
    };
    // Tracked files are never "ignored", so check the file itself too.
    if text.lines().any(|l| l.trim() == file) {
        return;
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("# {why}\n{file}\n"));
    let _ = write_atomic(&exclude, &text);
}

/// Read `path`, treating only a missing file as empty. Any other failure
/// (no permission, not UTF-8) is an error, so a file traz cannot read is
/// never replaced.
pub(crate) fn read_existing(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(anyhow::anyhow!(
            "could not read {} ({e}), so traz left it unchanged",
            path.display()
        )),
    }
}

/// Write `content` to `path` through a temporary file and a rename, so an
/// interrupted write never leaves a half-written file.
pub(crate) fn write_atomic(path: &Path, content: &str) -> Result<()> {
    // Write through a link (dotfile managers link configs into place)
    // rather than replacing the link with a plain file.
    let resolved;
    let path = if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        resolved = std::fs::canonicalize(path)
            .map_err(|e| anyhow::anyhow!("could not follow the link {}: {e}", path.display()))?;
        resolved.as_path()
    } else {
        path
    };
    let permissions = std::fs::metadata(path).ok().map(|m| m.permissions());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(
        ".{}.traz-tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
    ));
    std::fs::write(&tmp, content)
        // Keep the file's permissions (a config holding tokens may be
        // readable only by its owner).
        .and_then(|_| permissions.map_or(Ok(()), |p| std::fs::set_permissions(&tmp, p)))
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            anyhow::anyhow!("could not write {}: {e}", path.display())
        })
}

/// Write traz's part, which runs `traz_bin`, into hook file `hook_path`, or
/// create the hook. What an older traz added is removed, and everything else is
/// kept.
fn write_hook(hook_path: &Path, name: &str, traz_bin: &Path) -> Result<()> {
    if std::fs::symlink_metadata(hook_path).is_ok_and(|m| m.file_type().is_symlink()) {
        anyhow::bail!(
            "{} is a link to another file, so traz left it unchanged",
            hook_path.display()
        );
    }
    let existing = read_existing(hook_path)?;
    let content = with_traz(&existing, name, &shell_quote(traz_bin))
        .map_err(|e| anyhow::anyhow!("{} {e}", hook_path.display()))?;
    if content != existing {
        write_atomic(hook_path, &content)?;
    }
    let advice = if content.contains(&markers(name).0) {
        "If it does not run traz's part as text, remove that part, which is an error there"
    } else {
        "`traz setup git` shows what to run in it"
    };
    anyhow::ensure!(
        state_of(&content, name) != HookState::LeftAlone,
        "{} is not a shell script, so traz leaves it alone. {advice}",
        hook_path.display()
    );
    #[cfg(unix)]
    if !git_runs(hook_path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(hook_path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Whether git runs the hook at `path`. On Unix it ignores one that is not
/// executable, for example after a copy that lost the permissions.
pub(crate) fn git_runs(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.exists()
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
    write_hook(&path, name, traz_bin)?;
    Ok(path)
}

/// The `core.hooksPath` setting of the repository at `repo_path`, if set.
pub fn custom_hooks_path(repo_path: &Path) -> Option<String> {
    git_in(Some(repo_path), &["config", "--get", "core.hooksPath"])
        .ok()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
}

/// What [`install_hooks`] did.
#[derive(Debug)]
pub struct InstalledHooks {
    /// The hooks that run traz now.
    pub paths: Vec<std::path::PathBuf>,
    /// Why the others do not.
    pub problems: Vec<String>,
}

/// Install every hook in [`HOOK_NAMES`] that can be.
///
/// Refuses when `core.hooksPath` is set: the hooks then live in a shared,
/// global or committed folder (or one a hook manager such as husky owns),
/// where traz's machine-specific block does not belong.
pub fn install_hooks(repo_path: &Path, traz_bin: &Path) -> Result<InstalledHooks> {
    hooks_dir(repo_path)?;
    if let Some(custom) = custom_hooks_path(repo_path) {
        anyhow::bail!(
            "git is set to use the hooks in `{custom}` (core.hooksPath), which may be shared \
             with other repositories or people, so traz did not change them. To record \
             commits, add `\"{}\" capture` to its post-commit hook",
            traz_bin.display()
        );
    }
    let mut installed = InstalledHooks {
        paths: Vec::new(),
        problems: Vec::new(),
    };
    for name in HOOK_NAMES {
        match install_hook(repo_path, name, traz_bin) {
            Ok(path) if state_of(&read_existing(&path)?, name) == HookState::Skipped => {
                installed.problems.push(format!(
                    "{} can end (`exit`, `exec`, `set -e`) before it gets to traz's part. Then \
                     nothing is recorded. An `exit 0` at the end of a hook can go",
                    path.display()
                ));
            }
            Ok(path) => installed.paths.push(path),
            Err(e) => installed.problems.push(format!("{e:#}")),
        }
    }
    Ok(installed)
}

/// The state of each of [`HOOK_NAMES`] in the repository at `repo_path`.
pub fn installed_hooks(repo_path: &Path) -> Result<Vec<(&'static str, HookState)>> {
    let dir = hooks_dir(repo_path)?;
    Ok(HOOK_NAMES
        .iter()
        .map(|name| {
            let path = dir.join(name);
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let state = match state_of(&text, name) {
                HookState::On if !git_runs(&path) => HookState::Missing,
                state => state,
            };
            (*name, state)
        })
        .collect())
}

/// When a hook has failed, and the rest of the line, which starts with its name, from a line
/// of the log such as "2026-12-23 09:41:00 post-commit: what went wrong". `None` for the
/// other lines of an error.
pub(crate) fn failure(line: &str) -> Option<(NaiveDateTime, &str)> {
    let (time, what) = line.split_at_checked(19)?;
    let time = NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S").ok()?;
    Some((time, what.strip_prefix(' ')?))
}

/// The first line of the last error in the log of the hooks, if any hook has failed.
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
    let log = std::fs::read(dir.join("traz-hooks.log")).ok()?;
    let log = String::from_utf8_lossy(&log);
    let mut lines = log.lines().rev();
    lines
        .find(|line| failure(line).is_some())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::write_script;
    use std::fs;
    use std::process::Command;

    #[test]
    fn the_last_error_of_a_hook_has_its_time() {
        let dir = repo();
        assert_eq!(last_hook_error(&dir.0), None);
        let log = "2026-12-20 08:00:00 pre-push: Error: an older one\n\
                   2026-12-26 10:00:00 post-commit: Error: Failed to run database migrations\n\n\
                   Caused by:\n    SQLite failure: `database is locked`\n\n\
                   Another program is writing to the memory.\n";
        fs::write(dir.0.join(".git").join("traz-hooks.log"), log).unwrap();
        assert_eq!(
            last_hook_error(&dir.0).as_deref(),
            Some("2026-12-26 10:00:00 post-commit: Error: Failed to run database migrations")
        );
    }

    /// With `log.showSignature`, git says first what it thinks of a signature.
    #[test]
    fn a_signed_commit_is_recorded_like_any_other() {
        let dir = repo();
        commit(&dir.0, "a.txt", "a\n", "add a file");
        let raw = run_git(&dir.0, &["cat-file", "commit", "HEAD"]);
        let signature = "gpgsig -----BEGIN SSH SIGNATURE-----\n eA==\n -----END SSH SIGNATURE-----";
        let (head, message) = raw.split_once("\n\n").unwrap();
        let signed = format!("{head}\n{signature}\n\n{message}\n");
        fs::write(dir.0.join("signed"), signed).unwrap();
        let args = ["hash-object", "-t", "commit", "-w", "signed"];
        let hash = run_git(&dir.0, &args);
        run_git(&dir.0, &["config", "log.showSignature", "true"]);
        let plain = run_git(&dir.0, &["log", "-1", "--format=%H", &hash]);
        assert_ne!(plain, hash, "git says something about the signature");

        let event = capture_commit_in(Some(&dir.0), &hash).unwrap();
        assert_eq!(event.title, format!("{} — add a file", &hash[..7]));
        assert_eq!(event.files, Some(vec!["a.txt".to_string()]));
        assert!(
            event
                .diff
                .unwrap()
                .starts_with("diff --git a/a.txt b/a.txt")
        );
    }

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
            hook_block("post-merge", bin)
                .contains(r#"( run capture --range "$old..$new" ) </dev/null >/dev/null 2>&1 &"#),
            "a pull records the commits it brings in, in the background"
        );
        assert!(
            hook_block("pre-push", bin).contains(r#"[ "$__traz_rc" = 0 ] && run add"#),
            "a push the user's checks rejected is not recorded"
        );
        for name in HOOK_NAMES {
            let block = hook_block(name, bin);
            assert!(
                block.contains("__traz_rc=$?\n") && block.contains("(exit $__traz_rc)\n"),
                "{block}"
            );
        }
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

    /// The tests run in the folder of a crate, below the one with `.git`.
    #[test]
    fn a_relative_path_is_in_the_same_repository() {
        let here = branch_scope_in(Some(Path::new(".")), "git");
        assert_eq!(here, branch_scope_in(None, "git"));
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
        let installed = install_hooks(&dir.0, bin).unwrap();
        assert_eq!(installed.paths.len(), HOOK_NAMES.len());
        assert!(installed.problems.is_empty());
        assert_eq!(states(&dir), [HookState::On; 4]);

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
    fn upgrading_an_old_hook_keeps_the_users_own_commands() {
        let dir = repo();
        let bin = Path::new("/usr/local/bin/traz");
        let hooks = dir.0.join(".git/hooks");
        // What older traz versions left: the user's hook, then traz's
        // script appended without its `#!` line.
        let old_tail = LEGACY_HOOKS
            .iter()
            .find(|(n, _)| *n == "pre-push")
            .unwrap()
            .1;
        fs::write(
            hooks.join("pre-push"),
            format!("#!/bin/sh\necho 'running user tests'\nnpm test\n{old_tail}"),
        )
        .unwrap();
        fs::write(
            hooks.join("post-commit"),
            "#!/bin/sh\n./scripts/notify-slack.sh\n# traz: auto-capture git commits as engineering events\ntraz capture 2>/dev/null || true\n",
        )
        .unwrap();
        install_hooks(&dir.0, bin).unwrap();

        let pre_push = fs::read_to_string(hooks.join("pre-push")).unwrap();
        assert!(
            pre_push.starts_with(
                "#!/bin/sh\necho 'running user tests'\nnpm test\n# >>> traz pre-push >>>"
            ),
            "{pre_push}"
        );
        assert!(
            !pre_push.contains("auto-capture git pushes"),
            "old script removed: {pre_push}"
        );
        let post_commit = fs::read_to_string(hooks.join("post-commit")).unwrap();
        assert!(
            post_commit.contains("./scripts/notify-slack.sh\n"),
            "{post_commit}"
        );
        assert!(
            !post_commit.contains("traz capture 2>/dev/null"),
            "{post_commit}"
        );

        // Windows line endings: the old script is still found, and the
        // user's lines keep their endings.
        let old = LEGACY_HOOKS
            .iter()
            .find(|(n, _)| *n == "post-commit")
            .unwrap()
            .1;
        let crlf = format!("#!/bin/sh\r\necho mine\r\n{}", old.replace('\n', "\r\n"));
        fs::write(hooks.join("post-commit"), &crlf).unwrap();
        install_hook(&dir.0, "post-commit", bin).unwrap();
        let upgraded = fs::read_to_string(hooks.join("post-commit")).unwrap();
        assert!(
            upgraded.starts_with("#!/bin/sh\r\necho mine\r\n# >>> traz post-commit >>>"),
            "{upgraded:?}"
        );
        assert!(!upgraded.contains("2>/dev/null || true"));
    }

    #[test]
    fn the_remote_names_the_main_branch() {
        let dir = repo();
        assert_eq!(main_branch_in(&dir.0), None, "no remote");
        run_git(&dir.0, &["checkout", "-q", "-b", "release/next"]);
        commit(&dir.0, "a.txt", "one\n", "first");

        let from = dir.0.to_str().unwrap();
        for (name, options) in [
            ("usual", &[][..]),
            ("named", &["-o", "company"][..]),
            ("table", &["--ref-format=reftable"][..]),
        ] {
            let clones = TempDir::new("clones");
            let args = [&["clone", "-q"][..], options, &[from, name]].concat();
            let cloned = Command::new("git")
                .args(&args)
                .current_dir(&clones.0)
                .output();
            let cloned = cloned.unwrap().status.success();
            // An older git has only one format.
            assert!(cloned || name == "table", "{name}");
            if !cloned {
                continue;
            }
            let clone = clones.0.join(name);
            run_git(&clone, &["checkout", "-q", "-b", "feature"]);
            let main = Some("release/next".to_owned());
            assert_eq!(main_branch_in(&clone), main, "{name}");
            std::fs::create_dir_all(clone.join("src")).unwrap();
            assert_eq!(main_branch_in(&clone.join("src")), main, "{name}");
            run_git(&clone, &["worktree", "add", "-q", "../tree", "-b", "more"]);
            assert_eq!(main_branch_in(&clones.0.join("tree")), main, "{name}");
        }
    }

    /// A repository with a commit and a remote. Its hooks, for `shell`, note that they
    /// ran, with the first word of their input, and then do `end`. traz's part is in
    /// them, with a traz that only notes how it was called.
    fn repo_with_hooks(shell: &str, end: &str) -> TempDir {
        let dir = repo();
        commit(&dir.0, "a.txt", "one\n", "first");
        // Git does not track what is in here.
        let inside = dir.0.join(".git");
        run_git(&inside, &["init", "-q", "--bare", "remote.git"]);
        run_git(&dir.0, &["remote", "add", "origin", ".git/remote.git"]);
        for name in HOOK_NAMES {
            let hook =
                format!("#!{shell}\nread -r input _\necho my {name} $input >>.git/noted\n{end}\n");
            fs::write(inside.join("hooks").join(name), hook).unwrap();
        }
        let traz = inside.join("traz");
        // The fifth word is the type of an event.
        write_script(&traz, "#!/bin/sh\necho traz $1 $5 >>.git/noted\n");
        install_hooks(&dir.0, &traz).unwrap();
        dir
    }

    /// The states of the hooks in `dir`, in the order of [`HOOK_NAMES`].
    fn states(dir: &TempDir) -> Vec<HookState> {
        let hooks = installed_hooks(&dir.0).unwrap();
        hooks.into_iter().map(|(_, state)| state).collect()
    }

    /// What the hooks of [`repo_with_hooks`] noted, as soon as it is `count` lines: that of
    /// a merge runs traz in the background.
    fn noted(dir: &TempDir, count: usize) -> Vec<String> {
        let start = std::time::Instant::now();
        loop {
            let text = fs::read_to_string(dir.0.join(".git/noted")).unwrap_or_default();
            if text.lines().count() >= count || start.elapsed().as_secs() >= 20 {
                return text.lines().map(str::to_owned).collect();
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }

    #[test]
    fn a_hook_that_ends_early_still_runs_traz() {
        let shells = ["/bin/sh", "/bin/bash", "/bin/zsh"];
        // On Windows, only git knows where they are.
        let is_there = |shell: &&&str| **shell == "/bin/sh" || Path::new(**shell).exists();
        for shell in shells.iter().filter(is_there) {
            // Whether traz comes first where it can, and what becomes of a push.
            for (end, is_first, push) in [
                ("", false, HookState::On),
                ("trap 'cd /' EXIT; set -e", true, HookState::On),
                ("exit 0", true, HookState::Skipped),
                ("exec true", true, HookState::Skipped),
                ("if :; then exit; fi", true, HookState::Skipped),
            ] {
                let dir = repo_with_hooks(shell, end);
                run_git(&dir.0, &["checkout", "-q", "-b", "other"]);
                commit(&dir.0, "a.txt", "two\n", "second");
                run_git(&dir.0, &["push", "-q", "origin", "other"]);
                run_git(&dir.0, &["checkout", "-q", "main"]);
                run_git(&dir.0, &["merge", "-q", "other"]);

                let on = HookState::On;
                assert_eq!(states(&dir), [on, on, on, push], "{end:?}");
                let both = |mine: &'static str, traz: &'static str| {
                    if is_first { [traz, mine] } else { [mine, traz] }
                };
                let switch = both("my post-checkout", "traz add branch_switch");
                let mut expected = switch.to_vec();
                expected.extend(both("my post-commit", "traz capture"));
                expected.push("my pre-push refs/heads/other");
                expected.extend((push == on).then_some("traz add pre_push"));
                expected.extend(switch);
                expected.extend(["my post-merge", "traz capture"]);

                let mut noted = noted(&dir, expected.len());
                // These two run at the same time.
                let merge = noted.len().saturating_sub(2);
                noted[merge..].sort();
                assert_eq!(noted, expected, "{shell}: {end:?}");
            }
        }
    }

    #[test]
    fn a_failing_hook_still_fails_after_traz_is_added() {
        // Also by the status of the last command.
        for end in [
            "false",
            "exit 3",
            "exec false",
            "set -e; false; true",
            "trap : EXIT; false",
        ] {
            let dir = repo_with_hooks("/bin/sh", end);
            let push = Command::new("git")
                .args(["push", "-q", "origin", "main"])
                .current_dir(&dir.0)
                .output()
                .unwrap();
            assert!(
                !push.status.success(),
                "{end:?}: the user's check must still block the push"
            );
            assert_eq!(noted(&dir, 1), ["my pre-push refs/heads/main"], "{end:?}");
            let refs = run_git(&dir.0.join(".git/remote.git"), &["branch", "--list"]);
            assert_eq!(refs, "", "{end:?}: nothing was pushed");
        }
    }

    /// Older versions put their part last in every hook.
    #[test]
    fn traz_moves_to_where_no_command_can_skip_it() {
        let dir = repo();
        let bin = Path::new("/usr/local/bin/traz");
        let sh = "#!/bin/sh\n";
        let nix = "#!/usr/bin/env nix-shell\n#!nix-shell -i bash -p jq\n";
        let (on, skipped) = (HookState::On, HookState::Skipped);
        for (name, first, own, is_last, after) in [
            ("post-merge", nix, "\nexec make\n", false, on),
            ("post-commit", "", "exit\n", false, on),
            (
                "post-checkout",
                "#!/bin/bash -e\n",
                "TRAZ_DB=x\n",
                true,
                skipped,
            ),
            ("post-checkout", "#!/bin/bash -e\n", "make\n", false, on),
            ("post-checkout", "#!/bin/bash -u\n", "make\n", false, on),
            (
                "post-commit",
                sh,
                "export TRAZ_DB=x\nexit 0\n",
                true,
                skipped,
            ),
            (
                "post-commit",
                sh,
                "git commit \\\n  --amend\nexit 1\n",
                true,
                skipped,
            ),
            (
                "post-commit",
                sh,
                "set -u -e\nexport \"TRAZ_DB=x\"\nmake\n",
                true,
                skipped,
            ),
            (
                "post-commit",
                sh,
                ". ./.env\nmake || exit 1\n",
                true,
                skipped,
            ),
            ("post-commit", sh, "set -a; . ./.env\nmake\n", true, on),
            (
                "post-commit",
                sh,
                "eval \"$(direnv export bash)\"\n",
                true,
                on,
            ),
            ("post-commit", sh, ": \"${X:?not set}\"\nmake\n", false, on),
            ("post-commit", sh, ". \"$X/.env\"\nexit 0\n", true, skipped),
            (
                "post-commit",
                sh,
                "x=\"$(git commit --amend)\"\nexit\n",
                true,
                skipped,
            ),
            (
                "post-commit",
                sh,
                "[ -n \"$CI\" ] || return\nmake\n",
                false,
                on,
            ),
            ("post-commit", sh, "make\nexit 1\n", false, on),
            (
                "post-commit",
                sh,
                "awk '\n{ print }\n' x; exit 0\n",
                false,
                on,
            ),
            ("post-commit", sh, "echo it\\'s done; exit\n", false, on),
            ("post-commit", sh, "A=1 exec make\n", false, on),
            ("post-commit", sh, "set -x -e\nmake\n", false, on),
            ("post-commit", sh, ". ./lib.sh\nmake\n", false, on),
            ("post-commit", sh, "# not for --amend\nexit 0\n", false, on),
            ("post-merge", sh, "make && exit\n", false, on),
            ("post-merge", sh, "# exit\nmake exits\n", true, on),
            ("pre-push", sh, "make || exit 1\n", true, on),
            ("pre-push", sh, "make || exit\nmake x\n", true, on),
            ("pre-push", sh, "bundle exec make\n", true, on),
            ("pre-push", sh, "trap 'rm x; exit' INT\nmake\n", true, on),
            ("pre-push", sh, "exec 2>&1\nset -eu\nmake\n", true, on),
            ("pre-push", sh, "exec &>log\nmake || exit -1\n", true, on),
            ("pre-push", sh, "# make \\\nexit 0\n", true, skipped),
            ("pre-push", sh, "make; exit $?\n", true, skipped),
            ("pre-push", sh, "A=1 B='x y' exec make\n", true, skipped),
            ("pre-push", sh, "echo it\\'s done; exit 0\n", true, skipped),
            ("pre-push", sh, "make || { echo x; exit; }\n", true, skipped),
            ("pre-push", sh, "if x; then exec make; fi\n", true, skipped),
        ] {
            let state = || {
                let hooks = installed_hooks(&dir.0).unwrap();
                hooks.iter().find(|(it, _)| *it == name).unwrap().1
            };
            let hook = dir.0.join(".git/hooks").join(name);
            let old = format!("# >>> traz {name} >>>\nTRAZ=x; [ -x x ]\n# <<< traz {name} <<<\n");
            fs::write(&hook, format!("{first}{}\n{old}", own.trim_end())).unwrap();
            assert_eq!(state(), HookState::OutOfDate, "{name}: {own}");

            let part = hook_block(name, bin);
            let own = own.trim_end();
            let expected = if is_last {
                format!("{first}{own}\n{part}")
            } else {
                format!("{first}{part}{own}\n")
            };
            for _ in 0..2 {
                install_hook(&dir.0, name, bin).unwrap();
                assert_eq!(fs::read_to_string(&hook).unwrap(), expected);
                assert_eq!(state(), after, "{name}: {own}");
            }
        }
        let installed = install_hooks(&dir.0, bin).unwrap();
        assert_eq!(installed.paths.len(), 3);
        let [problem] = &*installed.problems else {
            panic!("{:?}", installed.problems);
        };
        assert!(problem.contains("pre-push can end (`exit`"), "{problem}");
    }

    /// To move it could leave an `if` without a command, which is an error.
    #[test]
    fn a_part_that_somebody_moved_stays_there() {
        let dir = repo();
        let bin = Path::new("/usr/local/bin/traz");
        for (name, above, below) in [
            ("pre-push", "#!/bin/sh\nmake || exit 1\n", "exit 0\n"),
            ("pre-push", "#!/bin/sh\nif x; then\n", "fi\n"),
            ("post-commit", "#!/bin/sh\nif x; then\n", "exit\nfi\n"),
            ("post-commit", "#!/bin/sh\n", "make\n"),
            ("post-commit", "#!/bin/sh\n", "TRAZ_DB=x\nexit\n"),
            ("pre-push", "#!/bin/sh\n", "make\n"),
        ] {
            let hook = dir.0.join(".git/hooks").join(name);
            let old = hook_block(name, Path::new("/old/traz"));
            fs::write(&hook, format!("{above}{old}{below}")).unwrap();
            let part = hook_block(name, bin);
            for _ in 0..2 {
                install_hook(&dir.0, name, bin).unwrap();
                let text = fs::read_to_string(&hook).unwrap();
                assert_eq!(text, format!("{above}{part}{below}"));
                assert_eq!(state_of(&text, name), HookState::On, "{text}");
            }
        }

        // But the commit that this hook replaces is not for the memory.
        let (name, own) = ("post-commit", "git commit --amend\n");
        let hook = dir.0.join(".git/hooks").join(name);
        let part = hook_block(name, bin);
        fs::write(&hook, format!("#!/bin/sh\n{part}{own}")).unwrap();
        install_hook(&dir.0, name, bin).unwrap();
        let text = fs::read_to_string(&hook).unwrap();
        assert_eq!(text, format!("#!/bin/sh\n{own}{part}"));
    }

    #[test]
    fn a_shell_is_known_by_the_first_line() {
        for first in [
            "",
            "make",
            "#!/bin/sh",
            "#! /usr/local/bin/bash-5.2 -e",
            "#!/bin/sh ",
            "#!/bin/sh\t-e",
            "#!/bin/bash  -e",
            "#!/usr/bin/env  bash ",
            "#!/bin/sh\r\nmake\r\n",
            "#!/bin/ksh93",
            "#!/bin/lksh",
            "#!/bin/bash-static",
            "#!/bin/busybox sh",
            "#!/usr/bin/env -S -i PATH=/usr/bin:/bin sh",
            "#!/usr/bin/env -u NAME bash",
            "#!/usr/bin/env nix-shell\n#!nix-shell -i bash -p jq",
            r"#!C:/Program\ Files/Git/usr/bin/sh.exe",
            r#"#!"C:\Program Files\Git\bin\bash.exe""#,
        ] {
            assert!(is_for_a_shell(first), "{first}");
        }
        for first in [
            "#!/usr/bin/env python3",
            "#!/usr/bin/env -S node --no-warnings",
            "#!/usr/bin/env nix-shell\n#!nix-shell -i python3",
            "#!/opt/bash/bin/perl",
            "#!/usr/bin/fish",
            "#!/usr/bin/env tclsh",
            "#!/usr/bin/env nix-shell\n#!nix-shell -i python3 -p python3 bash",
            "#!/usr/bin/env -S uv run --with sh",
            "#!/usr/bin/env -S python3 -m hooks.push",
            "#!/usr/bin/env -S node --require ./push",
            "#!/usr/bin/pwsh",
        ] {
            assert!(!is_for_a_shell(first), "{first}");
        }
    }

    #[test]
    fn a_call_of_traz_is_more_than_its_name() {
        for text in [
            "/opt/traz capture",
            "C:\\traz.exe capture --commit HEAD",
            "execFile('traz',\n  ['add', '--tool', 'x'])",
        ] {
            assert!(calls_traz(text), "{text}");
        }
        for text in [
            "cd ~/traz",
            "// traz capture",
            "# traz capture",
            "my-traz add",
        ] {
            assert!(!calls_traz(text), "{text}");
        }
    }

    #[test]
    fn a_hook_in_another_language_is_left_alone() {
        let dir = repo();
        let bin = Path::new("/usr/local/bin/traz");
        let hook = dir.0.join(".git/hooks/pre-push");
        let (on, old, left_alone) = (HookState::On, HookState::OutOfDate, HookState::LeftAlone);
        let own = "#!/usr/bin/env python3\n# not traz capture\nprint('/home/me/traz')\n";
        // Older versions added their part, which is an error in there.
        let part = hook_block("pre-push", bin);
        let first_version = LEGACY_HOOKS.iter().find(|(name, _)| *name == "pre-push");
        let first_version = first_version.unwrap().1;
        for (added, state) in [("", left_alone), (&*part, old), (first_version, old)] {
            fs::write(&hook, format!("{own}{added}")).unwrap();
            assert_eq!(states(&dir)[3], state);
            let installed = install_hooks(&dir.0, bin).unwrap();
            assert_eq!(installed.paths.len(), 3);
            let [problem] = &*installed.problems else {
                panic!("{:?}", installed.problems);
            };
            assert!(
                problem.contains("pre-push is not a shell script"),
                "{problem}"
            );
            assert_eq!(fs::read_to_string(&hook).unwrap(), own);
            assert_eq!(states(&dir), [on, on, on, left_alone]);
        }

        // Somebody makes it run traz, also with the part that `traz setup git` shows.
        for by_hand in [
            "run(['/opt/traz', 'capture'])",
            &*format!("run('''{part}''')"),
            &*format!("run(['sh', '-c', '''\n{part}''', *sys.argv])"),
        ] {
            let text = format!("{own}{by_hand}\n");
            fs::write(&hook, &text).unwrap();
            let installed = install_hooks(&dir.0, bin).unwrap();
            assert!(installed.problems.is_empty(), "{:?}", installed.problems);
            assert_eq!(fs::read_to_string(&hook).unwrap(), text);
            assert_eq!(states(&dir), [on, on, on, on]);
        }

        // An older version added this one, and somebody wrote below it.
        let text = format!("{own}{part}print()\n");
        fs::write(&hook, &text).unwrap();
        let installed = install_hooks(&dir.0, bin).unwrap();
        assert!(installed.problems[0].contains("remove that part"));
        assert_eq!(fs::read_to_string(&hook).unwrap(), text);
        assert_eq!(states(&dir), [on, on, on, left_alone]);
    }

    #[cfg(unix)]
    #[test]
    fn rewriting_a_file_keeps_its_permissions_and_links() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("atomic");
        let real = dir.0.join("real.json");
        fs::write(&real, "{}").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.0.join("link.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        write_atomic(&link, "{\"a\":1}").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "still a link"
        );
        assert_eq!(fs::read_to_string(&real).unwrap(), "{\"a\":1}");
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn shared_hook_folders_and_broken_sections_are_not_touched() {
        let dir = repo();
        let bin = Path::new("/usr/local/bin/traz");
        run_git(&dir.0, &["config", "core.hooksPath", ".githooks"]);
        let err = install_hooks(&dir.0, bin).unwrap_err().to_string();
        assert!(err.contains("core.hooksPath"), "{err}");
        assert!(!dir.0.join(".githooks").exists(), "nothing written");
        run_git(&dir.0, &["config", "--unset", "core.hooksPath"]);

        let hook = dir.0.join(".git/hooks/post-commit");
        let broken = "#!/bin/sh\n# >>> traz post-commit >>>\nrun capture\necho mine\n";
        fs::write(&hook, broken).unwrap();
        let err = install_hook(&dir.0, "post-commit", bin)
            .unwrap_err()
            .to_string();
        assert!(err.contains("incomplete traz section"), "{err}");
        assert_eq!(fs::read_to_string(&hook).unwrap(), broken, "left as it was");
    }

    /// Git writes them as `"caf\303\251.txt"` unless told otherwise.
    #[test]
    fn file_names_in_any_language_are_recorded_as_they_are() {
        let dir = repo();
        commit(&dir.0, "café.txt", "one\n", "first");
        let event = capture_commit_in(Some(&dir.0), "HEAD").unwrap();
        assert_eq!(event.files.as_deref(), Some(&["café.txt".to_string()][..]));
        assert!(event.diff.unwrap().contains("+++ b/café.txt"));

        // A changed file, and a new one that git does not know yet.
        fs::write(dir.0.join("café.txt"), "two\n").unwrap();
        fs::write(dir.0.join("日本語.txt"), "three\n").unwrap();
        let files = ["café.txt", "日本語.txt"].map(String::from);
        let diff = diff_of_files(&dir.0, &files).unwrap();
        assert!(
            diff.contains("+++ b/café.txt") && diff.contains("+two"),
            "{diff}"
        );
        assert!(
            diff.contains("+++ b/日本語.txt") && diff.contains("+three"),
            "{diff}"
        );
    }

    /// A patch has to name its files the same way for everybody: secrets files
    /// are left out by their name.
    #[test]
    fn settings_of_git_do_not_change_a_patch() {
        for setting in ["diff.noprefix", "diff.mnemonicPrefix", "diff.external"] {
            let dir = repo();
            run_git(&dir.0, &["config", setting, "true"]);
            fs::create_dir(dir.0.join("c")).unwrap();
            fs::write(dir.0.join(".env"), "SESSION=abcdef\n").unwrap();
            commit(&dir.0, "c/main.c", "one\n", "first");
            fs::write(dir.0.join("c/main.c"), "two\n").unwrap();
            fs::write(dir.0.join("c/new.c"), "three\n").unwrap();
            let files = ["c/main.c", "c/new.c"].map(String::from);
            let turn = diff_of_files(&dir.0, &files).unwrap();
            let mut commit = capture_commit_in(Some(&dir.0), "HEAD").unwrap();
            traz_core::redact::sanitize_event(&mut commit);
            let commit = commit.diff.unwrap();
            let paths = |patch: &str| {
                let files = traz_core::diff::split(patch);
                files.iter().map(|f| f.to_string()).collect::<Vec<_>>()
            };
            assert_eq!(paths(&turn), ["c/main.c +1 -1", "c/new.c +1 -0"], "{turn}");
            assert_eq!(paths(&commit)[1], "c/main.c +1 -0", "{setting}: {commit}");
            for patch in [&turn, &commit] {
                let line = "diff --git a/c/main.c b/c/main.c\n";
                assert!(patch.contains(line), "{setting}: {patch}");
            }
            assert!(!commit.contains("abcdef"), "{setting}: {commit}");
        }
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
        // The base, the commit on main and the merge.
        assert_eq!(newest_commits(&dir.0, 10), 3);
        assert_eq!(newest_commits(&dir.0, 2), 2);
        assert_eq!(newest_commits(&repo().0, 10), 0);
        let ordered = commits_in_range_in(Some(&dir.0), &format!("{base}..topic")).unwrap();
        assert_eq!(ordered, vec![t1, t2]);
        // A merge commit captured on its own shows its first-parent diff.
        let merge = capture_commit_in(Some(&dir.0), "HEAD").unwrap();
        assert_eq!(merge.files.as_deref(), Some(&["t.txt".to_string()][..]));
    }
}
