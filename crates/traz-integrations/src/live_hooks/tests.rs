use super::*;
use crate::claude_settings::install_claude_hooks;
use crate::setup::{setup, write_script};
use std::fs;
use std::process::{Command, Stdio};

/// A home folder of its own.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn env(&self, traz_bin: &str) -> Env {
        Env {
            home: self.0.path().join("home"),
            project: self.0.path().join("project"),
            folder: self.0.path().join("project"),
            traz_bin: PathBuf::from(traz_bin),
            find_command: |_| None,
            folder_variable: |_| None,
            wants_live: true,
        }
    }

    /// Install the hooks of `tool`, and read the file that they are in.
    fn install(&self, tool: Tool) -> (Outcome, Value) {
        let env = self.env("/opt/traz");
        let outcome = install(&env, tool).unwrap();
        let text = fs::read_to_string(place(&env, tool).unwrap()).unwrap();
        (outcome, serde_json::from_str(&text).unwrap())
    }

    fn write(&self, tool: Tool, text: &str) -> PathBuf {
        let path = place(&self.env("/opt/traz"), tool).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
}

/// The tools that get hooks here.
fn with_hooks() -> impl Iterator<Item = Tool> {
    let home = Home::new();
    let tools = Tool::ALL.into_iter();
    tools.filter(move |tool| place(&home.env("traz"), *tool).is_some())
}

#[test]
fn a_second_run_changes_nothing_and_a_moved_traz_is_found_again() {
    let names: Vec<_> = with_hooks().map(Tool::id).collect();
    let mut all = vec!["codex", "cursor", "agy", "opencode", "copilot"];
    if cfg!(not(windows)) {
        all.push("kiro");
    }
    assert_eq!(names, all);
    for tool in with_hooks() {
        let home = Home::new();
        let env = home.env("/opt/traz");
        assert_eq!(are_installed(&env, tool), Some(false), "{tool:?}");
        assert_eq!(install(&env, tool), Some(Outcome::Done), "{tool:?}");
        assert_eq!(are_installed(&env, tool), Some(true), "{tool:?}");
        assert_eq!(install(&env, tool), Some(Outcome::Unchanged), "{tool:?}");

        let path = place(&env, tool).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        let moved = home.env("/new/traz");
        assert_eq!(install(&moved, tool), Some(Outcome::Done), "{tool:?}");
        let second = fs::read_to_string(&path).unwrap();
        assert_eq!(second, first.replace("/opt/traz", "/new/traz"), "{tool:?}");
    }
    let home = Home::new();
    let env = home.env("/opt/traz");
    for tool in [Tool::GeminiCli, Tool::Warp] {
        assert_eq!(install(&env, tool), None);
        assert_eq!(are_installed(&env, tool), None);
    }
    // Claude Code gets them in the project, with those that record its work.
    let claude = Tool::ClaudeCode;
    assert_eq!(install(&env, claude), None);
    for (live, are_there) in [(Live::No, false), (Live::For(None), true)] {
        assert_eq!(are_installed(&env, claude), Some(false));
        install_claude_hooks(&env.project, &env.traz_bin, live).unwrap();
        assert_eq!(are_installed(&env, claude), Some(are_there));
    }
}

#[test]
fn codex_gets_hooks_that_it_does_not_wait_for() {
    let home = Home::new();
    let (_, file) = home.install(Tool::Codex);
    let hooks = file["hooks"].as_object().unwrap();
    assert_eq!(hooks.len(), 6);
    assert_eq!(
        hooks["Stop"],
        json!([{ "hooks": [{
            "type": "command",
            "command": "/opt/traz hook codex Stop",
            "timeout": 10,
            "async": true,
        }]}])
    );
    // The last ones would be lost.
    for event in ["Interrupt", "SessionEnd"] {
        let handler = &hooks[event][0]["hooks"][0];
        assert_eq!(
            (&handler["async"], &handler["timeout"]),
            (&Value::Null, &json!(3))
        );
    }
}

#[test]
fn the_hooks_of_others_stay_where_they_are() {
    let home = Home::new();
    let path = home.write(
        Tool::Codex,
        r#"{"hooks":{"Stop":[
            {"hooks":[{"type":"command","command":"/old/traz hook codex Stop"},{"type":"command","command":"say.sh"}]},
            {"matcher":"x","hooks":[{"type":"command","command":"lint.sh"}]}
        ],"PreToolUse":[{"hooks":[{"type":"command","command":"check.sh"}]}]},"more":1}"#,
    );
    let (outcome, file) = home.install(Tool::Codex);
    assert_eq!(outcome, Outcome::Done);
    let stop = &file["hooks"]["Stop"];
    assert_eq!(stop.as_array().unwrap().len(), 2, "{stop}");
    assert_eq!(stop[0]["hooks"][0]["command"], "/opt/traz hook codex Stop");
    assert_eq!(stop[0]["hooks"][1]["command"], "say.sh");
    assert_eq!(stop[1]["hooks"][0]["command"], "lint.sh");
    assert_eq!(
        file["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        "check.sh"
    );
    assert_eq!(file["more"], 1);
    drop(path);

    let home = Home::new();
    home.write(
        Tool::Cursor,
        r#"{"version":2,"hooks":{"stop":[{"command":"say.sh"}]}}"#,
    );
    let (_, file) = home.install(Tool::Cursor);
    assert_eq!(file["version"], 2);
    let ours = json!({ "command": "/opt/traz hook cursor stop", "timeout": 10 });
    assert_eq!(
        file["hooks"]["stop"],
        json!([{ "command": "say.sh" }, ours])
    );

    let home = Home::new();
    home.write(
        Tool::Antigravity,
        r#"{"lint":{"Stop":[{"type":"command","command":"lint.sh"}]},"traz":{"enabled":false}}"#,
    );
    let (_, file) = home.install(Tool::Antigravity);
    assert_eq!(file["lint"]["Stop"][0]["command"], "lint.sh");
    assert_eq!(file["traz"]["enabled"], false, "somebody wants that");
    assert_eq!(
        file["traz"]["Stop"][0]["command"],
        "/opt/traz hook agy Stop"
    );
    let edits = &file["traz"]["PostToolUse"][0];
    assert_eq!(edits["matcher"], "write_file|edit_file");
    let command = "/opt/traz hook agy PostToolUse";
    assert_eq!(edits["hooks"][0]["command"], command);
    assert_eq!(file["traz"].as_object().unwrap().len(), 5);
}

#[test]
fn grok_build_has_other_hooks_in_the_terminal() {
    let home = Home::new();
    let env = home.env("/opt/traz");
    assert_eq!(place_in_terminal(&env), None);
    assert_eq!(install(&env, Tool::Cursor), Some(Outcome::Done));
    assert_eq!(are_installed(&env, Tool::Cursor), Some(true));
    assert!(!env.home.join(".grok").exists());

    // It was installed after the app was set up.
    fs::create_dir_all(env.home.join(".grok")).unwrap();
    assert_eq!(are_installed(&env, Tool::Cursor), Some(false));
    assert_eq!(install(&env, Tool::Cursor), Some(Outcome::Done));
    assert_eq!(are_installed(&env, Tool::Cursor), Some(true));
    assert_eq!(install(&env, Tool::Cursor), Some(Outcome::Unchanged));

    let path = env.home.join(".grok/hooks/traz.json");
    let file: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let hooks = file["hooks"].as_object().unwrap();
    assert_eq!(hooks.len(), IN_TERMINAL.len());
    let ours = |event: &str| json!([{ "type": "command", "command": format!("/opt/traz hook cursor {event}"), "timeout": 10 }]);
    for (event, groups) in hooks {
        let mut group = json!({ "hooks": ours(event) });
        if event == "PostToolUse" {
            group["matcher"] = json!("Write|Edit");
        }
        assert_eq!(groups, &json!([group]), "{event}");
    }

    // One that cannot be changed does not stop the other.
    let app = home.write(Tool::Cursor, "{ broken");
    let moved = home.env("/new/traz");
    let outcome = install(&moved, Tool::Cursor);
    assert!(matches!(outcome, Some(Outcome::Manual(_))), "{outcome:?}");
    assert_eq!(fs::read_to_string(app).unwrap(), "{ broken");
    let text = fs::read_to_string(env.home.join(".grok/hooks/traz.json")).unwrap();
    assert!(text.contains("/new/traz hook cursor Stop\""), "{text}");
}

#[test]
fn copilot_has_a_file_of_its_own() {
    let home = Home::new();
    let (_, file) = home.install(Tool::Copilot);
    assert_eq!(file["version"], 1);
    assert_eq!(
        file["hooks"]["agentStop"],
        json!([{
            "type": "command",
            "bash": "/opt/traz hook copilot agentStop",
            "powershell": "/opt/traz hook copilot agentStop",
            "timeoutSec": 10,
        }])
    );
    // Each shell has its own way to write a path like this.
    install(&home.env("/opt/my tools/traz"), Tool::Copilot);
    let text = fs::read_to_string(place(&home.env("traz"), Tool::Copilot).unwrap()).unwrap();
    let file: Value = serde_json::from_str(&text).unwrap();
    let stop = &file["hooks"]["agentStop"][0];
    let call = "'/opt/my tools/traz' hook copilot agentStop";
    assert_eq!(stop["bash"], call);
    assert_eq!(stop["powershell"], format!("& {call}"));

    let mut env = home.env("/opt/traz");
    env.folder_variable = |name| Some(std::env::temp_dir().join(name));
    let folder = std::env::temp_dir().join("COPILOT_HOME");
    let moved = place(&env, Tool::Copilot);
    assert_eq!(moved, Some(folder.join("hooks").join("traz.json")));
    let folder = std::env::temp_dir().join("CODEX_HOME");
    assert_eq!(place(&env, Tool::Codex), Some(folder.join("hooks.json")));
}

#[test]
fn a_prompt_in_kiro_works_without_traz() {
    let file = kiro(Path::new("/opt/traz"));
    let hooks = file["hooks"].as_array().unwrap();
    assert_eq!(hooks.len(), 4);
    assert_eq!(hooks[1]["trigger"], "UserPromptSubmit");
    let command = hooks[1]["action"]["command"].as_str().unwrap();
    assert_eq!(command, "/opt/traz hook kiro UserPromptSubmit || true");
    if cfg!(not(windows)) {
        let missing = command.replace("/opt/traz", "/nowhere/traz");
        let shell = Command::new("sh").args(["-c", &missing]).output().unwrap();
        assert!(shell.status.success());
    }
}

#[test]
fn a_file_that_traz_must_not_rewrite_is_left_alone() {
    for (text, why) in [
        ("{\n  // mine\n  \"hooks\": {}\n}\n", "has comments"),
        ("{ broken", "not valid JSON"),
        (r#"{"hooks":["x"]}"#, "\"hooks\" is not an object"),
        (r#"{"hooks":{"stop":{}, "Stop":{}}}"#, "is not a list"),
    ] {
        for tool in [Tool::Codex, Tool::Cursor] {
            let home = Home::new();
            let path = home.write(tool, text);
            let outcome = install(&home.env("/opt/traz"), tool).unwrap();
            let Outcome::Manual(how) = outcome else {
                panic!("{tool:?} {text}: {outcome:?}");
            };
            assert!(how.contains(why), "{how}");
            assert_eq!(fs::read_to_string(path).unwrap(), text);
            let call = format!("/opt/traz hook {} ", tool.id());
            assert_eq!(how.contains(&call), how.contains("Add this to it"), "{how}");
        }
    }
}

#[test]
fn setup_installs_the_hooks_unless_nobody_wants_them() {
    let home = Home::new();
    let mut env = home.env("/opt/traz");
    env.wants_live = false;
    for tool in Tool::ALL {
        let steps = setup(&env, tool);
        assert!(steps.iter().all(|step| step.what != "live status hooks"));
        assert_ne!(are_installed(&env, tool), Some(true), "{tool:?}");
    }
    env.wants_live = true;
    for tool in with_hooks() {
        let step = setup(&env, tool).remove(1);
        assert_eq!(step.what, "live status hooks");
        assert_eq!(step.outcome, Outcome::Done);
        // Codex wants its user to look at them first.
        assert_eq!(step.hint.is_some(), tool == Tool::Codex, "{tool:?}");
        let again = setup(&env, tool).remove(1);
        assert_eq!((again.outcome, again.hint), (Outcome::Unchanged, None));
    }
}

/// A program that writes how it was called, and what it was given, to a file next
/// to it.
fn fake_traz(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    if cfg!(windows) {
        let program = dir.join("traz.cmd");
        let script =
            "@echo off\r\necho %*>>\"%~dp0calls.txt\"\r\nfindstr \"^\">>\"%~dp0calls.txt\"\r\n";
        fs::write(&program, script).unwrap();
        return program;
    }
    let program = dir.join("traz");
    let script = "#!/bin/sh\ncalls=\"$(dirname \"$0\")/calls.txt\"\necho \"$@\" >>\"$calls\"\ncat >>\"$calls\"\necho >>\"$calls\"\n";
    write_script(&program, script);
    program
}

/// What [`fake_traz`] in `dir` was called with.
fn calls(dir: &Path) -> Vec<String> {
    let calls = fs::read_to_string(dir.join("calls.txt")).unwrap_or_default();
    let lines = calls.lines().map(|line| line.trim().to_owned());
    lines.filter(|line| !line.is_empty()).collect()
}

/// Git Bash, wherever Git is installed. Only `bash` can be the one of WSL.
fn git_bash() -> Option<String> {
    let git = Command::new("git").arg("--exec-path").output().ok()?;
    let inside = PathBuf::from(String::from_utf8(git.stdout).ok()?.trim());
    let mut places = inside.ancestors().map(|dir| dir.join("bin/bash.exe"));
    let bash = places.find(|bash| bash.is_file())?;
    Some(bash.display().to_string())
}

#[test]
fn every_shell_finds_traz_in_any_folder() {
    let shells: &[(&str, &[&str], Runner)] = if cfg!(windows) {
        &[
            (
                "powershell",
                &["-NoProfile", "-Command"],
                Runner::PowerShell,
            ),
            ("cmd", &["/c"], Runner::Cmd),
        ]
    } else {
        &[("sh", &["-c"], Runner::Posix)]
    };
    let git_bash = git_bash();
    // GitHub's computers have it, so there it is never left out.
    let must_be_there = cfg!(windows) && std::env::var_os("GITHUB_ACTIONS").is_some();
    assert!(git_bash.is_some() || !must_be_there, "no Git Bash");
    let home = Home::new();
    for folder in ["plain", "it's my folder", "a$b `c` $HOME"] {
        let dir = home.0.path().join(folder);
        let traz = fake_traz(&dir);
        let mut cases = Vec::new();
        for (shell, args, kind) in shells {
            let command = command(&traz, *kind, Tool::Codex, "Stop");
            cases.push((*shell, *args, command));
        }
        let command = command_in_any_shell(&traz, Tool::Codex, "Stop");
        // Grok Build looks for the names of variables in it, whatever is around them.
        let has_name = |rest: &str| rest.starts_with(|c: char| c.is_alphabetic() || c == '{');
        assert!(!command.split('$').skip(1).any(has_name), "{command}");
        cases.push((shells[0].0, shells[0].1, command.clone()));
        if let Some(git_bash) = &git_bash {
            cases.push((git_bash.as_str(), &["-c"][..], command));
        }
        for (shell, args, command) in cases {
            let mut child = Command::new(shell)
                .args(args)
                .arg(&command)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            use std::io::Write;
            let mut input = child.stdin.take().unwrap();
            input.write_all(b"{\"prompt\":\"a\"}\n").unwrap();
            drop(input);
            assert!(child.wait().unwrap().success(), "{command}");
            assert_eq!(
                calls(&dir),
                ["hook codex Stop", "{\"prompt\":\"a\"}"],
                "{command}"
            );
            fs::remove_file(dir.join("calls.txt")).unwrap();
        }
    }
}

#[test]
fn the_plugin_tells_what_opencode_does() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let home = Home::new();
    let dir = home.0.path().join("it's my folder");
    // Node starts no `.cmd` file without a shell, and OpenCode's program neither.
    let log = dir.join("calls.txt");
    fake_traz(&dir);
    let fake = "import fs from \"node:fs\"; const spawn = (program, args) => {
        const child = { on: (event, done) => { if (event === \"close\") setTimeout(done, 5); },
            stdin: { on() {}, end(input) { fs.appendFileSync(LOG, args.join(\" \") + \"\\n\" + input + \"\\n\"); } } };
        if (program !== \"/opt/it's traz\") throw new Error(program);
        return child;
    };"
    .replace("LOG", &serde_json::to_string(&log).unwrap());
    let import = "import { spawn } from \"node:child_process\";";
    let plugin = plugin(Path::new("/opt/it's traz"));
    assert!(plugin.contains(import));
    fs::write(dir.join("traz.mjs"), plugin.replace(import, &fake)).unwrap();
    let script = r#"
        import * as plugins from "./traz.mjs";
        const [Traz, ...others] = Object.values(plugins);
        if (others.length) throw new Error("OpenCode would call them all");
        const hooks = await Traz({ directory: "/work" });
        const event = (type, properties) => hooks.event({ event: { type, properties } });
        const ask = (sessionID, ...parts) => hooks["chat.message"]({ sessionID }, { message: {}, parts });
        const text = (text, synthetic) => ({ type: "text", text, synthetic });
        await event("session.created", { info: { id: "a" } });
        await ask("a", text("Fix the cart"), { type: "file" }, text("the file says", true));
        await event("session.status", { sessionID: "a", status: { type: "busy" } });
        await event("file.edited", { file: "/work/src/cart.rs" });
        // A subagent works for the chat, and says so when it asks.
        await event("session.created", { info: { id: "b", parentID: "a" } });
        await ask("b", text("Look for it"));
        await event("permission.asked", { sessionID: "b", permission: "bash", patterns: ["npm test"] });
        await event("permission.replied", { sessionID: "b" });
        await event("session.idle", { sessionID: "b" });
        await event("question.asked", { sessionID: "a", questions: [{ question: "Which one?" }] });
        await event("session.status", { sessionID: "a", status: { type: "idle" } });
        await event("session.idle", { sessionID: "a" });
        await ask("a", text("Again"));
        await event("session.error", { sessionID: "a", error: { name: "MessageAbortedError" } });
        await event("session.idle", { sessionID: "a" });
        await ask("a", text("And again"));
        await event("session.error", { sessionID: "a", error: { name: "ApiError", data: { message: "no quota" } } });
        await event("session.error", {});
        await event("something.else", { sessionID: "a" });
        await event("session.updated", {});
        await event("session.deleted", { info: { id: "a" } });
    "#;
    fs::write(dir.join("run.mjs"), script).unwrap();
    let node = Command::new("node")
        .arg("run.mjs")
        .current_dir(&dir)
        .output();
    let node = node.unwrap();
    assert!(node.status.success(), "{node:?}");

    let said: Vec<(String, Value)> = calls(&dir)
        .chunks(2)
        .map(|call| {
            let event = call[0].strip_prefix("hook opencode ").unwrap();
            let mut input: Value = serde_json::from_str(&call[1]).unwrap();
            let input = input.as_object_mut().unwrap();
            assert_eq!(input.remove("cwd"), Some(json!("/work")));
            assert_eq!(input.remove("session_id"), Some(json!("a")), "{call:?}");
            (event.to_owned(), Value::Object(input.clone()))
        })
        .collect();
    let question =
        |message: &str| json!({ "notification_type": "permission_prompt", "message": message });
    let expected = [
        ("SessionStart", json!({})),
        ("UserPromptSubmit", json!({ "prompt": "Fix the cart" })),
        ("afterFileEdit", json!({ "file_path": "/work/src/cart.rs" })),
        ("PermissionRequest", question("bash: npm test")),
        ("PermissionReplied", json!({})),
        ("PermissionRequest", question("Which one?")),
        ("Stop", json!({})),
        ("UserPromptSubmit", json!({ "prompt": "Again" })),
        ("Interrupt", json!({})),
        ("UserPromptSubmit", json!({ "prompt": "And again" })),
        ("StopFailure", json!({ "error": { "message": "no quota" } })),
        ("SessionEnd", json!({})),
    ];
    let expected = expected.map(|(event, input)| (event.to_owned(), input));
    assert_eq!(said, expected);
}
