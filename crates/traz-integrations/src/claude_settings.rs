//! Claude Code hook configuration: the hooks that let traz record what
//! Claude Code does, give it the project's history at the start of a
//! session, and show what it is doing right now.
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

/// The hooks that only say what Claude Code is doing (see [`crate::live`]), and
/// the version that brought each. Claude Code before 2.1.101 ignores the whole
/// file if it does not know one of them.
///
/// There is one for a task that the user stops, but only since 2.1.335, and
/// versions a little older ask about it at every start. The chat tells it too, and
/// so does the file that `crate::live` reads.
const LIVE_HOOKS: [(&str, [u32; 3]); 3] = [
    ("Notification", [0, 0, 0]),
    ("SessionEnd", [1, 0, 85]),
    ("StopFailure", [2, 1, 78]),
];

/// Without a version, traz takes it for one that knows what most have known for a
/// long time.
const USUAL_VERSION: [u32; 3] = [2, 0, 0];

/// The version in what `claude --version` prints, such as `2.1.357 (Claude Code)`.
pub(crate) fn version_in(text: &str) -> Option<[u32; 3]> {
    let mut numbers = text.split_whitespace().next()?.split('.');
    let mut number = || {
        let part = numbers.next()?;
        let end = part.find(|c: char| !c.is_ascii_digit());
        part[..end.unwrap_or(part.len())].parse().ok()
    };
    Some([number()?, number()?, number()?])
}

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

/// Drop traz's handlers from the groups of an event, and any group left empty by
/// that.
fn drop_ours(groups: &mut Vec<Value>) {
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
}

/// Which hooks [`install_claude_hooks`] adds to those that record the work. The
/// ones that are there already stay, unless this version does not know them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    No,
    /// Those that this version of Claude Code knows, if it is known.
    For(Option<[u32; 3]>),
}

impl Live {
    /// The events that say what Claude Code is doing. `traz hook claude` calls
    /// them the same.
    fn events(self) -> impl Iterator<Item = &'static str> {
        let version = match self {
            Live::No => None,
            Live::For(version) => Some(version.unwrap_or(USUAL_VERSION)),
        };
        let known = LIVE_HOOKS
            .iter()
            .filter(move |(_, since)| Some(*since) <= version);
        known.map(|(event, _)| *event)
    }
}

/// Add traz's hooks to `project_dir/.claude/settings.local.json`, keeping
/// every other setting and hook. Running it again replaces traz's hooks
/// (for example after traz moved) instead of adding copies. Returns the
/// settings file's path.
///
/// Refuses to touch a settings file that is not valid JSON.
pub fn install_claude_hooks(project_dir: &Path, traz_bin: &Path, live: Live) -> Result<PathBuf> {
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

    let has_ours = |event: &str| {
        let groups = hooks.get(event).and_then(Value::as_array);
        groups.into_iter().flatten().any(|group| {
            let mut handlers = group["hooks"].as_array().into_iter().flatten();
            handlers.any(is_traz_handler)
        })
    };
    let is_known = |event: &&str| live.events().any(|known| known == *event);
    let all = LIVE_HOOKS.iter().map(|(event, _)| *event);
    let (kept, too_new): (Vec<_>, Vec<_>) = all
        .filter(|event| is_known(event) || has_ours(event))
        .partition(|event| is_known(event) || !matches!(live, Live::For(Some(_))));
    for event in too_new {
        if let Some(groups) = hooks.get_mut(event).and_then(Value::as_array_mut) {
            drop_ours(groups);
            if groups.is_empty() {
                hooks.remove(event);
            }
        }
    }
    // The other notifications say that it waits for the next prompt.
    let questions = crate::live::QUESTIONS.join("|");
    let live = kept.into_iter().map(|event| {
        let matcher = (event == "Notification").then_some(questions.as_str());
        (event, matcher, event, crate::live_hooks::TIMEOUT)
    });
    for (event, matcher, traz_event, timeout) in HOOKS.into_iter().chain(live) {
        let groups = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("hooks.{event} in {} is not a list", path.display()))?;
        drop_ours(groups);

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
    crate::git::keep_out_of_git(
        project_dir,
        ".claude/settings.local.json",
        "traz: machine-specific Claude Code settings",
    );
    Ok(path)
}

/// Which of the hooks that record Claude Code's work are configured for
/// `project_dir`.
pub fn installed_claude_hooks(project_dir: &Path) -> Vec<(&'static str, bool)> {
    installed(project_dir, HOOKS.iter().map(|hook| (hook.0, hook.2)))
}

/// Which of the hooks that say what Claude Code is doing are configured for
/// `project_dir`: those that `live` adds.
pub fn installed_live_hooks(project_dir: &Path, live: Live) -> Vec<(&'static str, bool)> {
    installed(project_dir, live.events().map(|event| (event, event)))
}

/// Which of `hooks` are configured for `project_dir`: the event of Claude Code,
/// and what traz calls it.
fn installed(
    project_dir: &Path,
    hooks: impl Iterator<Item = (&'static str, &'static str)>,
) -> Vec<(&'static str, bool)> {
    let settings: Value = std::fs::read_to_string(settings_path(project_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    hooks
        .map(|(event, traz_event)| {
            let wanted = format!(" hook claude {traz_event}");
            let on = settings["hooks"][event].as_array().is_some_and(|groups| {
                groups.iter().any(|g| {
                    g["hooks"].as_array().is_some_and(|hs| {
                        hs.iter()
                            .any(|h| h["command"].as_str().is_some_and(|c| c.ends_with(&wanted)))
                    })
                })
            });
            (event, on)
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

    /// The hooks in the settings of `dir`.
    fn hooks_in(dir: &Dir) -> Value {
        let text = std::fs::read_to_string(settings_path(&dir.0)).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["hooks"].clone()
    }

    #[test]
    fn claude_code_gets_the_live_hooks_that_its_version_knows() {
        for (live, events) in [
            (Live::No, vec![]),
            (Live::For(Some([1, 0, 84])), vec!["Notification"]),
            (Live::For(None), vec!["Notification", "SessionEnd"]),
            (
                Live::For(Some([2, 1, 77])),
                vec!["Notification", "SessionEnd"],
            ),
            (
                Live::For(Some([2, 1, 357])),
                vec!["Notification", "SessionEnd", "StopFailure"],
            ),
        ] {
            let d = dir();
            install_claude_hooks(&d.0, Path::new("/opt/traz"), live).unwrap();
            let hooks = hooks_in(&d);
            assert_eq!(hooks.as_object().unwrap().len(), HOOKS.len() + events.len());
            for event in &events {
                let group = &hooks[event][0];
                let handler = json!([{
                    "type": "command",
                    "command": format!("\"/opt/traz\" hook claude {event}"),
                    "timeout": 10,
                }]);
                assert_eq!(group["hooks"], handler, "{live:?}");
            }
            let all_on: Vec<_> = events.into_iter().map(|event| (event, true)).collect();
            assert_eq!(installed_live_hooks(&d.0, live), all_on, "{live:?}");
            assert!(installed_claude_hooks(&d.0).iter().all(|(_, on)| *on));
        }
    }

    #[test]
    fn live_hooks_stay_and_follow_traz_when_the_version_is_not_known() {
        let d = dir();
        let newest = Live::For(Some([2, 1, 357]));
        install_claude_hooks(&d.0, Path::new("/opt/traz"), newest).unwrap();
        let hooks = hooks_in(&d);
        assert_eq!(
            hooks["Notification"][0]["matcher"],
            "permission_prompt|elicitation_dialog|elicitation_url_dialog|agent_needs_input"
        );
        assert!(hooks["SessionEnd"][0].get("matcher").is_none());

        for live in [Live::For(None), Live::No] {
            install_claude_hooks(&d.0, Path::new("/new/traz"), live).unwrap();
            let moved = serde_json::to_string(&hooks)
                .unwrap()
                .replace("/opt/traz", "/new/traz");
            assert_eq!(hooks_in(&d).to_string(), moved);
        }
    }

    #[test]
    fn an_older_version_gets_rid_of_the_live_hooks_that_it_does_not_know() {
        let d = dir();
        install_claude_hooks(&d.0, Path::new("traz"), Live::For(Some([2, 1, 357]))).unwrap();
        let text = std::fs::read_to_string(settings_path(&d.0)).unwrap();
        let mut settings: Value = serde_json::from_str(&text).unwrap();
        let own = json!({ "hooks": [{ "type": "command", "command": "say bye" }] });
        let ends = settings["hooks"]["SessionEnd"].as_array_mut().unwrap();
        ends.push(own.clone());
        std::fs::write(settings_path(&d.0), settings.to_string()).unwrap();

        // One of them is the user's own, and stays.
        install_claude_hooks(&d.0, Path::new("traz"), Live::For(Some([1, 0, 84]))).unwrap();
        let hooks = hooks_in(&d);
        assert_eq!(hooks["SessionEnd"], json!([own]));
        assert_eq!(hooks.get("StopFailure"), None);
        assert!(hooks["Notification"][0]["hooks"].is_array());
        assert!(installed_claude_hooks(&d.0).iter().all(|(_, on)| *on));
    }

    #[test]
    fn a_version_is_read_from_what_claude_prints() {
        for (text, version) in [
            ("2.1.357 (Claude Code)\n", Some([2, 1, 357])),
            ("2.2.0-beta.1 (Claude Code)", Some([2, 2, 0])),
            ("10.0.1", Some([10, 0, 1])),
            ("2.1", None),
            ("error: no login", None),
            ("", None),
        ] {
            assert_eq!(version_in(text), version, "{text}");
        }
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
        install_claude_hooks(&d.0, bin, Live::No).unwrap();
        // Even when the file is tracked (so git never reports it ignored),
        // running again does not add the line again.
        git(&["add", "-f", ".claude/settings.local.json"]);
        install_claude_hooks(&d.0, bin, Live::No).unwrap();
        install_claude_hooks(&d.0, bin, Live::No).unwrap();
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

        install_claude_hooks(&d.0, Path::new(r"C:\tools\traz.exe"), Live::No).unwrap();
        install_claude_hooks(&d.0, Path::new("/new/place/traz"), Live::No).unwrap();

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
        let err = install_claude_hooks(&d.0, Path::new("traz"), Live::No).unwrap_err();
        assert!(format!("{err:#}").contains("nothing was changed"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
        assert!(installed_claude_hooks(&d.0).iter().all(|(_, on)| !*on));
    }
}
