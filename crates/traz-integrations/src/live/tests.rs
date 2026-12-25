use super::*;
use serde_json::json;
use std::process::Command;

/// A project with a memory, a repository on the branch `feat/cart`, and a file
/// `src/cart.rs`.
struct Project(tempfile::TempDir);

impl Project {
    fn new() -> Self {
        let project = Self(tempfile::tempdir().unwrap());
        fs::create_dir_all(project.dir().join(".traz")).unwrap();
        fs::create_dir_all(project.dir().join("src")).unwrap();
        fs::write(project.dir().join("src/cart.rs"), "").unwrap();
        git(&project.dir(), &["init", "-q", "-b", "feat/cart"]);
        project
    }

    fn dir(&self) -> PathBuf {
        full_path(self.0.path())
    }

    fn name(&self) -> Option<String> {
        Some(self.dir().display().to_string())
    }

    fn store(&self) -> PathBuf {
        self.dir().join("computer").join("live.db")
    }

    /// What a hook of the agent `name` reports that is called with `input`, in
    /// which `cwd` is added.
    fn reports(&self, platform: &str, event: &str, mut input: Value) -> Vec<LiveReport> {
        if input["cwd"].is_null() {
            input["cwd"] = json!(self.dir());
        }
        reports(platform, event, &input, &around(&self.dir()))
    }

    /// The only thing that it reports.
    fn news(&self, platform: &str, event: &str, input: Value) -> LiveNews {
        let mut reports = self.reports(platform, event, input);
        assert_eq!(reports.len(), 1, "{platform} {event}: {reports:?}");
        reports.remove(0).news
    }
}

fn git(dir: &Path, args: &[&str]) {
    let git = Command::new("git")
        .args(["-c", "core.hooksPath=no-hooks", "-c", "user.name=T"])
        .args(["-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(git.status.success(), "git {args:?}: {git:?}");
}

fn program(pid: u32, name: &str) -> Process {
    Process {
        pid,
        name: name.to_owned(),
        started: format!("at {pid}"),
    }
}

/// A hook of Claude Code on Windows, which runs in `dir`.
fn around(dir: &Path) -> Around {
    Around {
        ancestors: vec![
            program(30, "bash"),
            program(20, "bash"),
            program(10, "claude"),
            program(5, "powershell"),
        ],
        dir: dir.to_path_buf(),
        run: Some("77-1".into()),
        prompt: None,
        // The settings of the computer that runs the tests have no say.
        config: |dir| TrazConfig {
            live_db: Some(dir.join("computer").join("live.db")),
            shared_dir: Some(dir.join("computer")),
            ..TrazConfig::of_folder(dir)
        },
    }
}

fn reports(platform: &str, event: &str, input: &Value, around: &Around) -> Vec<LiveReport> {
    heard(platform, event, input, around).map_or(Vec::new(), |heard| heard.reports)
}

fn asked(task: &str) -> LiveNews {
    LiveNews::Asked {
        task: Some(task.to_owned()),
    }
}

fn done() -> LiveNews {
    LiveNews::Finished { note: None }
}

fn failed(why: &str) -> LiveNews {
    LiveNews::Failed {
        why: Some(why.to_owned()),
    }
}

fn closed() -> LiveNews {
    LiveNews::Closed { exit_code: None }
}

/// The input of a hook as Claude Code 2.1.357 sends it.
fn claude(event: &str, more: Value) -> Value {
    let mut input = json!({
        "session_id": "cf11c34a-3c11-4752-b83f-9ac848bf20b0",
        "transcript_path": "/home/me/.claude/projects/-work-shop/cf11c34a.jsonl",
        "prompt_id": "c35ede39-ca86-49f3-82fe-4be822cafd0d",
        "permission_mode": "default",
        "hook_event_name": event,
    });
    for (name, value) in more.as_object().unwrap() {
        input[name] = value.clone();
    }
    input
}

/// The input of a hook as Codex 0.177.3 sends it.
fn codex(event: &str, more: Value) -> Value {
    let mut input = json!({
        "session_id": "01a2a54b-dcc6-7601-bfdb-c1a8d00a6622",
        "transcript_path": "/home/me/.codex/sessions/2026/12/24/rollout.jsonl",
        "hook_event_name": event,
        "model": "gpt",
        "permission_mode": "default",
    });
    for (name, value) in more.as_object().unwrap() {
        input[name] = value.clone();
    }
    input
}

#[test]
fn claude_code_says_what_it_is_doing() {
    let project = Project::new();
    let file = project.dir().join("src").join("cart.rs");
    for (event, input, news) in [
        (
            "context",
            claude("SessionStart", json!({ "source": "resume" })),
            LiveNews::Opened,
        ),
        (
            "session-init",
            claude(
                "UserPromptSubmit",
                json!({ "prompt": "\n Fix the cart \nIt loses items." }),
            ),
            asked("Fix the cart"),
        ),
        (
            "session-init",
            claude(
                "UserPromptSubmit",
                json!({ "prompt": "<task-notification>\nit ended" }),
            ),
            LiveNews::Asked { task: None },
        ),
        (
            "file-edit",
            claude(
                "PostToolUse",
                json!({ "tool_name": "Edit", "tool_input": { "file_path": file } }),
            ),
            LiveNews::Edited {
                file: "src/cart.rs".into(),
            },
        ),
        (
            "Notification",
            claude(
                "Notification",
                json!({
                    "message": "Claude needs your permission to use Bash",
                    "notification_type": "permission_prompt",
                }),
            ),
            LiveNews::NeedsUser {
                what: Some("Claude needs your permission to use Bash".into()),
            },
        ),
        (
            "summarize",
            claude(
                "Stop",
                json!({ "last_assistant_message": "Done.", "background_tasks": [] }),
            ),
            done(),
        ),
        (
            "summarize",
            claude(
                "Stop",
                json!({ "background_tasks": [
                    { "id": "b1", "type": "shell", "status": "running", "command": "npm test" },
                    { "id": "b2", "type": "shell", "status": "completed", "command": "ls" },
                ]}),
            ),
            LiveNews::Finished {
                note: Some("1 task still runs in the background".into()),
            },
        ),
        (
            "summarize",
            claude(
                "Stop",
                json!({ "background_tasks": [
                    { "id": "a1", "type": "subagent", "status": "running", "agent_type": "Explore" },
                    { "id": "b1", "type": "shell", "status": "running", "command": "npm run dev" },
                ]}),
            ),
            LiveNews::LeftToOthers {
                who: "1 subagent still works".into(),
            },
        ),
        (
            "summarize",
            claude(
                "Stop",
                json!({ "background_tasks": [
                    { "id": "a1", "type": "subagent", "status": "running" },
                    { "id": "a2", "type": "subagent", "status": "running" },
                ]}),
            ),
            LiveNews::LeftToOthers {
                who: "2 subagents still work".into(),
            },
        ),
        (
            "StopFailure",
            claude(
                "StopFailure",
                json!({ "error": "rate_limit", "last_assistant_message": "API Error: 429 slow down\nmore" }),
            ),
            failed("API Error: 429 slow down"),
        ),
        (
            "Interrupt",
            claude("Interrupt", json!({})),
            LiveNews::Stopped,
        ),
        (
            "SessionEnd",
            claude("SessionEnd", json!({ "reason": "other" })),
            closed(),
        ),
    ] {
        let reports = project.reports("claude", event, input);
        assert_eq!(reports.len(), 1, "{event}");
        let report = &reports[0];
        assert_eq!(report.news, news, "{event}");
        assert_eq!(report.agent, "claude");
        assert_eq!(report.session, "cf11c34a-3c11-4752-b83f-9ac848bf20b0");
        assert_eq!(report.workspace, project.name());
        assert_eq!(report.project, project.name());
        assert_eq!(report.branch.as_deref(), Some("feat/cart"));
        assert_eq!(
            report.process.as_ref().map(|p| p.pid),
            Some(10),
            "not a shell"
        );
        assert_eq!(report.run.as_deref(), Some("77-1"));
        assert!(report.transcript.is_some());
        let turn = "c35ede39-ca86-49f3-82fe-4be822cafd0d";
        assert_eq!(report.turn.as_deref(), Some(turn));
    }
}

#[test]
fn what_is_no_news_is_left_out() {
    let project = Project::new();
    let outside = std::env::temp_dir().join("plan.md");
    for (event, input) in [
        // It shortens the chat and goes on.
        (
            "context",
            claude("SessionStart", json!({ "source": "compact" })),
        ),
        // Nobody has typed anything for a while.
        (
            "Notification",
            claude(
                "Notification",
                json!({ "message": "Claude is waiting for your input", "notification_type": "idle_prompt" }),
            ),
        ),
        (
            "Notification",
            claude(
                "Notification",
                json!({ "message": "Claude is waiting for your input" }),
            ),
        ),
        // A file of its own, and the end of a part of the work.
        (
            "file-edit",
            claude(
                "PostToolUse",
                json!({ "tool_input": { "file_path": outside } }),
            ),
        ),
        ("file-edit", claude("PostToolUse", json!({}))),
        (
            "StopFailure",
            claude(
                "StopFailure",
                json!({ "agent_id": "a1", "error": "unknown" }),
            ),
        ),
        (
            "observation",
            claude("PostToolUse", json!({ "tool_name": "Bash" })),
        ),
        ("PreCompact", claude("PreCompact", json!({}))),
    ] {
        assert_eq!(project.reports("claude", event, input), [], "{event}");
    }
    // But an edit of a subagent is part of the task, and so is its question.
    for (event, more) in [
        (
            "file-edit",
            json!({ "agent_id": "a1", "tool_input": { "file_path": "src/cart.rs" } }),
        ),
        (
            "Notification",
            json!({ "agent_id": "a1", "message": "It needs your permission" }),
        ),
    ] {
        assert_eq!(
            project.reports("claude", event, claude(event, more)).len(),
            1
        );
    }
}

#[test]
fn codex_says_what_it_is_doing() {
    let project = Project::new();
    let turn = json!({ "turn_id": "t1" });
    let with = |more: Value| {
        let mut turn = turn.clone();
        turn.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        turn
    };
    for (event, more, news) in [
        (
            "SessionStart",
            json!({ "source": "startup" }),
            LiveNews::Opened,
        ),
        (
            "UserPromptSubmit",
            with(json!({ "prompt": "Fix the cart" })),
            asked("Fix the cart"),
        ),
        (
            "PermissionRequest",
            with(json!({ "tool_name": "shell", "tool_input": { "command": "npm test\n-- all" } })),
            LiveNews::NeedsUser {
                what: Some("may it run `npm test`?".into()),
            },
        ),
        (
            "PermissionRequest",
            with(json!({ "tool_name": "apply_patch", "tool_input": {} })),
            LiveNews::NeedsUser {
                what: Some("may it use apply_patch?".into()),
            },
        ),
        ("Stop", with(json!({ "stop_hook_active": false })), done()),
        ("Interrupt", with(json!({})), LiveNews::Stopped),
        ("SessionEnd", json!({ "reason": "other" }), closed()),
    ] {
        let reports = project.reports("codex", event, codex(event, more.clone()));
        assert_eq!(reports.len(), 1, "{event}");
        assert_eq!(reports[0].news, news, "{event}");
        assert_eq!(reports[0].agent, "codex");
        assert_eq!(reports[0].turn.as_deref(), more["turn_id"].as_str());
    }
}

#[test]
fn the_other_tools_say_what_they_are_doing() {
    let project = Project::new();
    let file = project.dir().join("src").join("cart.rs");
    let edited = || LiveNews::Edited {
        file: "src/cart.rs".into(),
    };
    let cursor = |more: Value| {
        let mut input = json!({
            "conversation_id": "c1",
            "generation_id": "g1",
            "cursor_version": "3.9.1",
            "workspace_roots": [project.dir()],
            "transcript_path": null,
        });
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        input
    };
    let agy = |more: Value| {
        let mut input = json!({
            "conversationId": "v1",
            "workspacePaths": [project.dir()],
            "cwd": project.dir(),
            "lastUserInput": "Fix the cart",
            "transcriptPath": "/home/me/transcript.jsonl",
        });
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        input
    };
    let copilot = |more: Value| {
        let mut input = json!({ "sessionId": "s1", "timestamp": 1771480081360_i64 });
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        input
    };
    let kiro = |more: Value| {
        let mut input = json!({ "session_id": "k1" });
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        input
    };
    let cases = [
        (
            "cursor",
            "sessionStart",
            cursor(json!({ "session_id": "c1" })),
            vec![LiveNews::Opened],
        ),
        (
            "cursor",
            "beforeSubmitPrompt",
            cursor(json!({ "prompt": "Fix the cart" })),
            vec![asked("Fix the cart")],
        ),
        (
            "cursor",
            "afterFileEdit",
            cursor(json!({ "file_path": file })),
            vec![edited()],
        ),
        (
            "cursor",
            "stop",
            cursor(json!({ "status": "completed" })),
            vec![done()],
        ),
        (
            "cursor",
            "stop",
            cursor(json!({ "status": "aborted" })),
            vec![LiveNews::Stopped],
        ),
        (
            "cursor",
            "stop",
            cursor(json!({ "status": "error" })),
            vec![LiveNews::Failed { why: None }],
        ),
        (
            "cursor",
            "sessionEnd",
            cursor(json!({ "reason": "window_close" })),
            vec![closed()],
        ),
        (
            "cursor",
            "sessionEnd",
            cursor(json!({ "reason": "completed" })),
            vec![done(), closed()],
        ),
        (
            "cursor",
            "sessionEnd",
            cursor(json!({ "reason": "error", "error_message": "no network" })),
            vec![failed("no network"), closed()],
        ),
        (
            "agy",
            "SessionStart",
            agy(json!({})),
            vec![LiveNews::Opened],
        ),
        (
            "agy",
            "PreInvocation",
            agy(json!({ "invocationNum": 3 })),
            vec![LiveNews::Works {
                task: Some("Fix the cart".into()),
            }],
        ),
        (
            "agy",
            "PostToolUse",
            agy(json!({ "error": "", "toolCall": {
                "id": "c1", "name": "edit_file", "args": { "Path": file, "Target": "a" },
            }})),
            vec![edited()],
        ),
        (
            "agy",
            "PostToolUse",
            agy(json!({ "error": "no such file", "toolCall": {
                "name": "write_file", "args": { "Path": file },
            }})),
            vec![],
        ),
        (
            "agy",
            "PostToolUse",
            agy(json!({ "error": "", "toolCall": {
                "name": "read_file", "args": { "Path": file },
            }})),
            vec![],
        ),
        (
            "agy",
            "Stop",
            agy(json!({ "terminationReason": "NO_TOOL_CALL", "fullyIdle": true })),
            vec![done()],
        ),
        (
            "agy",
            "Stop",
            agy(json!({ "terminationReason": "NO_TOOL_CALL", "fullyIdle": false })),
            vec![LiveNews::Finished {
                note: Some("still busy in the background".into()),
            }],
        ),
        (
            "agy",
            "Stop",
            agy(json!({ "terminationReason": "USER_CANCELED" })),
            vec![LiveNews::Stopped],
        ),
        (
            "agy",
            "Stop",
            agy(json!({ "terminationReason": "ERROR", "error": "no quota" })),
            vec![failed("no quota")],
        ),
        (
            "agy",
            "Stop",
            agy(json!({ "terminationReason": "MAX_INVOCATIONS" })),
            vec![failed("it reached a limit before the task was done")],
        ),
        (
            "copilot",
            "userPromptSubmitted",
            copilot(json!({ "prompt": "Fix the cart" })),
            vec![asked("Fix the cart")],
        ),
        (
            "copilot",
            "sessionStart",
            copilot(json!({ "source": "new" })),
            vec![LiveNews::Opened],
        ),
        (
            "copilot",
            "agentStop",
            copilot(json!({ "stopReason": "end_turn" })),
            vec![done()],
        ),
        (
            "copilot",
            "errorOccurred",
            copilot(json!({ "recoverable": true, "error": {} })),
            vec![],
        ),
        (
            "copilot",
            "errorOccurred",
            copilot(
                json!({ "recoverable": false, "error": { "message": "no quota", "name": "E" } }),
            ),
            vec![failed("no quota")],
        ),
        (
            "copilot",
            "sessionEnd",
            copilot(json!({ "reason": "user_exit" })),
            vec![closed()],
        ),
        (
            "copilot",
            "sessionEnd",
            copilot(json!({ "reason": "complete" })),
            vec![done(), closed()],
        ),
        (
            "kiro",
            "SessionStart",
            kiro(json!({})),
            vec![LiveNews::Opened],
        ),
        (
            "kiro",
            "UserPromptSubmit",
            kiro(json!({ "prompt": "Fix the cart" })),
            vec![asked("Fix the cart")],
        ),
        ("kiro", "Stop", kiro(json!({})), vec![done()]),
        ("kiro", "SessionEnd", kiro(json!({})), vec![closed()]),
        (
            "opencode",
            "afterFileEdit",
            kiro(json!({ "file": file })),
            vec![edited()],
        ),
        (
            "opencode",
            "PermissionReplied",
            kiro(json!({})),
            vec![LiveNews::GoesOn],
        ),
        (
            "opencode",
            "StopFailure",
            kiro(json!({ "error": { "message": "no key" } })),
            vec![failed("no key")],
        ),
        (
            "gemini",
            "BeforeAgent",
            kiro(json!({ "prompt": "Fix the cart" })),
            vec![asked("Fix the cart")],
        ),
        (
            "gemini",
            "Notification",
            kiro(json!({ "notification_type": "ToolPermission", "message": "Run npm test?" })),
            vec![LiveNews::NeedsUser {
                what: Some("Run npm test?".into()),
            }],
        ),
        (
            "gemini",
            "AfterAgent",
            kiro(json!({ "prompt": "Fix the cart" })),
            vec![done()],
        ),
    ];
    for (platform, event, input, news) in cases {
        let reports = project.reports(platform, event, input);
        let heard: Vec<_> = reports.iter().map(|report| report.news.clone()).collect();
        assert_eq!(heard, news, "{platform} {event}");
        for report in reports {
            assert_eq!(report.agent, platform);
            assert_eq!(report.project, project.name(), "{platform} {event}");
        }
    }

    // Kiro has the prompt in a variable.
    let mut around = around(&project.dir());
    around.prompt = Some("Fix the cart\nplease".into());
    let input = kiro(json!({ "cwd": project.dir() }));
    let reports = reports("kiro", "UserPromptSubmit", &input, &around);
    assert_eq!(reports[0].news, asked("Fix the cart"));
}

/// The input of a hook as Antigravity CLI 1.6.4 sends it for the chat `chat` in
/// the main chat `v1`.
fn agy_in(chat: &str, more: Value) -> Value {
    let mut input = json!({
        "conversationId": chat,
        "rootConversationId": "v1",
        "transcriptPath": format!("/home/me/.gemini/antigravity-cli/brain/{chat}/transcript.jsonl"),
    });
    for (name, value) in more.as_object().unwrap() {
        input[name] = value.clone();
    }
    input
}

#[test]
fn a_subagent_of_antigravity_is_a_part_of_its_chat() {
    let project = Project::new();
    let ask = json!({ "lastUserInput": "Fix the cart" });
    let reports = project.reports("agy", "PreInvocation", agy_in("v1", ask));
    assert_eq!((reports.len(), &*reports[0].session), (1, "v1"));
    let transcript = reports[0].transcript.as_deref().unwrap();
    assert!(transcript.ends_with("/v1/transcript.jsonl"));

    for (event, more) in [
        ("SessionStart", json!({})),
        ("PreInvocation", json!({ "lastUserInput": "" })),
        ("Stop", json!({ "fullyIdle": true })),
        (
            "Stop",
            json!({ "terminationReason": "ERROR", "error": "x" }),
        ),
    ] {
        let reports = project.reports("agy", event, agy_in("sub", more));
        assert_eq!(reports, [], "{event}");
    }
    let call = json!({ "name": "write_file", "args": { "Path": "src/cart.rs" } });
    let edit = agy_in("sub", json!({ "toolCall": call }));
    let reports = project.reports("agy", "PostToolUse", edit);
    assert_eq!((reports.len(), &*reports[0].session), (1, "v1"));
    let file = LiveNews::Edited {
        file: "src/cart.rs".into(),
    };
    assert_eq!(reports[0].news, file);
    assert_eq!(reports[0].transcript, None, "the chat has its own");
}

/// The input of a hook as Grok Build sends it in a terminal: the names that Claude
/// Code has are added to some of its own.
fn grok(more: Value) -> Value {
    let mut input = json!({
        "sessionId": "g1",
        "session_id": "g1",
        "workspaceRoot": "/home/me/work",
        "timestamp": "2026-12-24T05:00:00Z",
        "transcriptPath": "/home/me/.grok/sessions/g1.jsonl",
        "transcript_path": "/home/me/.grok/sessions/g1.jsonl",
        "promptId": "t1",
    });
    let more = more.as_object().unwrap().clone();
    input.as_object_mut().unwrap().extend(more);
    input
}

#[test]
fn grok_build_says_in_a_terminal_what_it_is_doing() {
    let project = Project::new();
    let file = project.dir().join("src/cart.rs");
    let edit = json!({ "tool_name": "search_replace", "tool_input": { "file_path": file } });
    let edited = LiveNews::Edited {
        file: "src/cart.rs".into(),
    };
    let with_result = |result: Value| {
        let mut input = edit.clone();
        input["toolResult"] = result;
        input
    };
    let task = |kind: &str| json!({ "id": "b1", "type": kind, "status": "running" });
    let stop = |more: Value| {
        let mut input = json!({ "reason": "end_turn", "backgroundTasks": [] });
        let more = more.as_object().unwrap().clone();
        input.as_object_mut().unwrap().extend(more);
        input
    };
    let ran = |n: usize| {
        let tasks = vec![task("shell"); n];
        stop(json!({ "backgroundTasks": tasks }))
    };
    for (event, more, news) in [
        (
            "SessionStart",
            json!({ "source": "startup" }),
            Some(LiveNews::Opened),
        ),
        (
            "UserPromptSubmit",
            json!({ "prompt": "Fix the cart" }),
            Some(asked("Fix the cart")),
        ),
        ("PostToolUse", edit.clone(), Some(edited.clone())),
        (
            "PostToolUse",
            with_result(json!({ "type": "SearchReplace", "EditsApplied": {} })),
            Some(edited.clone()),
        ),
        // It is only a text if it is long.
        (
            "PostToolUse",
            with_result(json!("{\"type\":\"SearchReplace\",\"Edi")),
            Some(edited.clone()),
        ),
        (
            "PostToolUse",
            with_result(json!({ "type": "SearchReplace", "NoMatchesFound": {} })),
            None,
        ),
        ("Stop", stop(json!({})), Some(done())),
        (
            "Stop",
            ran(1),
            Some(LiveNews::Finished {
                note: Some("1 task still runs in the background".into()),
            }),
        ),
        (
            "Stop",
            stop(json!({ "backgroundTasks": [task("subagent")] })),
            Some(LiveNews::LeftToOthers {
                who: "1 subagent still works".into(),
            }),
        ),
        // When the chat is closed.
        ("Stop", stop(json!({ "reason": "session_end" })), None),
        (
            "StopFailure",
            json!({ "error": "rate_limit", "errorDetails": "Try again at 5" }),
            Some(failed("Try again at 5")),
        ),
        (
            "StopFailure",
            json!({ "error": "server_error" }),
            Some(failed("server_error")),
        ),
        (
            "StopCancelled",
            json!({ "reason": "user_interrupt", "cancelledBy": "user" }),
            Some(LiveNews::Stopped),
        ),
        (
            "StopCancelled",
            json!({ "reason": "permission_rejected", "cancelledBy": "user" }),
            Some(LiveNews::Stopped),
        ),
        (
            "StopCancelled",
            json!({ "reason": "max_turns", "cancelledBy": "runtime" }),
            Some(failed(LIMIT)),
        ),
        (
            "StopCancelled",
            json!({ "reason": "no_progress", "cancelledBy": "runtime" }),
            Some(failed("it made no progress")),
        ),
        ("SessionEnd", json!({ "reason": "quit" }), Some(closed())),
        // For these it runs the hooks of the app and of Claude Code.
        ("afterFileEdit", edit.clone(), None),
        (
            "Notification",
            json!({ "message": "It needs your permission" }),
            None,
        ),
    ] {
        let reports = project.reports("cursor", event, grok(more.clone()));
        let heard: Vec<_> = reports.iter().map(|report| report.news.clone()).collect();
        assert_eq!(heard, Vec::from_iter(news), "{event} {more}");
        for report in reports {
            let of = (&*report.agent, &*report.session, report.turn.as_deref());
            assert_eq!(of, ("cursor", "g1", Some("t1")), "{event}");
        }

        // A subagent has a chat of its own.
        let mut more = more;
        more["subagentType"] = json!("explore");
        assert_eq!(project.reports("cursor", event, grok(more)), [], "{event}");
    }

    // The hooks of Claude Code tell the same.
    for (event, more, news) in [
        (
            "session-init",
            json!({ "prompt": "Fix it" }),
            asked("Fix it"),
        ),
        ("file-edit", edit.clone(), edited.clone()),
        ("summarize", stop(json!({})), done()),
    ] {
        let reports = project.reports("claude", event, grok(more));
        assert_eq!((reports.len(), &*reports[0].agent), (1, "cursor"));
        assert_eq!(reports[0].news, news);
    }
    let failed = with_result(json!({ "type": "SearchReplace", "NoMatchesFound": {} }));
    assert_eq!(project.reports("claude", "file-edit", grok(failed)), []);

    // It also gives itself prompts, which do not always look like that.
    for (id, task) in [
        ("0199-ab", Some("Look at the result".to_owned())),
        ("workflow-completed-1-2", None),
        ("notifications-0199", None),
        ("scheduler-fired-0199", None),
    ] {
        let input = grok(json!({ "promptId": id, "prompt": "Look at the result" }));
        for (platform, event) in [("cursor", "UserPromptSubmit"), ("claude", "session-init")] {
            let reports = project.reports(platform, event, input.clone());
            let news = LiveNews::Asked { task: task.clone() };
            assert_eq!(reports[0].news, news, "{id}");
        }
    }
}

#[test]
fn a_hook_gets_the_answer_that_its_tool_wants() {
    for (platform, event, answer_) in [
        ("cursor", "beforeSubmitPrompt", r#"{"continue":true}"#),
        ("cursor", "stop", "{}"),
        ("cursor", "Stop", "{}"),
        ("cursor", "UserPromptSubmit", "{}"),
        ("agy", "Stop", r#"{"decision":"stop"}"#),
        ("agy", "PreInvocation", "{}"),
        ("agy", "PostToolUse", "{}"),
        // Kiro shows its agent what a hook prints.
        ("kiro", "UserPromptSubmit", ""),
        ("claude", "Notification", ""),
        ("codex", "Stop", ""),
        ("copilot", "agentStop", ""),
    ] {
        assert_eq!(answer(platform, event), answer_, "{platform} {event}");
    }
    assert!(is_only_live("SessionEnd") && is_only_live("Stop"));
    assert!(!is_only_live("summarize") && !is_only_live("context"));
}

#[test]
fn grok_build_and_copilot_also_run_the_hooks_of_claude_code() {
    let project = Project::new();
    let time = "2026-12-24T05:00:00Z";
    for (more, agent) in [
        (json!({}), "claude"),
        (json!({ "cursor_version": "3.9.1" }), "cursor"),
        // In a terminal, it says the time as well.
        (
            json!({ "timestamp": time, "workspaceRoot": "/work" }),
            "cursor",
        ),
        (json!({ "timestamp": time }), "copilot"),
    ] {
        let reports = project.reports("claude", "context", claude("SessionStart", more));
        assert_eq!(reports[0].agent, agent);
    }
    let mut around = around(&project.dir());
    around.ancestors[2].name = "copilot".into();
    let input = claude("SessionStart", json!({ "cwd": project.dir() }));
    let from_copilot = reports("claude", "context", &input, &around);
    assert_eq!(from_copilot[0].agent, "copilot");
    assert_eq!(
        reports("antigravity", "SessionStart", &input, &around)[0].agent,
        "agy"
    );
}

#[test]
fn outside_a_project_only_the_status_is_kept() {
    let elsewhere = tempfile::tempdir().unwrap();
    git(elsewhere.path(), &["init", "-q", "-b", "secret-plan"]);
    let dir = full_path(elsewhere.path());
    if TrazConfig::of_folder(&dir).project_of(&dir).is_some() {
        return; // The folder for temporary files is in a project itself.
    }
    let tell = |event: &str, more: Value| {
        let mut input = claude(event, more);
        input["cwd"] = json!(dir);
        reports("claude", event, &input, &around(&dir))
    };
    for (event, more, news) in [
        ("SessionStart", json!({}), Some(LiveNews::Opened)),
        (
            "UserPromptSubmit",
            json!({ "prompt": "Buy the company" }),
            Some(LiveNews::Asked { task: None }),
        ),
        (
            "file-edit",
            json!({ "tool_input": { "file_path": dir.join("plan.md") } }),
            None,
        ),
        (
            "Notification",
            json!({ "message": "permission to buy" }),
            Some(LiveNews::NeedsUser { what: None }),
        ),
        ("Stop", json!({ "background_tasks": [{}] }), Some(done())),
        (
            "StopFailure",
            json!({ "error": "no money" }),
            Some(LiveNews::Failed { why: None }),
        ),
        ("SessionEnd", json!({}), Some(closed())),
    ] {
        let reports = tell(event, more);
        assert_eq!(reports.first().map(|r| r.news.clone()), news, "{event}");
        for report in reports {
            assert_eq!((report.project, report.branch), (None, None));
            assert_eq!(report.workspace, Some(dir.display().to_string()));
            assert!(report.process.is_some());
        }
    }
}

#[test]
fn a_project_or_the_computer_can_say_no() {
    let project = Project::new();
    let input = || claude("SessionStart", json!({}));
    assert_eq!(project.reports("claude", "context", input()).len(), 1);
    let own = project.dir().join(".traz").join("config.toml");
    fs::write(&own, "live_agents = false\n").unwrap();
    assert_eq!(project.reports("claude", "context", input()), []);
    fs::remove_file(own).unwrap();

    let of_computer = project.store().with_file_name("config.toml");
    fs::create_dir_all(of_computer.parent().unwrap()).unwrap();
    fs::write(of_computer, "live_agents = false\n").unwrap();
    assert_eq!(project.reports("claude", "context", input()), []);
}

#[test]
fn no_secret_is_kept() {
    let project = Project::new();
    let key = concat!("AK", "IAIOSFODNN7EXAMPLE");
    let told = [
        project.news(
            "codex",
            "UserPromptSubmit",
            codex("", json!({ "prompt": format!("Use {key} now") })),
        ),
        project.news(
            "codex",
            "PermissionRequest",
            codex(
                "",
                json!({ "tool_input": { "command": format!("aws --key {key}") } }),
            ),
        ),
        project.news(
            "claude",
            "StopFailure",
            claude("", json!({ "error": format!("bad key {key}") })),
        ),
        project.news(
            "claude",
            "Notification",
            claude("", json!({ "message": format!("permission for {key}") })),
        ),
    ];
    for news in told {
        let news = format!("{news:?}");
        assert!(news.contains("[REDACTED]") && !news.contains(key), "{news}");
    }
    let long = "x".repeat(5_000);
    let news = project.news(
        "codex",
        "UserPromptSubmit",
        codex("", json!({ "prompt": long })),
    );
    let LiveNews::Asked { task: Some(task) } = news else {
        panic!("{news:?}");
    };
    assert_eq!(task.chars().count(), MAX_LIVE_TASK);
}

#[test]
fn what_only_the_user_knows_to_be_a_secret_is_not_kept_either() {
    let project = Project::new();
    let settings = "secret_patterns = ['HOOK-[0-9]{8}']\n";
    fs::write(project.dir().join(".traz/config.toml"), settings).unwrap();
    let ask = codex("", json!({ "prompt": "Renew HOOK-12345678" }));
    let news = project.news("codex", "UserPromptSubmit", ask);
    assert_eq!(news, asked("Renew [REDACTED]"));
}

#[test]
fn the_program_of_the_agent_is_the_nearest_that_is_no_shell() {
    let chain = |names: &[&str]| -> Vec<Process> {
        let programs = names.iter().enumerate();
        programs
            .map(|(n, name)| program(n as u32 + 2, name))
            .collect()
    };
    for (names, found) in [
        // Codex on Windows, as npm installs it.
        (&["powershell", "codex", "node", "sh"][..], Some("codex")),
        (&["cmd", "agy", "pwsh"], Some("agy")),
        (&["sh", "node", "zsh", "login"], Some("node")),
        (
            &["cursor helper (plugin)", "cursor"],
            Some("cursor helper (plugin)"),
        ),
        // The agent has ended before its hook.
        (&["sh", "systemd", "systemd"], None),
        (&["sh", "init(ubuntu)", "init"], None),
        (&["sh", "relay(12)", "sessionleader", "init"], None),
        (&["sh", "sessionleader", "init"], None),
        (&["bash"], None),
        (&[], None),
    ] {
        let chain = chain(names);
        let agent = agent_process(&chain);
        assert_eq!(
            agent.map(|process| process.name.as_str()),
            found,
            "{names:?}"
        );
    }

    // The first program of a container takes the hook over, whatever it is, unless
    // it is the agent.
    for (first, is_agent) in [("sleep", false), ("node", false), ("claude", true)] {
        let chain = [program(7, "sh"), program(1, first)];
        assert_eq!(agent_process(&chain).is_some(), is_agent, "{first}");
    }

    // Without an id of the chat, the program stands for it.
    let project = Project::new();
    let input = json!({ "cwd": project.dir() });
    let mut around = around(&project.dir());
    let without_id = reports("kiro", "SessionStart", &input, &around);
    assert_eq!(without_id[0].session, "p10:at 10");
    around.ancestors.clear();
    assert_eq!(reports("kiro", "SessionStart", &input, &around), []);
}

#[test]
fn an_agent_in_another_worktree_is_on_its_branch() {
    let project = Project::new();
    git(
        &project.dir(),
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    git(
        &project.dir(),
        &["worktree", "add", "-q", ".trees/pay", "-b", "feat/pay"],
    );
    let tree = project.dir().join(".trees").join("pay");
    let edit =
        json!({ "cwd": tree, "tool_input": { "file_path": tree.join("src").join("pay.rs") } });
    let reports = project.reports("claude", "file-edit", claude("PostToolUse", edit));
    let report = &reports[0];
    assert_eq!(report.branch.as_deref(), Some("feat/pay"));
    assert_eq!(report.project, project.name(), "the memory is the same");
    let file = LiveNews::Edited {
        file: "src/pay.rs".into(),
    };
    assert_eq!(report.news, file);

    // Git can also write the way to it from there, as for submodules.
    fs::write(tree.join(".git"), "gitdir: ../../.git/worktrees/pay\n").unwrap();
    let input = claude("SessionStart", json!({ "cwd": tree }));
    let reports = project.reports("claude", "context", input);
    assert_eq!(reports[0].branch.as_deref(), Some("feat/pay"));

    git(&tree, &["checkout", "-q", "--detach"]);
    let input = claude("SessionStart", json!({ "cwd": tree }));
    assert_eq!(project.reports("claude", "context", input)[0].branch, None);

    // Seen from a folder inside, it is the same project.
    let config = TrazConfig::of_folder(&project.dir());
    for dir in [project.dir().join("src"), tree] {
        assert_eq!(project_of(&config, &dir), project.name());
    }
}

#[test]
fn a_worktree_beside_the_project_belongs_to_it() {
    let project = Project::new();
    git(
        &project.dir(),
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let elsewhere = tempfile::tempdir().unwrap();
    let tree = full_path(elsewhere.path()).join("pay");
    let path = tree.to_str().unwrap();
    git(
        &project.dir(),
        &["worktree", "add", "-q", path, "-b", "feat/pay"],
    );
    let inside = tree.join("src");
    fs::create_dir(&inside).unwrap();
    // Here, `$TRAZ_DB` or a folder around it can have a say.
    if TrazConfig::of_folder(&tree).project_of(&tree).is_some() {
        return;
    }
    let start = claude(
        "UserPromptSubmit",
        json!({ "cwd": inside, "prompt": "Pay" }),
    );
    let reports = |start: &Value| project.reports("claude", "session-init", start.clone());
    let report = &reports(&start)[0];
    assert_eq!(report.project, project.name());
    assert_eq!(report.branch.as_deref(), Some("feat/pay"));
    assert_eq!(report.workspace.as_deref(), inside.to_str());
    assert_eq!(report.news, asked("Pay"));
    let config = TrazConfig::of_folder(&inside);
    assert_eq!(project_of(&config, &inside), project.name());

    // The project has a say there, too.
    let settings = project.dir().join(".traz").join("config.toml");
    fs::write(&settings, "live_agents = false\n").unwrap();
    assert_eq!(reports(&start), []);
    fs::remove_file(settings).unwrap();

    // A memory of its own comes first.
    fs::create_dir(tree.join(".traz")).unwrap();
    assert_eq!(reports(&start)[0].project.as_deref(), Some(path));
    let config = TrazConfig::of_folder(&inside);
    assert_eq!(project_of(&config, &inside).as_deref(), Some(path));

    // Without a memory in the first one, it belongs to nothing.
    fs::remove_dir(tree.join(".traz")).unwrap();
    fs::remove_dir(project.dir().join(".traz")).unwrap();
    assert_eq!(reports(&start)[0].project, None);
}

#[test]
fn a_repository_can_keep_its_branches_in_a_table() {
    let dir = tempfile::tempdir().unwrap();
    let mut init = Command::new("git");
    init.args(["init", "-q", "--ref-format=reftable", "-b", "feat/pay"]);
    let made = init.current_dir(dir.path()).output().unwrap();
    // Git before 2.45 has only files for them.
    if made.status.success() {
        let git = dir.path().join(".git");
        let branch = branch_in(dir.path(), &git);
        assert_eq!(branch.as_deref(), Some("feat/pay"));
    }
}

#[cfg(windows)]
#[test]
fn a_folder_is_always_written_the_same_way() {
    let project = Project::new();
    let dir = project.dir().display().to_string();
    assert!(!dir.starts_with(r"\\?\"), "{dir}");
    let slashes = dir.replace('\\', "/");
    for written in [
        slashes.to_lowercase(),
        format!("{slashes}/"),
        format!("/{slashes}"),
    ] {
        let input = json!({ "conversation_id": "c1", "workspace_roots": [written] });
        let around = around(Path::new(r"C:\"));
        let reports = reports("cursor", "sessionStart", &input, &around);
        assert_eq!(reports[0].workspace, Some(dir.clone()));
        assert_eq!(reports[0].project, Some(dir.clone()));
    }
}

#[test]
fn cursor_without_a_folder_works_nowhere() {
    let project = Project::new();
    let input = json!({ "conversation_id": "c1", "workspace_roots": [] });
    let around = around(&project.dir());
    let heard = heard("cursor", "sessionStart", &input, &around);
    let heard = heard.expect("it is an agent all the same");
    let report = &heard.reports[0];
    assert_eq!((&report.workspace, &report.project), (&None, &None));
    assert_eq!(heard.project, None);

    // Not even in a project that the hook itself runs in.
    let config = |dir: &Path| TrazConfig {
        db_path: Path::new("/work/shop/.traz/traz.db").to_path_buf(),
        live_db: Some("live.db".into()),
        shared_dir: None,
        ..TrazConfig::of_folder(dir)
    };
    let around = Around { config, ..around };
    let heard = super::heard("cursor", "sessionStart", &input, &around).unwrap();
    assert_eq!((heard.project, &heard.reports[0].project), (None, &None));
}

/// What a hook of Claude Code in the chat `session` has to say, whose process is
/// the one that runs the tests: it is there.
fn heard_in(project: &Project, session: &str, event: &str, more: Value) -> Heard {
    let mut input = claude("", more);
    input["session_id"] = json!(session);
    input["cwd"] = json!(project.dir());
    let mut around = around(&project.dir());
    around.ancestors = vec![process::find(std::process::id()).unwrap()];
    heard("claude-code", event, &input, &around).unwrap()
}

#[tokio::test]
async fn an_agent_hears_who_else_works_in_its_project() {
    let project = Project::new();
    let ask = |task: &str| json!({ "prompt": task });
    let me = heard_in(&project, "me", "session-init", ask("Fix the cart"));
    assert_eq!(me.others_at_work().await.unwrap(), None);
    assert!(!project.store().exists(), "asking makes no file");
    me.keep().await.unwrap();
    assert_eq!(me.others_at_work().await.unwrap(), None);

    let other = heard_in(&project, "other", "session-init", ask("Take the payment"));
    other.keep().await.unwrap();
    let file = project.dir().join("src/cart.rs");
    let edit = json!({ "tool_name": "Edit", "tool_input": { "file_path": file } });
    let edit = heard_in(&project, "other", "file-edit", edit);
    edit.keep().await.unwrap();
    // One in another project, one that has nothing to do, and one that is done.
    let store = LiveStore::open(&project.store()).await.unwrap();
    let elsewhere = LiveReport {
        project: Some("/work/other".into()),
        ..LiveReport::new("codex", "elsewhere", asked("Secret plan"))
    };
    store.report(&elsewhere).await.unwrap();
    for (session, news) in [
        ("idle", vec![LiveNews::Opened]),
        ("done", vec![asked("Write docs"), done()]),
    ] {
        for news in news {
            let report = LiveReport {
                project: project.name(),
                ..LiveReport::new("cursor", session, news)
            };
            store.report(&report).await.unwrap();
        }
    }
    let text = me.others_at_work().await.unwrap().unwrap();
    let pid = std::process::id();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "--- OTHER AGENTS AT WORK IN THIS PROJECT ---");
    assert!(lines[1].starts_with("- Claude Code: running for "));
    let rest = format!(", \"Take the payment\", branch feat/cart, PID {pid}, changed src/cart.rs");
    assert!(lines[1].ends_with(&rest), "{text}");
    assert!(lines[2].contains("their tasks are not yours"), "{text}");
    assert!(text.ends_with("now.\n\n") && lines.len() == 4, "{text}");

    // Not more than an agent can take in.
    for n in 1..=6 {
        let more = heard_in(&project, &format!("more {n}"), "session-init", ask("More"));
        more.keep().await.unwrap();
    }
    let text = me.others_at_work().await.unwrap().unwrap();
    assert_eq!(text.matches("\n- Claude Code: ").count(), 5, "{text}");
    assert!(text.contains("\n- and 2 more\n"), "{text}");

    // Outside of a project, nobody works beside it.
    let alone = Heard {
        project: None,
        ..me
    };
    assert_eq!(alone.others_at_work().await.unwrap(), None);
}

#[test]
fn an_agent_is_not_told_about_itself() {
    let agent = |name: &str, pid: u32| LiveAgent {
        process: Some(program(pid, name).into()),
        ..busy(name, Path::new("chat"), None)
    };
    let mut done = agent("cursor", 40);
    done.status = LiveStatus::Completed;
    let elsewhere = LiveAgent {
        project: Some("/other".into()),
        ..agent("cursor", 50)
    };
    let mut agents = vec![
        agent("claude-code", 10),
        agent("codex", 30),
        done,
        elsewhere,
    ];
    let others = |agents: &[LiveAgent], me: &[Process]| {
        let others = others_among(agents, "/work", me, Utc::now());
        let names = others.lines.iter().map(|line| line.split(':').next());
        let names: Vec<_> = names.map(|name| name.unwrap().to_owned()).collect();
        (names.join(", "), others.maybe_me)
    };
    let me = [program(20, "bash"), program(10, "claude")];
    assert_eq!(others(&agents, &me), ("Codex".into(), false));
    // Codex was started by Claude Code, and asks.
    let codex = [program(30, "codex"), program(20, "bash"), me[1].clone()];
    assert_eq!(others(&agents, &codex), ("Claude Code".into(), false));
    // A person asks.
    assert_eq!(others(&agents, &[]), ("Claude Code, Codex".into(), false));
    // Two chats of one program: who knows which of them asks.
    agents.push(agent("claude-code", 10));
    let all = "Claude Code, Codex, Claude Code";
    assert_eq!(others(&agents, &me), (all.into(), true));
}

/// The files say more about where it is in the way.
#[test]
fn a_long_task_does_not_hide_the_files_of_another_agent() {
    let mut agent = busy("codex", Path::new("chat"), None);
    agent.task = Some("Fix the cart. ".repeat(20));
    agent.files = vec!["src/cart.rs".into()];
    let others = others_among(&[agent], "/work", &[], Utc::now());
    let line = &others.lines[0];
    assert!(
        line.len() < 160 && line.ends_with(", changed src/cart.rs"),
        "{line}"
    );
}

#[test]
fn an_agent_is_described_for_others() {
    let mut agent = busy("codex", Path::new("chat"), None);
    let now = agent.updated_at + TimeDelta::seconds(75);
    assert_eq!(
        describe(&agent, now),
        "Codex: running for 1m 15s, \"Fix the cart\""
    );
    agent.files = (1..=7).map(|n| format!("{n}.rs")).collect();
    agent.detail = Some("still busy in the background".into());
    agent.task = None;
    assert_eq!(
        describe(&agent, now),
        "Codex: running for 1m 15s (still busy in the background), \
         changed 7.rs, 6.rs, 5.rs, 4.rs, 3.rs and 2 more"
    );
}

#[test]
fn a_chat_goes_on_with_the_command_of_its_agent() {
    let command = |agent: &str, session: &str| {
        let report = LiveReport::new(agent, session, LiveNews::Opened);
        resume_command(&LiveAgent::new(&report))
    };
    for (agent, wanted) in [
        ("claude", Some("claude --resume 1a-2b")),
        ("codex", Some("codex resume 1a-2b")),
        ("agy", Some("agy --conversation 1a-2b")),
        ("opencode", Some("opencode --session 1a-2b")),
        ("cursor", None),
        ("aider", None),
    ] {
        assert_eq!(command(agent, "1a-2b").as_deref(), wanted, "{agent}");
    }
    assert!(command("opencode", "ses_0a1b").is_some());
    // Somebody copies it into a shell.
    for session in ["a; calc", "--dangerous", "$(calc)", "p12:7", "run:77-1"] {
        assert_eq!(command("claude", session), None, "{session}");
    }
}

/// The line that Claude Code writes when the user stops it.
fn interrupted(at: &str) -> String {
    let content = json!([{ "type": "text", "text": "[Request interrupted by user]" }]);
    let line = json!({ "type": "user", "timestamp": at, "message": { "content": content } });
    format!("{line}\n")
}

/// A line of Codex 0.177.3 on how a turn went.
fn turn(at: &str, turn: &str, mut payload: Value) -> String {
    payload["turn_id"] = json!(turn);
    let line = json!({ "timestamp": at, "type": "event_msg", "payload": payload });
    format!("{line}\n")
}

fn busy(agent: &str, chat: &Path, turn: Option<&str>) -> LiveAgent {
    let report = LiveReport {
        at: "2026-12-24T12:00:00Z".parse().unwrap(),
        turn: turn.map(str::to_owned),
        project: Some("/work".into()),
        transcript: Some(chat.display().to_string()),
        ..LiveReport::new(agent, "s1", asked("Fix the cart"))
    };
    let mut agent = LiveAgent::new(&report);
    agent.hear(&report);
    agent
}

#[test]
fn a_chat_says_that_the_user_stopped_claude_code() {
    let dir = tempfile::tempdir().unwrap();
    let chat = dir.path().join("chat.jsonl");
    let claude = busy("claude", &chat, None);
    assert_eq!(outcome(&claude), None, "there is no file");
    fs::write(&chat, interrupted("2026-12-24T11:59:59Z")).unwrap();
    assert_eq!(outcome(&claude), None, "that was the task before");
    fs::write(&chat, interrupted("2026-12-24T12:03:00Z")).unwrap();
    let end = outcome(&claude).unwrap();
    assert_eq!(end.news, LiveNews::Stopped);
    assert_eq!(
        end.at,
        "2026-12-24T12:03:00Z".parse::<DateTime<Utc>>().unwrap()
    );
    // The same words in the chat of another agent mean nothing.
    assert_eq!(outcome(&busy("cursor", &chat, None)), None);
    let mut ended = claude.clone();
    ended.hear(&end);
    assert_eq!(outcome(&ended), None);
}

#[test]
fn a_chat_says_how_a_turn_of_codex_ended() {
    let dir = tempfile::tempdir().unwrap();
    let chat = dir.path().join("rollout.jsonl");
    let error = json!({
        "message": "{\"type\": \"error\", \"error\": {\"message\": \"made to fail\"}}",
        "codex_error_info": "other",
    });
    let at = "2026-12-24T12:00:09Z";
    let start = turn(at, "t2", json!({ "type": "task_started" }));
    for (end, news) in [
        (
            json!({ "type": "task_complete", "last_agent_message": "Done." }),
            Some(done()),
        ),
        (
            json!({ "type": "task_complete", "error": error }),
            Some(failed("made to fail")),
        ),
        (
            json!({ "type": "turn_aborted", "reason": "interrupted" }),
            Some(LiveNews::Stopped),
        ),
        (
            json!({ "type": "agent_message", "message": "\"task_complete\"" }),
            None,
        ),
    ] {
        let quote = json!({ "type": "agent_message", "message": "\"task_complete\"" });
        let text = [
            start.clone(),
            turn(at, "t2", end.clone()),
            turn(at, "t2", quote),
        ];
        fs::write(&chat, text.concat()).unwrap();
        let of_turn = |turn| outcome(&busy("codex", &chat, turn)).map(|report| report.news);
        assert_eq!(of_turn(Some("t2")), news, "{end}");
        assert_eq!(of_turn(None), news, "by the time: {end}");
        assert_eq!(of_turn(Some("t3")), None, "of another turn: {end}");
    }
}

#[tokio::test]
async fn codex_can_end_before_its_hooks_have_said_anything() {
    let project = Project::new();
    let chat = project.dir().join("rollout.jsonl");
    let start = Utc::now() - TimeDelta::seconds(2);
    let at = |ms| (start + TimeDelta::milliseconds(ms)).to_rfc3339();
    // The first two parts of the first message are not from the user.
    let context = json!({ "timestamp": at(0), "type": "response_item", "payload": {
        "type": "message", "role": "user",
        "content": [{ "type": "input_text", "text": "# AGENTS.md instructions" }],
    } });
    let prompt = turn(
        &at(100),
        "t1",
        json!({ "type": "item_completed", "item": { "type": "UserMessage", "content": [
            { "type": "image" },
            { "type": "text", "text": "Add a cart\nwith a total" },
        ] } }),
    );
    let error = json!({ "message": "{\"error\": {\"message\": \"usage limit\"}}" });
    let end = turn(
        &at(150),
        "t1",
        json!({ "type": "task_complete", "error": error }),
    );
    fs::write(&chat, format!("{context}\n{prompt}{end}")).unwrap();

    let store = LiveStore::open(&project.store()).await.unwrap();
    let close = |cwd: &Path, session: &str| {
        let mut input = codex("SessionEnd", json!({ "cwd": cwd, "transcript_path": chat }));
        input["session_id"] = json!(session);
        heard("codex", "SessionEnd", &input, &around(&project.dir())).unwrap()
    };
    close(&project.dir(), "s1").keep().await.unwrap();
    // The hook that says that the chat was opened can be faster.
    let opened = LiveReport {
        project: project.name(),
        ..LiveReport::new("codex", "s2", LiveNews::Opened)
    };
    store.report(&opened).await.unwrap();
    close(&project.dir(), "s2").keep().await.unwrap();
    let all = store.agents().await.unwrap();
    assert_eq!(all.len(), 2);
    for agent in &all {
        assert_eq!(agent.task.as_deref(), Some("Add a cart"));
        assert_eq!(agent.status, LiveStatus::Failed);
        assert_eq!(agent.detail.as_deref(), Some("usage limit"));
        assert!(!agent.is_open());
        assert_eq!(
            agent.duration(Utc::now()),
            Some(TimeDelta::milliseconds(50))
        );
    }

    // One that was opened only to read it had no task.
    let mut late = close(&project.dir(), "s3");
    late.reports[0].at += TimeDelta::seconds(9);
    late.keep().await.unwrap();
    assert_eq!(store.agents().await.unwrap().len(), 2);
    // And outside of a project, nobody asked for the words to be kept.
    let elsewhere = tempfile::tempdir().unwrap();
    let mut outside = close(elsewhere.path(), "s4");
    outside.store = project.store();
    outside.keep().await.unwrap();
    let all = store.agents().await.unwrap();
    let agent = all.iter().find(|agent| agent.session == "s4").unwrap();
    assert_eq!((agent.status, &agent.task), (LiveStatus::Failed, &None));
    assert_eq!(agent.detail, None);
}

#[tokio::test]
async fn a_task_whose_program_is_gone_is_stale() {
    let project = Project::new();
    let store = LiveStore::open(&project.store()).await.unwrap();
    // The program that runs the tests, and another one that had its number before.
    let running = LiveProcess::from(process::find(std::process::id()).unwrap());
    let mut gone = running.clone();
    gone.started.push('0');
    for (session, process, news) in [
        ("crashed", &gone, asked("a")),
        ("finished", &gone, asked("b")),
        ("empty", &gone, LiveNews::Opened),
        ("busy", &running, asked("c")),
        ("open", &running, LiveNews::Opened),
    ] {
        let report = LiveReport {
            process: Some(process.clone()),
            ..LiveReport::new("kiro", session, news)
        };
        store.report(&report).await.unwrap();
    }
    store
        .report(&LiveReport::new("kiro", "finished", done()))
        .await
        .unwrap();

    for _ in 0..2 {
        let mut agents = agents(&store).await.unwrap();
        agents.sort_by(|a, b| a.session.cmp(&b.session));
        let states: Vec<_> = agents
            .iter()
            .map(|agent| (agent.session.as_str(), agent.status, agent.is_open()))
            .collect();
        assert_eq!(
            states,
            [
                ("busy", LiveStatus::Running, true),
                ("crashed", LiveStatus::Stale, false),
                ("finished", LiveStatus::Completed, false),
                ("open", LiveStatus::Idle, true),
            ]
        );
        assert_eq!(
            store.agents().await.unwrap().len(),
            4,
            "it is kept like that"
        );
    }
    let all = store.agents().await.unwrap();
    let ancestors = [Process {
        pid: running.pid,
        name: "claude".into(),
        started: running.started.clone(),
    }];
    let mine: Vec<_> = all
        .iter()
        .filter(|agent| is_mine(agent, &ancestors))
        .collect();
    assert_eq!(mine.len(), 2);
}

#[tokio::test]
async fn an_agent_is_looked_after() {
    let dir = tempfile::tempdir().unwrap();
    let chat = dir.path().join("chat.jsonl");
    fs::write(&chat, "{}\n").unwrap();
    let written: DateTime<Utc> = "2026-12-24T12:10:00Z".parse().unwrap();
    let file = fs::File::options().write(true).open(&chat).unwrap();
    file.set_modified(written.into()).unwrap();
    let waiting = |asked_at: DateTime<Utc>| {
        let mut agent = busy("claude", &chat, None);
        let report = LiveReport {
            at: asked_at,
            ..LiveReport::new("claude", "s1", LiveNews::NeedsUser { what: None })
        };
        agent.hear(&report);
        agent
    };
    // The chat goes on after the question was answered.
    let now = written + TimeDelta::seconds(5);
    let mut agent = waiting(written - TimeDelta::seconds(1));
    assert!(look_after(&mut agent, Life::Running, now).await);
    assert_eq!(agent.status, LiveStatus::Waiting);
    let mut agent = waiting(written - TimeDelta::seconds(3));
    assert!(look_after(&mut agent, Life::Running, now).await);
    assert_eq!(agent.status, LiveStatus::Running);

    // How it ended counts, even if its program is gone since.
    let mut agent = busy("claude", &chat, None);
    fs::write(&chat, interrupted("2026-12-24T12:03:00Z")).unwrap();
    assert!(look_after(&mut agent, Life::Gone, now).await);
    assert_eq!(
        (agent.status, agent.is_open()),
        (LiveStatus::Stopped, false)
    );
    assert_eq!(agent.duration(now), Some(TimeDelta::minutes(3)));

    // A program that cannot be looked for is lost when it is silent for long.
    for (hours, is_open) in [(11, true), (13, false)] {
        let mut agent = busy("kiro", &dir.path().join("none"), None);
        let now = agent.updated_at + TimeDelta::hours(hours);
        assert!(look_after(&mut agent, Life::Unknown, now).await);
        assert_eq!(agent.is_open(), is_open);
        assert_eq!(agent.is_busy(), is_open);
    }

    // The last sign of one that crashed is from a hook or from its chat.
    fs::write(&chat, "{}\n").unwrap();
    for (seconds, last) in [(-60, 0), (60, 60)] {
        let after = |seconds: i64| written + TimeDelta::seconds(seconds);
        file.set_modified(after(seconds).into()).unwrap();
        let mut agent = waiting(written);
        assert!(look_after(&mut agent, Life::Gone, after(3_600)).await);
        assert_eq!(agent.status, LiveStatus::Stale);
        assert_eq!(agent.task_ended_at, Some(after(last)));
    }
}

#[tokio::test]
async fn what_claude_code_writes_about_itself_counts() {
    let home = tempfile::tempdir().unwrap();
    let chat = home.path().join("projects").join("-work").join("s1.jsonl");
    let own = home.path().join("sessions").join("4711.json");
    for file in [&chat, &own] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
    }
    let end = "2026-12-24T12:00:10Z";
    let then: DateTime<Utc> = end.parse().unwrap();
    let (running, gone) = (Life::Running, Life::Gone);
    for (is_interrupted, status, life, expected) in [
        // Another prompt was in the queue when the user stopped it.
        (true, Some("busy"), running, LiveStatus::Running),
        (true, Some("busy"), gone, LiveStatus::Stale),
        (true, None, running, LiveStatus::Stopped),
        // Nothing is in the chat if it had not begun to answer.
        (false, Some("idle"), running, LiveStatus::Stopped),
        (false, Some("idle"), gone, LiveStatus::Stopped),
        (false, None, running, LiveStatus::Running),
        (false, None, gone, LiveStatus::Stale),
    ] {
        let said = match is_interrupted {
            true => interrupted(end),
            false => "{}\n".to_owned(),
        };
        fs::write(&chat, said).unwrap();
        let _ = fs::remove_file(&own);
        if let Some(status) = status {
            let since = then.timestamp_millis();
            let word = json!({ "sessionId": "s1", "status": status, "statusUpdatedAt": since });
            fs::write(&own, word.to_string()).unwrap();
        }
        let mut agent = busy("claude", &chat, None);
        agent.process = Some(LiveProcess {
            pid: 4711,
            started: "1".into(),
        });
        // The hook for the end can be late, but not if the program is gone.
        let now = then + TimeDelta::seconds(if life == gone { 1 } else { 50 });
        assert!(look_after(&mut agent, life, now).await);
        let case = format!("{is_interrupted} {status:?} {life:?}");
        assert_eq!(agent.status, expected, "{case}");
        assert_eq!(agent.is_open(), life == Life::Running, "{case}");
        if expected == LiveStatus::Stopped {
            assert_eq!(agent.task_ended_at, Some(then), "{case}");
        }
    }
}

/// An agent that asked something at noon, and whose chat was written to for the
/// last time before.
fn asking(agent: &str, chat: &Path) -> LiveAgent {
    let mut agent = busy(agent, chat, None);
    let noon: DateTime<Utc> = "2026-12-24T12:00:00Z".parse().unwrap();
    let file = fs::File::options().append(true).open(chat).unwrap();
    let before = noon - TimeDelta::seconds(9);
    file.set_modified(before.into()).unwrap();
    agent.hear(&LiveReport {
        at: noon,
        ..LiveReport::new(&agent.agent, "s1", LiveNews::NeedsUser { what: None })
    });
    agent
}

#[tokio::test]
async fn codex_says_in_its_chat_that_the_user_has_answered() {
    let dir = tempfile::tempdir().unwrap();
    let chat = dir.path().join("rollout.jsonl");
    // While Codex has the file open, Windows shows the time of an older line.
    let line = |at: &str| {
        let payload = json!({ "type": "function_call_output", "output": "ok" });
        json!({ "timestamp": at, "type": "response_item", "payload": payload })
    };
    let now = "2026-12-24T12:01:00Z".parse().unwrap();
    for (last, status) in [
        ("2026-12-24T12:00:01.900Z", LiveStatus::Waiting),
        ("2026-12-24T12:00:02.100Z", LiveStatus::Running),
    ] {
        let first = line("2026-12-24T11:59:00Z");
        fs::write(&chat, format!("{first}\n{}\n", line(last))).unwrap();
        let mut agent = asking("codex", &chat);
        assert!(look_after(&mut agent, Life::Running, now).await);
        assert_eq!(agent.status, status, "{last}");
    }
    // That is also its last sign.
    let mut agent = asking("codex", &chat);
    assert!(look_after(&mut agent, Life::Gone, now).await);
    let last = "2026-12-24T12:00:02.100Z".parse().unwrap();
    assert_eq!(agent.task_ended_at, Some(last));
}

#[test]
fn a_command_that_it_may_run_is_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let chat = dir.path().join("rollout.jsonl");
    fs::write(&chat, "{}\n").unwrap();
    let mut agent = asking("codex", &chat);
    agent.process = process::find(std::process::id()).map(LiveProcess::from);
    let mut shell = process::tests::waiting();
    let children = process::children(std::process::id());
    let started = children.iter().find(|child| child.pid == shell.id());
    let started = started.expect("it runs").since;
    // On Unix, the test starts no shell.
    let is_shell = LAUNCHERS.contains(&started_name(&children, shell.id()));
    let second = TimeDelta::seconds(1);
    for (asked_at, now, answered) in [
        (started - second * 9, started + second * 4, true),
        // It could be a hook for the question.
        (started - second * 9, started + second * 2, false),
        (started, started + second * 9, false),
    ] {
        agent.updated_at = asked_at;
        // Other tests can start a shell as well, but later.
        let at = answered_at(&agent, None, now).filter(|at| *at <= started);
        let expected = (answered && is_shell).then_some(started);
        assert_eq!(at, expected, "{asked_at} {now}");
    }
    drop(shell.stdin.take());
    shell.wait().unwrap();
}

fn started_name(children: &[process::Child], pid: u32) -> &str {
    let child = children.iter().find(|child| child.pid == pid);
    child.map_or("", |child| &child.name)
}
