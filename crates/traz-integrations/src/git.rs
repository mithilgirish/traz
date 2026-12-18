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

/// Prefix of the branch scope used for a detached HEAD.
pub const DETACHED_PREFIX: &str = "detached@";

/// Number of hex digits of the commit in a detached-HEAD scope. Fixed, so the
/// scope does not change when git's automatic abbreviation grows.
const DETACHED_SHA_LEN: usize = 12;

/// The branch scope events are stored under in the current directory, or
/// `None` outside a git repository.
///
/// - On a branch, including one with no commits yet: the branch name.
/// - On a detached HEAD: `detached@<first 12 hex digits of the commit>`, so
///   separate detached checkouts don't share one scope. It changes when a
///   commit is made while detached.
/// - Outside a repository, or if git is missing or fails: `None`.
pub fn get_current_branch_normalized() -> Option<String> {
    current_branch_in(None)
}

/// Get the name of the current git branch, as [`get_current_branch_normalized`]
/// describes it. Fails outside a git repository.
pub fn get_current_branch() -> Result<String> {
    get_current_branch_normalized().context("Not on a git branch (not a git repository?)")
}

fn current_branch_in(dir: Option<&Path>) -> Option<String> {
    let git = |args: &[&str]| {
        let mut cmd = Command::new("git");
        cmd.args(args);
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        cmd.output().ok()
    };
    let stdout = |output: &std::process::Output| {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!text.is_empty()).then_some(text)
    };

    // `symbolic-ref` names the branch even before its first commit, where
    // `rev-parse --abbrev-ref HEAD` prints "HEAD" and fails. With `--quiet`
    // it exits 1 for a detached HEAD and 128 outside a repository.
    let symbolic = git(&["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    if symbolic.status.success() {
        return stdout(&symbolic);
    }
    if symbolic.status.code() != Some(1) {
        return None;
    }

    let short_sha = format!("--short={DETACHED_SHA_LEN}");
    let commit = git(&["rev-parse", "--verify", "--quiet", &short_sha, "HEAD"])?;
    if !commit.status.success() {
        return None;
    }
    stdout(&commit).map(|sha| format!("{DETACHED_PREFIX}{sha}"))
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

    #[test]
    fn branch_outside_a_repository_is_none() {
        let dir = TempDir::new("branch_norepo");
        // The temp dir must not itself be inside a repository for this test.
        let inside = Command::new("git")
            .args(["rev-parse", "--is-inside-work-tree"])
            .current_dir(&dir.0)
            .output()
            .unwrap();
        if inside.status.success() {
            eprintln!("skipping: the temp dir is inside a git work tree");
            return;
        }
        assert_eq!(current_branch_in(Some(&dir.0)), None);
    }

    #[test]
    fn branch_without_commits_is_the_branch_name() {
        let dir = TempDir::new("branch_unborn");
        git(&dir.0, &["init", "-q"]);
        git(&dir.0, &["checkout", "-q", "-b", "feat/unborn"]);
        assert_eq!(
            current_branch_in(Some(&dir.0)).as_deref(),
            Some("feat/unborn")
        );
    }

    #[test]
    fn branch_on_a_branch_and_detached() {
        let dir = TempDir::new("branch_detached");
        git(&dir.0, &["init", "-q"]);
        git(&dir.0, &["checkout", "-q", "-b", "feat/x"]);
        git(&dir.0, &["commit", "-q", "--allow-empty", "-m", "first"]);
        assert_eq!(current_branch_in(Some(&dir.0)).as_deref(), Some("feat/x"));

        let sha = git(&dir.0, &["rev-parse", "HEAD"]);
        git(&dir.0, &["checkout", "-q", "--detach"]);
        let detached = current_branch_in(Some(&dir.0)).unwrap();
        assert_eq!(detached, format!("detached@{}", &sha[..12]));

        // Another commit while detached is a different scope; it is never the
        // literal "HEAD" that every detached checkout used to share.
        git(&dir.0, &["commit", "-q", "--allow-empty", "-m", "second"]);
        let moved = current_branch_in(Some(&dir.0)).unwrap();
        assert!(moved.starts_with(DETACHED_PREFIX));
        assert_ne!(moved, detached);
        assert_ne!(moved, "HEAD");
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
