//! The hooks with which the coding agents tell traz what they are doing (see
//! [`crate::live`]): where each tool wants them, and what they look like there.
//!
//! They are for every project, as the MCP server is. The hooks of others in the
//! same file stay, and a second run changes nothing. Claude Code's are in
//! [`crate::claude_settings`], next to the ones that record its work.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::claude_settings::{Live, installed_live_hooks};
use crate::settings_file::edit;
use crate::setup::{Env, Outcome, Tool, combine, opencode_dir};

/// How long a tool waits for one of these hooks at most, in seconds. They need a
/// small part of one.
pub(crate) const TIMEOUT: u64 = 10;

/// Codex waits no longer than this for its last hooks.
const LAST_TIMEOUT: u64 = 3;

/// What traz wants to hear from `tool`, by the names that the tool has for it.
fn events(tool: Tool) -> &'static [&'static str] {
    match tool {
        Tool::Codex => &[
            "SessionStart",
            "UserPromptSubmit",
            "PermissionRequest",
            "Stop",
            "Interrupt",
            "SessionEnd",
        ],
        Tool::Cursor => &[
            "sessionStart",
            "beforeSubmitPrompt",
            "afterFileEdit",
            "stop",
            "sessionEnd",
        ],
        // It says when the agent runs a prompt for a permission, but not when the
        // user has answered, and the agent would look like it waits ever since.
        // Kiro is the same.
        Tool::Copilot => &[
            "sessionStart",
            "userPromptSubmitted",
            "agentStop",
            "errorOccurred",
            "sessionEnd",
        ],
        Tool::Kiro => &["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"],
        // It has none for the end of a chat.
        Tool::Antigravity => &["SessionStart", "PreInvocation", "PostToolUse", "Stop"],
        Tool::ClaudeCode | Tool::GeminiCli | Tool::OpenCode | Tool::Warp => &[],
    }
}

/// The same for Grok Build in a terminal. That was a program of its own before the
/// app got its name, and has other hooks.
///
/// It also has `Notification`, for when it needs the user, but like Copilot it does
/// not say when they have answered.
const IN_TERMINAL: [&str; 7] = [
    "SessionStart",
    "UserPromptSubmit",
    "PostToolUse",
    "Stop",
    "StopFailure",
    "StopCancelled",
    "SessionEnd",
];

/// The file for [`IN_TERMINAL`]. `None` if Grok Build is not there.
///
/// It looks into the file of the app as well. But its version of September 2026
/// takes no hook from there, because the app wants them written in another way.
fn place_in_terminal(env: &Env) -> Option<PathBuf> {
    let folder = env.has_grok_in_terminal().then(|| env.grok_folder())?;
    Some(folder.join("hooks").join("traz.json"))
}

/// The file in which `tool` looks for the hooks of every project. `None` if traz
/// has none for it.
fn place(env: &Env, tool: Tool) -> Option<PathBuf> {
    Some(match tool {
        Tool::Codex => env.codex_folder().join("hooks.json"),
        Tool::Cursor => env.home.join(".cursor").join("hooks.json"),
        Tool::Copilot => env.copilot_folder().join("hooks").join("traz.json"),
        // A hook that fails stops the prompt in Kiro, and its documentation does
        // not say which program runs one on Windows. So there would be no way to
        // write one that does no harm after traz was removed.
        Tool::Kiro if cfg!(windows) => return None,
        Tool::Kiro => env.kiro_folder().join("hooks").join("traz.json"),
        Tool::Antigravity => env.home.join(".gemini").join("config").join("hooks.json"),
        Tool::OpenCode => opencode_dir(&env.home).join("plugins").join("traz.js"),
        // Claude Code has them in the project. Google serves the Gemini CLI only
        // to some companies now, and the shell can tell about it (see
        // `crate::shell`). Warp's agent has no hooks, and is no program of its own.
        Tool::ClaudeCode | Tool::GeminiCli | Tool::Warp => return None,
    })
}

/// Add traz's hooks to `tool`, or bring them up to date. `None` if there are none
/// for it.
pub(crate) fn install(env: &Env, tool: Tool) -> Option<Outcome> {
    let path = place(env, tool)?;
    let bin = &env.traz_bin;
    let outcome = match tool {
        // A file of its own.
        Tool::OpenCode => write(&path, &plugin(bin)),
        Tool::Copilot => write(&path, &pretty(&copilot(bin))),
        Tool::Kiro => write(&path, &pretty(&kiro(bin))),
        // Together with the hooks of others.
        Tool::Antigravity => {
            let ours = antigravity(bin);
            edit(&path, &json!({ "traz": &ours }), |root| {
                let mut ours = ours.clone();
                // Whoever switched them off wants that.
                if let Some(enabled) = root.get("traz").and_then(|old| old.get("enabled")) {
                    ours["enabled"] = enabled.clone();
                }
                root.insert("traz".into(), ours);
                Ok(())
            })
        }
        _ => {
            let mut whole = Map::new();
            // An empty file is fine for this, so it cannot fail.
            let _ = add_handlers(&mut whole, tool, bin);
            edit(&path, &Value::Object(whole), |root| {
                add_handlers(root, tool, bin)
            })
        }
    };
    Some(match place_in_terminal(env) {
        Some(path) if tool == Tool::Cursor => {
            combine(outcome, write(&path, &pretty(&in_terminal(bin))))
        }
        _ => outcome,
    })
}

/// Whether traz's hooks are where `tool` looks for them. `None` if there are none
/// for it.
pub fn are_installed(env: &Env, tool: Tool) -> Option<bool> {
    if tool == Tool::ClaudeCode {
        // Those that every version of it has.
        let hooks = installed_live_hooks(&env.project, Live::For(None));
        return Some(hooks.iter().all(|(_, is_on)| *is_on));
    }
    let text = std::fs::read_to_string(place(env, tool)?).unwrap_or_default();
    if tool == Tool::OpenCode {
        return Some(text.contains("[\"hook\", \"opencode\", event]"));
    }
    let has = |text: &str, events: &[&str]| {
        let call = |event: &&str| text.contains(&format!(" hook {} {event}", tool.id()));
        events.iter().all(call)
    };
    let in_terminal = match place_in_terminal(env) {
        Some(path) if tool == Tool::Cursor => {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            has(&text, &IN_TERMINAL)
        }
        _ => true,
    };
    Some(has(&text, events(tool)) && in_terminal)
}

/// Write `text` to a file that belongs to traz.
fn write(path: &Path, text: &str) -> Outcome {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Outcome::Unchanged;
    }
    match crate::git::write_atomic(path, text) {
        Ok(()) => Outcome::Done,
        Err(e) => Outcome::Failed(format!("{e:#}")),
    }
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default() + "\n"
}

/// Which program reads the command of a hook.
#[derive(Clone, Copy)]
enum Runner {
    Posix,
    PowerShell,
    Cmd,
}

impl Runner {
    /// What runs the hooks of Codex and Grok Build.
    const USUAL: Runner = if cfg!(windows) {
        Runner::PowerShell
    } else {
        Runner::Posix
    };
}

/// The command that tells traz about the `event` of `tool`.
fn command(bin: &Path, runner: Runner, tool: Tool, event: &str) -> String {
    let bin = bin.display().to_string();
    let bin = match cfg!(windows) {
        true => bin.replace('\\', "/"),
        false => bin,
    };
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "/._-:+".contains(c);
    let program = match runner {
        // They all read it the same way.
        _ if bin.chars().all(is_plain) => bin,
        Runner::Posix => format!("'{}'", bin.replace('\'', r"'\''")),
        Runner::PowerShell => format!("& '{}'", bin.replace('\'', "''")),
        // Quotes would be lost if the tool puts its own around the command.
        Runner::Cmd => {
            let is_special = |c: char| c.is_ascii() && !is_plain(c);
            let escaped = bin
                .chars()
                .flat_map(|c| is_special(c).then_some('^').into_iter().chain([c]));
            escaped.collect()
        }
    };
    format!("{program} hook {} {event}", tool.id())
}

/// Add traz's handlers to the hooks of Codex or Grok Build in `root`. One that is
/// there already is replaced where it is: Codex knows the hooks that the user
/// trusts by their place.
fn add_handlers(root: &mut Map<String, Value>, tool: Tool, bin: &Path) -> Result<(), String> {
    if tool == Tool::Cursor {
        root.entry("version").or_insert_with(|| json!(1));
    }
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().ok_or("\"hooks\" is not an object")?;
    for event in events(tool) {
        let ours = handler(bin, tool, event);
        let all = hooks.entry(*event).or_insert_with(|| json!([]));
        let all = all
            .as_array_mut()
            .ok_or_else(|| format!("\"hooks.{event}\" is not a list"))?;
        match all.iter_mut().find_map(|entry| own_handler(entry, tool)) {
            Some(handler) => *handler = ours,
            None if tool == Tool::Cursor => all.push(ours),
            // Codex has groups of them, as Claude Code does.
            None => all.push(json!({ "hooks": [ours] })),
        }
    }
    Ok(())
}

/// traz's handler in `entry`, which is a handler or a group of them.
fn own_handler(entry: &mut Value, tool: Tool) -> Option<&mut Value> {
    let call = format!(" hook {} ", tool.id());
    let is_own = |handler: &Value| {
        let command = handler["command"].as_str();
        command.is_some_and(|command| command.contains(&call))
    };
    if is_own(entry) {
        return Some(entry);
    }
    let group = entry.get_mut("hooks")?.as_array_mut()?;
    group.iter_mut().find(|handler| is_own(handler))
}

/// How Codex or the app of Grok Build calls traz.
fn handler(bin: &Path, tool: Tool, event: &str) -> Value {
    let command = command(bin, Runner::USUAL, tool, event);
    if tool == Tool::Cursor {
        return json!({ "command": command, "timeout": TIMEOUT });
    }
    // Codex goes on while a hook runs, but does not wait for it before it quits.
    if matches!(event, "Interrupt" | "SessionEnd") {
        json!({ "type": "command", "command": command, "timeout": LAST_TIMEOUT })
    } else {
        json!({ "type": "command", "command": command, "timeout": TIMEOUT, "async": true })
    }
}

/// The hooks of Grok Build in a terminal.
fn in_terminal(bin: &Path) -> Value {
    let hooks = IN_TERMINAL.iter().map(|event| {
        let command = command_in_any_shell(bin, Tool::Cursor, event);
        let ours = json!({ "type": "command", "command": command, "timeout": TIMEOUT });
        let mut group = json!({ "hooks": [ours] });
        if *event == "PostToolUse" {
            // It waits for the hook, so only for the tools that change a file. It
            // knows its own by these names, too.
            group["matcher"] = json!("Write|Edit");
        }
        (event.to_string(), json!([group]))
    });
    json!({ "hooks": Map::from_iter(hooks) })
}

/// The [`command`] for Grok Build in a terminal. On Windows, it takes Git Bash or
/// PowerShell, whichever it finds.
///
/// It runs no command with a `$NAME` in it that is not set, even if it is in single
/// quotes, where it is a part of the path.
fn command_in_any_shell(bin: &Path, tool: Tool, event: &str) -> String {
    let command = command(bin, Runner::USUAL, tool, event);
    if !cfg!(windows) {
        // The quotes end and start again, so that no name follows.
        return command.replace('$', "$''");
    }
    let end = format!(" hook {} {event}", tool.id());
    let path = command
        .strip_prefix("& ")
        .and_then(|c| c.strip_suffix(&end));
    let Some(path) = path else {
        return command;
    };
    // The shells have no way in common to write a path with a space in it. What
    // means something in the outer quotes is put in by its number.
    let path = path
        .replace('$', "'+[char]36+'")
        .replace('`', "'+[char]96+'");
    format!("powershell -NoProfile -Command \"& ({path}){end}\"")
}

fn copilot(bin: &Path) -> Value {
    let hooks = events(Tool::Copilot).iter().map(|event| {
        let command = |runner| command(bin, runner, Tool::Copilot, event);
        let handler = json!({
            "type": "command",
            "bash": command(Runner::Posix),
            "powershell": command(Runner::PowerShell),
            "timeoutSec": TIMEOUT,
        });
        (event.to_string(), json!([handler]))
    });
    json!({ "version": 1, "hooks": Map::from_iter(hooks) })
}

fn kiro(bin: &Path) -> Value {
    let hook = |event: &&str| {
        // A prompt has to work without traz.
        let command = command(bin, Runner::Posix, Tool::Kiro, event) + " || true";
        json!({
            "name": format!("traz: {event}"),
            "trigger": event,
            "action": { "type": "command", "command": command },
            "timeout": TIMEOUT,
            "enabled": true,
        })
    };
    let hooks: Vec<_> = events(Tool::Kiro).iter().map(hook).collect();
    json!({ "version": "v1", "hooks": hooks })
}

fn antigravity(bin: &Path) -> Value {
    let runner = if cfg!(windows) {
        Runner::Cmd
    } else {
        Runner::Posix
    };
    let mut entry = json!({ "enabled": true });
    for event in events(Tool::Antigravity) {
        let command = command(bin, runner, Tool::Antigravity, event);
        let ours = json!([{ "type": "command", "command": command, "timeout": TIMEOUT }]);
        entry[*event] = match *event {
            // It waits for the hook, so only for the tools that change a file.
            "PostToolUse" => json!([{ "matcher": "write_file|edit_file", "hooks": ours }]),
            _ => ours,
        };
    }
    entry
}

/// The plugin for OpenCode, which has no commands as hooks.
fn plugin(bin: &Path) -> String {
    let bin = serde_json::to_string(&bin.display().to_string()).unwrap_or_default();
    include_str!("live_hooks/opencode.js")
        .replace("\r\n", "\n")
        .replace("\"__TRAZ__\"", &bin)
}

#[cfg(test)]
mod tests;
