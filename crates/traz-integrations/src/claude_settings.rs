//! Claude Code hook configuration: the hooks that let traz record what
//! Claude Code does and give it the project's history at the start of a
//! session.
//!
//! They are written to the project's `.claude/settings.local.json`, which
//! Claude Code reads for that project only and which is not meant to be
//! committed: the hook commands contain this machine's path to traz.

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// The hooks traz installs: Claude Code event, tool matcher, the
/// `traz hook claude <event>` it runs, and its timeout in seconds.
const HOOKS: [(&str, Option<&str>, &str, u64); 4] = [
    // Give Claude the project's recent history when a session starts.
    (
        "SessionStart",
        Some("startup|resume|clear|compact"),
        "context",
        15,
    ),
    // Note the prompt (the turn's title) and add related history to it.
    ("UserPromptSubmit", None, "session-init", 20),
    // Note each file Claude edits.
    (
        "PostToolUse",
        Some("Write|Edit|MultiEdit|NotebookEdit"),
        "file-edit",
        10,
    ),
    // At the end of the turn, record one event for it.
    ("Stop", None, "summarize", 30),
];

/// The settings file the hooks are written to.
pub fn settings_path(project_dir: &Path) -> PathBuf {
    project_dir.join(".claude").join("settings.local.json")
}

/// The command for `traz hook claude <event>`, with `traz_bin` quoted for
/// the shell Claude Code runs hooks in (forward slashes on Windows).
fn command(traz_bin: &Path, event: &str) -> String {
    let bin = traz_bin.display().to_string().replace('\\', "/");
    format!("\"{bin}\" hook claude {event}")
}

/// Whether a hook handler is one traz installed.
fn is_traz_handler(handler: &Value) -> bool {
    handler
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| c.contains(" hook claude "))
}

/// Add traz's hooks to `project_dir/.claude/settings.local.json`, keeping
/// every other setting and hook. Running it again replaces traz's hooks
/// (for example after traz moved) instead of adding copies. Returns the
/// settings file's path.
///
/// Refuses to touch a settings file that is not valid JSON.
pub fn install_claude_hooks(project_dir: &Path, traz_bin: &Path) -> Result<PathBuf> {
    let path = settings_path(project_dir);
    let text = crate::git::read_existing(&path)?;
    let mut settings: Value = if text.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&text).with_context(|| {
            format!(
                "{} is not valid JSON; fix it, then run this again (nothing was changed)",
                path.display()
            )
        })?
    };
    let root = settings
        .as_object_mut()
        .with_context(|| format!("{} does not hold a JSON object", path.display()))?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("\"hooks\" in {} is not an object", path.display()))?;

    for (event, matcher, traz_event, timeout) in HOOKS {
        let groups = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("hooks.{event} in {} is not a list", path.display()))?;
        // Drop traz's earlier handlers, and any group left empty by that.
        for group in groups.iter_mut() {
            if let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                handlers.retain(|h| !is_traz_handler(h));
            }
        }
        groups.retain(|g| {
            g.get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|h| !h.is_empty())
        });

        let mut group = Map::new();
        if let Some(matcher) = matcher {
            group.insert("matcher".into(), json!(matcher));
        }
        group.insert(
            "hooks".into(),
            json!([{
                "type": "command",
                "command": command(traz_bin, traz_event),
                "timeout": timeout,
            }]),
        );
        groups.push(Value::Object(group));
    }

    let new_text = serde_json::to_string_pretty(&settings)? + "\n";
    if new_text != text {
        crate::git::write_atomic(&path, &new_text)?;
    }
    exclude_from_git(project_dir);
    Ok(path)
}

/// Keep `.claude/settings.local.json` out of commits: it holds this
/// machine's paths. Uses the repository's private `.git/info/exclude`, so
/// no tracked file changes. Does nothing outside a repository or when the
/// file is already ignored.
fn exclude_from_git(project_dir: &Path) {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(project_dir)
            .output()
            .ok()
    };
    let ignored = git(&["check-ignore", "-q", ".claude/settings.local.json"])
        .is_some_and(|o| o.status.success());
    if ignored {
        return;
    }
    let Some(out) =
        git(&["rev-parse", "--git-path", "info/exclude"]).filter(|o| o.status.success())
    else {
        return;
    };
    let exclude = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let exclude = if exclude.is_absolute() {
        exclude
    } else {
        project_dir.join(exclude)
    };
    let Ok(mut text) = crate::git::read_existing(&exclude) else {
        return;
    };
    // Tracked files are never "ignored", so check the file itself too.
    if text
        .lines()
        .any(|l| l.trim() == ".claude/settings.local.json")
    {
        return;
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# traz: machine-specific Claude Code settings\n.claude/settings.local.json\n");
    let _ = crate::git::write_atomic(&exclude, &text);
}

/// Which of traz's Claude Code hooks are configured for `project_dir`.
pub fn installed_claude_hooks(project_dir: &Path) -> Vec<(&'static str, bool)> {
    let settings: Value = std::fs::read_to_string(settings_path(project_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    HOOKS
        .iter()
        .map(|(event, _, traz_event, _)| {
            let wanted = format!(" hook claude {traz_event}");
            let on = settings["hooks"][event].as_array().is_some_and(|groups| {
                groups.iter().any(|g| {
                    g["hooks"].as_array().is_some_and(|hs| {
                        hs.iter()
                            .any(|h| h["command"].as_str().is_some_and(|c| c.ends_with(&wanted)))
                    })
                })
            });
            (*event, on)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir() -> Dir {
        let d = std::env::temp_dir().join(format!("traz_claude_settings_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    #[test]
    fn the_settings_file_is_kept_out_of_git_once() {
        let d = dir();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&d.0)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        let bin = Path::new("/opt/traz");
        install_claude_hooks(&d.0, bin).unwrap();
        // Even when the file is tracked (so git never reports it ignored),
        // running again does not add the line again.
        git(&["add", "-f", ".claude/settings.local.json"]);
        install_claude_hooks(&d.0, bin).unwrap();
        install_claude_hooks(&d.0, bin).unwrap();
        let exclude = std::fs::read_to_string(d.0.join(".git/info/exclude")).unwrap();
        assert_eq!(
            exclude.matches(".claude/settings.local.json").count(),
            1,
            "{exclude}"
        );
    }

    #[test]
    fn hooks_are_added_once_and_other_settings_kept() {
        let d = dir();
        let path = settings_path(&d.0);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"permissions":{"allow":["Bash(ls)"]},
                "hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"lint.sh"}]}]}}"#,
        )
        .unwrap();

        install_claude_hooks(&d.0, Path::new(r"C:\tools\traz.exe")).unwrap();
        install_claude_hooks(&d.0, Path::new("/new/place/traz")).unwrap();

        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            v["permissions"]["allow"][0], "Bash(ls)",
            "other settings kept"
        );
        let post = v["hooks"]["PostToolUse"].as_array().unwrap();
        assert_eq!(
            post.len(),
            2,
            "the user's hook and traz's, no duplicate: {post:?}"
        );
        assert_eq!(post[0]["hooks"][0]["command"], "lint.sh");
        assert_eq!(post[1]["matcher"], "Write|Edit|MultiEdit|NotebookEdit");
        assert_eq!(
            post[1]["hooks"][0]["command"], "\"/new/place/traz\" hook claude file-edit",
            "the newest path replaces the old one"
        );
        assert!(v["hooks"]["Stop"][0].get("matcher").is_none());
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert!(installed_claude_hooks(&d.0).iter().all(|(_, on)| *on));
    }

    #[test]
    fn windows_paths_use_forward_slashes() {
        assert_eq!(
            command(Path::new(r"F:\rust\cargo\bin\traz.exe"), "summarize"),
            "\"F:/rust/cargo/bin/traz.exe\" hook claude summarize"
        );
    }

    #[test]
    fn an_invalid_settings_file_is_left_alone() {
        let d = dir();
        let path = settings_path(&d.0);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        let err = install_claude_hooks(&d.0, Path::new("traz")).unwrap_err();
        assert!(format!("{err:#}").contains("nothing was changed"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
        assert!(installed_claude_hooks(&d.0).iter().all(|(_, on)| !*on));
    }
}
