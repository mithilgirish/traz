use anyhow::{Context, Result};
use std::path::Path;
use std::process::Command;
use traz_core::Event;

/// Capture the latest git commit from the current working directory
/// and return it as a traz `Event`.
///
/// Extracts the commit subject, body, author, branch, and list of modified files.
pub fn capture_latest_commit() -> Result<Event> {
    let log_output = Command::new("git")
        .args(["log", "-1", "--pretty=format:%h|||%s|||%b|||%an"])
        .output()
        .context("Failed to execute `git log`. Is this a git repository?")?;

    if !log_output.status.success() {
        let stderr = String::from_utf8_lossy(&log_output.stderr);
        anyhow::bail!("git log failed: {}", stderr.trim());
    }

    let log_str = String::from_utf8_lossy(&log_output.stdout);
    let parts: Vec<&str> = log_str.splitn(4, "|||").collect();

    let hash = parts.first().unwrap_or(&"").trim();
    let subject = parts.get(1).unwrap_or(&"").trim().to_string();
    let body = parts
        .get(2)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let author = parts.get(3).map(|s| s.trim()).unwrap_or("unknown");

    let title = if hash.is_empty() {
        subject
    } else {
        format!("{} — {}", hash, subject)
    };

    // Get current branch
    let branch = get_current_branch().unwrap_or_else(|_| "unknown".to_string());

    // Build summary from body + author + branch
    let summary = match body {
        Some(b) => Some(format!("{}\n\nauthor: {}\nbranch: {}", b, author, branch)),
        None => Some(format!("author: {}\nbranch: {}", author, branch)),
    };

    // Get modified files
    let diff_output = Command::new("git")
        .args(["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"])
        .output()
        .context("Failed to execute `git diff-tree`")?;

    let files_str = String::from_utf8_lossy(&diff_output.stdout);
    let files: Vec<String> = files_str
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let files_opt = if files.is_empty() { None } else { Some(files) };

    // Get actual diff patch content
    let patch_output = Command::new("git")
        .args(["show", "--pretty=format:", "-U3", "HEAD"])
        .output()
        .ok();
    let diff_patch = patch_output
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let mut event = Event::new(
        "git".to_string(),
        "commit".to_string(),
        title,
        summary,
        files_opt,
        None,
    )
    .with_branch(Some(branch.clone()))
    .with_metadata(serde_json::json!({
        "commit_hash": hash,
        "branch": branch,
        "author": author,
    }));

    if let Some(patch) = diff_patch {
        event = event.with_diff(patch);
    }

    Ok(event)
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

/// Generate a post-commit hook script that auto-captures commits.
pub fn generate_post_commit_hook() -> String {
    r#"#!/bin/sh
# traz: auto-capture git commits as engineering events
traz capture 2>/dev/null || true
"#
    .to_string()
}

/// Generate a post-checkout hook script that auto-captures branch switches.
pub fn generate_post_checkout_hook() -> String {
    r#"#!/bin/sh
# traz: auto-capture branch switches as engineering events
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
"#
    .to_string()
}

/// Generate a pre-push hook script that auto-captures push events.
pub fn generate_pre_push_hook() -> String {
    r#"#!/bin/sh
# traz: auto-capture git pushes as engineering events
current_branch=$(git branch --show-current)
# Strip any credentials embedded in the remote URL (https://user:token@host/...)
# before it is stored in the traz database.
remote_url=$(git remote get-url origin 2>/dev/null | sed -E 's#^([a-zA-Z][a-zA-Z0-9+.-]*://)[^/@]*@#\1#' || echo "unknown")
commits=$(git log "origin/$current_branch..HEAD" --oneline 2>/dev/null | head -10)

traz add --tool git --event-type pre_push \
  --title "Pre-push: $current_branch → ${remote_url:-unknown}" \
  --summary "${commits:-No upstream branch or no new commits.}" 2>/dev/null || true
"#
    .to_string()
}

/// Helper function to safely write or append a git hook, ensuring it's executable.
fn write_or_append_hook(hook_path: &Path, content: &str, marker: &str) -> Result<()> {
    if hook_path.exists() {
        let existing = std::fs::read_to_string(hook_path)?;
        if existing.contains(marker) {
            return Ok(()); // Already installed
        }

        let mut new_content = existing;
        if !new_content.ends_with('\n') {
            new_content.push('\n');
        }

        // Remove the shebang if appending to an existing hook
        let lines: Vec<&str> = content.lines().collect();
        let content_to_append = if lines.first().map(|l| l.starts_with("#!")).unwrap_or(false) {
            lines[1..].join("\n")
        } else {
            content.to_string()
        };

        new_content.push_str(&content_to_append);
        if !new_content.ends_with('\n') {
            new_content.push('\n');
        }
        std::fs::write(hook_path, new_content)?;
    } else {
        if let Some(parent) = hook_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(hook_path, content)?;
    }

    // Make executable on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(hook_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(hook_path, perms)?;
    }

    Ok(())
}

/// Install the post-commit hook in the current git repo.
pub fn install_post_commit_hook(repo_path: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(repo_path)
        .output()
        .context("Failed to run `git rev-parse --git-dir`")?;
    if !output.status.success() {
        anyhow::bail!("Not a git repository: {}", repo_path.display());
    }

    let git_dir_raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let git_dir = Path::new(&git_dir_raw);
    let git_dir = if git_dir.is_absolute() {
        git_dir.to_path_buf()
    } else {
        repo_path.join(git_dir)
    };

    let hook_path = git_dir.join("hooks").join("post-commit");
    write_or_append_hook(&hook_path, &generate_post_commit_hook(), "traz capture")
}

/// Install the post-checkout hook in the current git repo.
pub fn install_post_checkout_hook(repo_path: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(repo_path)
        .output()
        .context("Failed to run `git rev-parse --git-dir`")?;
    if !output.status.success() {
        anyhow::bail!("Not a git repository: {}", repo_path.display());
    }

    let git_dir_raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let git_dir = Path::new(&git_dir_raw);
    let git_dir = if git_dir.is_absolute() {
        git_dir.to_path_buf()
    } else {
        repo_path.join(git_dir)
    };

    let hook_path = git_dir.join("hooks").join("post-checkout");
    write_or_append_hook(
        &hook_path,
        &generate_post_checkout_hook(),
        "traz add --tool git --event-type branch_switch",
    )
}

/// Install the pre-push hook in the current git repo.
pub fn install_pre_push_hook(repo_path: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(repo_path)
        .output()
        .context("Failed to run `git rev-parse --git-dir`")?;
    if !output.status.success() {
        anyhow::bail!("Not a git repository: {}", repo_path.display());
    }

    let git_dir_raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let git_dir = Path::new(&git_dir_raw);
    let git_dir = if git_dir.is_absolute() {
        git_dir.to_path_buf()
    } else {
        repo_path.join(git_dir)
    };

    let hook_path = git_dir.join("hooks").join("pre-push");
    write_or_append_hook(
        &hook_path,
        &generate_pre_push_hook(),
        "traz add --tool git --event-type pre_push",
    )
}

/// Install all three hooks in the current git repo.
pub fn install_hooks(repo_path: &Path) -> Result<()> {
    install_post_commit_hook(repo_path)?;
    install_post_checkout_hook(repo_path)?;
    install_pre_push_hook(repo_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    #[test]
    fn test_generate_hook_scripts() {
        let post_commit = generate_post_commit_hook();
        assert!(post_commit.contains("#!/bin/sh"));
        assert!(post_commit.contains("traz capture"));

        let post_checkout = generate_post_checkout_hook();
        assert!(post_checkout.contains("#!/bin/sh"));
        assert!(post_checkout.contains("traz add --tool git --event-type branch_switch"));

        let pre_push = generate_pre_push_hook();
        assert!(pre_push.contains("#!/bin/sh"));
        assert!(pre_push.contains("traz add --tool git --event-type pre_push"));
        // Credentials embedded in remote URLs must be stripped before logging.
        assert!(pre_push.contains("sed -E"));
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
        let temp_dir =
            std::env::temp_dir().join(format!("traz_nogit_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        let res = install_post_commit_hook(&temp_dir);
        assert!(res.is_err());
        assert!(!temp_dir.join("hooks").exists());
        fs::remove_dir_all(&temp_dir).unwrap();
    }

    #[test]
    fn test_hook_installation_in_temp_git_repo() {
        // Create unique temp directory
        let rand_id = uuid::Uuid::new_v4().to_string();
        let temp_dir = std::env::temp_dir().join(format!("traz_git_test_{}", rand_id));
        fs::create_dir_all(&temp_dir).unwrap();

        // Initialize git repository
        let init_status = Command::new("git")
            .arg("init")
            .current_dir(&temp_dir)
            .status()
            .unwrap();
        assert!(init_status.success());

        // Install hooks
        let res = install_hooks(&temp_dir);
        assert!(res.is_ok());

        let hooks_dir = temp_dir.join(".git").join("hooks");
        let post_commit_path = hooks_dir.join("post-commit");
        let post_checkout_path = hooks_dir.join("post-checkout");
        let pre_push_path = hooks_dir.join("pre-push");

        assert!(post_commit_path.exists());
        assert!(post_checkout_path.exists());
        assert!(pre_push_path.exists());

        // Verify content
        let post_commit_content = fs::read_to_string(&post_commit_path).unwrap();
        assert!(post_commit_content.contains("traz capture"));

        // Test idempotency: installing again shouldn't duplicate or fail
        let res_double = install_hooks(&temp_dir);
        assert!(res_double.is_ok());

        // Verify the file content didn't duplicate the hook body
        let post_commit_content_2 = fs::read_to_string(&post_commit_path).unwrap();
        assert_eq!(post_commit_content, post_commit_content_2);

        // Test appending: if a hook already exists with other commands, we should append
        fs::remove_file(&post_commit_path).unwrap();
        fs::write(&post_commit_path, "#!/bin/sh\necho 'hello'\n").unwrap();

        let res_append = install_post_commit_hook(&temp_dir);
        assert!(res_append.is_ok());

        let appended_content = fs::read_to_string(&post_commit_path).unwrap();
        assert!(appended_content.contains("echo 'hello'"));
        assert!(appended_content.contains("traz capture"));

        // Clean up
        fs::remove_dir_all(&temp_dir).unwrap();
    }
}
