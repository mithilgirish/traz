use super::*;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn an_agent_is_found_in_a_command() {
    for (command, agent, shown) in [
        ("claude", "claude", "claude"),
        (
            "  codex exec 'Fix the cart'  ",
            "codex",
            "codex exec 'Fix the cart'",
        ),
        (
            "/opt/bin/claude --resume",
            "claude",
            "/opt/bin/claude --resume",
        ),
        (
            r#"& "C:\Program Files\claude.exe" -p "a; b""#,
            "claude",
            r#""C:\Program Files\claude.exe" -p "a; b""#,
        ),
        (r"C:\bin\codex.cmd", "codex", r"C:\bin\codex.cmd"),
        (
            "FOO=1 sudo env BAR='2 3' aider --yes",
            "aider",
            "aider --yes",
        ),
        (
            "npx -y @openai/codex@latest",
            "codex",
            "@openai/codex@latest",
        ),
        (
            "npm exec -- @google/gemini-cli",
            "gemini",
            "@google/gemini-cli",
        ),
        ("uv tool run aider-chat", "aider", "aider-chat"),
        ("python -m aider", "aider", "aider"),
        (
            "git pull && claude \"go on\" | tee log.txt",
            "claude",
            "claude \"go on\"",
        ),
        ("(opencode)", "opencode", "opencode)"),
        (
            "claude -p \"$(cat a.md)\" 2>&1",
            "claude",
            "claude -p \"$(cat a.md)\" 2>&1",
        ),
        (
            "claude \"update the readme\"",
            "claude",
            "claude \"update the readme\"",
        ),
        (
            "cursor agent --print hi",
            "cursor",
            "cursor agent --print hi",
        ),
        ("cursor-agent", "cursor", "cursor-agent"),
        ("grok", "cursor", "grok"),
        ("grok -p \"fix it\"", "cursor", "grok -p \"fix it\""),
        ("grok --resume", "cursor", "grok --resume"),
        ("goose session", "goose", "goose session"),
        ("claude 'first\nsecond'", "claude", "claude 'first"),
    ] {
        let started = started_by(command).unwrap_or_else(|| panic!("{command}"));
        assert_eq!(started.agent, agent, "{command}");
        assert_eq!(started.shown(), shown);
        assert_eq!(started.dir, None);
    }
    for command in [
        "",
        "ls claude",
        "cat claude.md",
        "cd claude",
        "brew install claude",
        "traz setup claude",
        "echo 'claude'",
        "claude mcp add traz",
        "claude --version",
        "codex login",
        "codex --help",
        "goose up",
        "goose",
        "cursor .",
        "grok inspect --json",
        "grok agent stdio",
        "grok worktree list",
        "grok mcp list",
        "npm install -g @openai/codex",
        "vim claude/codex",
        "claudette",
        "'",
        "\\",
    ] {
        assert_eq!(started_by(command), None, "{command}");
    }
}

#[test]
fn a_command_can_change_the_folder_first() {
    for (command, dir) in [
        ("cd shop && claude", Some(PathBuf::from("shop"))),
        (
            "cd shop; cd 'my cart'; claude",
            Some(Path::new("shop").join("my cart")),
        ),
        ("pushd -q shop && codex", Some(PathBuf::from("shop"))),
        ("claude && cd shop", None),
    ] {
        assert_eq!(started_by(command).unwrap().dir, dir, "{command}");
    }
    let home = crate::setup::home_dir().unwrap();
    assert_eq!(
        started_by("cd ~/shop && claude").unwrap().dir,
        Some(home.join("shop"))
    );
    assert_eq!(
        started_by("cd ~ && claude").unwrap().dir,
        Some(home.join(""))
    );
    assert_eq!(from_home("~other/shop"), PathBuf::from("~other/shop"));
}

#[test]
fn a_command_is_shown_without_secrets() {
    let key = concat!("AK", "IAIOSFODNN7EXAMPLE");
    for (command, shown) in [
        (
            "aider --api-key abc123 --yes",
            "aider --api-key [REDACTED] --yes",
        ),
        (
            "aider --openai-api-key=abc123",
            "aider --openai-api-key=[REDACTED]",
        ),
        ("aider --token 'a b'", "aider --token [REDACTED]"),
        ("aider --no-key --yes", "aider --no-key --yes"),
        ("OPENAI_API_KEY=abc123 aider", "aider"),
        (&format!("claude 'use {key}'"), "claude 'use [REDACTED]'"),
    ] {
        assert_eq!(started_by(command).unwrap().shown(), shown);
    }
}

#[test]
fn a_shell_reports_where_an_agent_starts() {
    fn config(dir: &Path) -> TrazConfig {
        TrazConfig {
            live_db: Some(PathBuf::from("live.db")),
            shared_dir: None,
            live_agents: !dir.ends_with("silent"),
            ..TrazConfig::of_folder(dir)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("shop").join(".traz")).unwrap();
    fs::create_dir_all(dir.path().join("silent")).unwrap();
    let shell = Some(LiveProcess {
        pid: 7,
        started: "1".into(),
    });
    let start = |command: &str| start("5-1", command, dir.path(), shell.clone(), config);
    let (store, report) = start("cd shop && aider --yes").unwrap();
    assert_eq!(store, PathBuf::from("live.db"));
    assert!(report.is_from_shell());
    assert_eq!(
        (report.agent.as_str(), report.run.as_deref()),
        ("aider", Some("5-1"))
    );
    assert_eq!(report.process, shell);
    let task = Some("aider --yes".to_owned());
    assert_eq!(report.news, LiveNews::Asked { task });
    assert!(report.project.is_some() && report.project == report.workspace);

    // What the settings of the project call a secret is not kept.
    let settings = dir.path().join("shop").join(".traz").join("config.toml");
    fs::write(settings, "secret_patterns = ['SHELL-[0-9]{8}']\n").unwrap();
    let long = format!("aider -m {}SHELL-12345678", "a".repeat(MAX_LIVE_TASK - 24));
    let (_, report) = start(&format!("cd shop && {long}")).unwrap();
    let task = Some(long.replace("SHELL-12345678", "[REDACTED]"));
    assert_eq!(report.news, LiveNews::Asked { task });

    if TrazConfig::of_folder(dir.path())
        .project_of(dir.path())
        .is_none()
    {
        // Elsewhere, nobody asked traz to remember what is done.
        let (_, report) = start("aider --yes").unwrap();
        assert_eq!(report.news, LiveNews::Asked { task: None });
        assert_eq!(report.project, None);
        assert!(report.workspace.is_some());
    }
    assert_eq!(start("cd silent && aider"), None);
    assert_eq!(start("ls"), None);
}

#[test]
fn every_shell_has_a_name_and_a_line() {
    for shell in Shell::ALL {
        assert_eq!(Shell::from_name(shell.name()), Some(shell));
        for command in ["shell-hook", "completions"] {
            let line = shell.line(command);
            assert!(line.contains(&format!("traz {command} {}", shell.name())));
        }
        assert!(shell.file().starts_with(['~', '$']));
        let script = shell.script(Path::new("/opt/it's/traz"));
        assert!(!script.contains("__TRAZ__") && !script.contains("__AGENTS__"));
        assert!(script.contains("traz agents") && !script.contains('\r'));
    }
    let script = Shell::PowerShell.script(Path::new("/it's/für 🦀/traz"));
    let path = "('/it''s/f' + [char]0xfc + 'r ' + [char]0xd83e + '' + [char]0xdd80 + '/traz')";
    assert!(script.is_ascii() && script.contains(path), "{script}");
    assert_eq!(Shell::from_name(" Pwsh"), Some(Shell::PowerShell));
    assert_eq!(Shell::from_name("cmd"), None);
}

/// A folder with a traz that writes down how it was called, and with an agent
/// `codex` that says what it was given and ends with 3.
struct Fake(tempfile::TempDir);

impl Fake {
    fn new() -> Self {
        let fake = Self(tempfile::tempdir().unwrap());
        fs::create_dir_all(fake.dir()).unwrap();
        fake.program(
            "codex",
            "echo \"agent $TRAZ_RUN.\"\nexit 3",
            "echo agent %TRAZ_RUN%.\r\nexit /b 3",
        );
        fake.program(
            "traz",
            "log=\"$(dirname \"$0\")/$$.new\"\n{ echo \"CALL=$*\"; env | grep ^TRAZ_; } >\"$log\"\nmv \"$log\" \"${log%.new}.call\"",
            "set name=%TRAZ_RUN%-%3\r\n(echo CALL=%*& set TRAZ_)>\"%~dp0%name%.new\"\r\n\
             ren \"%~dp0%name%.new\" \"%name%.call\"",
        );
        fake
    }

    /// The path has what makes trouble in a script.
    fn dir(&self) -> PathBuf {
        self.0
            .path()
            .join("it's a \"folder\" für €".replace('"', if cfg!(windows) { "" } else { "\"" }))
    }

    fn program(&self, name: &str, sh: &str, cmd: &str) {
        let file = self.dir().join(name);
        fs::write(&file, format!("#!/bin/sh\n{sh}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        if cfg!(windows) {
            fs::write(
                file.with_extension("cmd"),
                format!("@echo off\r\n{cmd}\r\n"),
            )
            .unwrap();
        }
    }

    /// The calls of traz, once there are so many: what it was called with, and
    /// the variables for it.
    fn calls(&self, expected: usize) -> Vec<BTreeMap<String, String>> {
        let start = Instant::now();
        loop {
            let files = fs::read_dir(self.dir()).unwrap().flatten();
            let files = files.filter(|file| file.path().extension().is_some_and(|e| e == "call"));
            let mut calls: Vec<BTreeMap<String, String>> = files
                .map(|file| {
                    let text = fs::read_to_string(file.path()).unwrap();
                    let pairs = text.lines().filter_map(|line| line.split_once('='));
                    pairs
                        .map(|(name, value)| (name.to_owned(), value.trim().to_owned()))
                        .collect()
                })
                .collect();
            if calls.len() >= expected || start.elapsed() > Duration::from_secs(20) {
                // They run at the same time. "end" is before "start".
                calls.sort_by(|a, b| {
                    (&a["TRAZ_RUN"], &b["CALL"]).cmp(&(&b["TRAZ_RUN"], &a["CALL"]))
                });
                assert_eq!(calls.len(), expected, "{calls:?}");
                return calls;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// What an interactive `shell` prints when `commands` are typed into it, after
    /// its hook.
    fn type_into(
        &self,
        shell: &Path,
        args: &[&str],
        kind: Shell,
        before: &str,
        commands: &str,
    ) -> String {
        let script = self.dir().join("hook");
        fs::write(&script, kind.script(&self.dir().join("traz"))).unwrap();
        let path = env::var_os("PATH").unwrap();
        let path = [self.dir()].into_iter().chain(env::split_paths(&path));
        let mut child = Command::new(shell)
            .args(args)
            .env("PATH", env::join_paths(path).unwrap())
            .env("HOME", self.0.path())
            .env_remove("TRAZ_RUN")
            .env_remove("PROMPT_COMMAND")
            .current_dir(self.dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        write!(input, "{before}\n. ./hook\n{commands}\nexit\n").unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
        assert!(!said.contains("TRAZ_RUN="), "{said}");
        said
    }
}

/// The bash of git on Windows: the first one there can be that of WSL.
fn bash() -> Option<PathBuf> {
    if cfg!(not(windows)) {
        return crate::setup::find_on_path("bash");
    }
    let git = Command::new("git").arg("--exec-path").output().ok()?;
    let inside = String::from_utf8(git.stdout).ok()?;
    let inside = PathBuf::from(inside.trim());
    let mut around = inside
        .ancestors()
        .map(|dir| dir.join("bin").join("bash.exe"));
    around.find(|bash| bash.is_file())
}

/// Checks what a shell says about `codex exec "Fix it"`, `codex` in a folder of
/// its own, and nothing about other commands.
fn says_what_codex_does(fake: &Fake, said: &str, shell_pid: &str) {
    let calls = fake.calls(4);
    let runs: Vec<&str> = said
        .lines()
        .filter_map(|line| line.strip_prefix("agent ")?.strip_suffix('.'))
        .collect();
    assert_eq!(runs.len(), 2, "{said}");
    assert!(!runs[0].is_empty() && runs[0] != runs[1], "{said}");
    for (calls, (run, command)) in calls
        .chunks(2)
        .zip(runs.iter().zip(["codex exec \"Fix it\"", "cd . && codex"]))
    {
        let [start, end] = calls else { panic!() };
        assert_eq!(start["CALL"], "hook shell start");
        assert_eq!(start["TRAZ_COMMAND"], command);
        assert_eq!(start["TRAZ_SHELL_PID"], shell_pid);
        assert_eq!(end["CALL"], "hook shell end");
        assert_eq!(end["TRAZ_EXIT"], "3");
        assert_eq!(
            (&start["TRAZ_RUN"], &end["TRAZ_RUN"]),
            (&run.to_string(), &run.to_string())
        );
    }
}

#[test]
fn bash_tells_about_agents() {
    let Some(bash) = bash() else { return };
    let version =
        "echo $((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1])); cat /proc/$$/winpid 2>/dev/null";
    let version = Command::new(&bash).args(["-c", version]).output().unwrap();
    let version = String::from_utf8(version.stdout).unwrap();
    let version = version.lines().next().unwrap().to_owned();
    let is_new = version.parse::<u32>().unwrap() >= 404;
    let args = ["--noprofile", "--norc", "-i"];
    // The prompt of the user stays, whether it is a text or a list.
    for own in [
        "PROMPT_COMMAND='echo \"own $?\"'; PS0='own PS0\n'",
        "PROMPT_COMMAND=('echo \"own $?\"' 'echo second'); PS0='own PS0\n'",
    ] {
        if own.contains("second") && version.parse::<u32>().unwrap() < 501 {
            continue;
        }
        let fake = Fake::new();
        let commands = "ls\necho \"none ${TRAZ_RUN-}.\"\ncodex exec \"Fix it\"\nsleep 1\ncd . && codex\n\
             env | grep TRAZ_RUN\nfalse\n\n. ./hook\necho \"pid $(cat /proc/$$/winpid 2>/dev/null || echo $$)\"";
        let said = fake.type_into(&bash, &args, Shell::Bash, own, commands);
        if !is_new {
            // The bash of macOS has no hook for this.
            assert_eq!(fake.calls(0).len(), 0);
            continue;
        }
        let said: Vec<&str> = said.lines().filter(|line| *line != "own PS0").collect();
        let said = said.join("\n");
        assert!(said.contains("none .\nown 0"), "{said}");
        assert_eq!(said.matches("own 3").count(), 2, "{said}");
        assert_eq!(said.contains("second"), own.contains("second"), "{said}");
        // Also after an empty line.
        assert_eq!(said.matches("own 1").count(), 3, "{said}");
        let pid = said.lines().find_map(|line| line.strip_prefix("pid "));
        says_what_codex_does(&fake, &said, pid.unwrap());
    }
}

#[test]
fn bash_says_when_its_history_does_not_have_the_command() {
    let Some(bash) = bash() else { return };
    let version = "echo $((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1]))";
    let version = Command::new(&bash).args(["-c", version]).output().unwrap();
    let version = String::from_utf8(version.stdout).unwrap();
    if version.trim().parse::<u32>().unwrap() < 404 {
        return;
    }
    let fake = Fake::new();
    // The usual setting of Ubuntu.
    let own = "HISTCONTROL=ignoreboth";
    let agent = "codex exec \"Fix it\"; sleep 1.1";
    let commands = format!("history -c\n{agent}\n sleep 1.1\n{agent}\nls\ncodex");
    let args = ["--noprofile", "--norc", "-i"];
    fake.type_into(&bash, &args, Shell::Bash, own, &commands);
    let calls = fake.calls(8);
    let starts = calls.iter().filter(|call| call["CALL"].ends_with("start"));
    let starts: Vec<(&str, &str)> = starts
        .map(|call| {
            let again = call.get("TRAZ_AGAIN").map_or("", String::as_str);
            (call["TRAZ_COMMAND"].as_str(), again)
        })
        .collect();
    let expected = [(agent, ""), (agent, "1"), (agent, "1"), ("codex", "")];
    assert_eq!(starts, expected);
}

#[test]
fn a_shell_that_runs_something_else_has_not_started_the_agent_again() {
    for (running, can_be) in [
        (&["codex"][..], true),
        (&["traz", "node"], true),
        (&["tee", "bash"], true),
        (&["python3.12"], true),
        (&["MainThread"], true),
        (&["ssh"], false),
        (&["vim", "traz"], false),
        // On Windows, there can be one in between that has ended.
        (&["traz"], true),
        (&[], true),
    ] {
        let names: Vec<String> = running.iter().map(|name| name.to_lowercase()).collect();
        let names = names.iter().map(String::as_str);
        assert_eq!(can_be_an_agent(names), can_be, "{running:?}");
    }
}

/// The program that runs the tests plays the hook, in a folder that it deletes.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_can_end_in_a_folder_that_is_gone() {
    const NAME: &str = "shell::tests::an_agent_can_end_in_a_folder_that_is_gone";
    if env::var_os("TRAZ_TEST_GONE").is_some() {
        fs::remove_dir(env::current_dir().unwrap()).unwrap();
        assert!(env::current_dir().is_err());
        return hear("end").await.unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("live.db");
    let gone = dir.path().join("gone");
    fs::create_dir(&gone).unwrap();
    let store = LiveStore::open(&file).await.unwrap();
    let report = LiveReport {
        at: Utc::now() - chrono::TimeDelta::minutes(5),
        ..LiveReport::from_shell("aider", "7-1", LiveNews::Asked { task: None })
    };
    store.report(&report).await.unwrap();
    let hook = Command::new(env::current_exe().unwrap())
        .args([NAME, "--exact"])
        .env("TRAZ_TEST_GONE", "1")
        .env("TRAZ_LIVE_DB", &file)
        .env("TRAZ_RUN", "7-1")
        .env("TRAZ_EXIT", "0")
        .current_dir(&gone)
        .output()
        .unwrap();
    assert!(hook.status.success() && !gone.exists(), "{hook:?}");
    let agents = store.agents().await.unwrap();
    assert_eq!(agents[0].exit_code, Some(0), "{agents:?}");
}

#[test]
fn bash_uses_bash_preexec_where_it_is() {
    let Some(bash) = bash() else { return };
    let fake = Fake::new();
    // What it does, in short: it calls the functions in two lists.
    let own = "bash_preexec_imported=defined\n\
         codex() { :; }; unset -f codex\n\
         typed() { for f in \"${preexec_functions[@]}\"; do $f \"$1\"; done; eval \"$1\"; local code=$?; \
         for f in \"${precmd_functions[@]}\"; do (exit $code); $f; done; }";
    let commands = "typed ls\ntyped 'codex exec \"Fix it\"'\nsleep 1\ntyped 'cd . && codex'\n\
         echo \"none ${TRAZ_RUN-}.\"\necho \"pid $(cat /proc/$$/winpid 2>/dev/null || echo $$)\"";
    let said = fake.type_into(
        &bash,
        &["--noprofile", "--norc", "-i"],
        Shell::Bash,
        own,
        commands,
    );
    assert!(said.contains("none ."), "{said}");
    let pid = said.lines().find_map(|line| line.strip_prefix("pid "));
    says_what_codex_does(&fake, &said, pid.unwrap());
}

#[test]
fn an_agent_that_starts_a_shell_goes_on() {
    let Some(bash) = bash() else { return };
    let fake = Fake::new();
    let own = "export TRAZ_RUN=7";
    let commands = "true\ncodex exec \"Fix it\"\necho \"outer $TRAZ_RUN.\"";
    let said = fake.type_into(
        &bash,
        &["--noprofile", "--norc", "-i"],
        Shell::Bash,
        own,
        commands,
    );
    if !said.contains("agent 7.") {
        assert!(said.contains("outer 7."), "{said}");
        let calls = fake.calls(2);
        assert!(
            calls.iter().all(|call| call["TRAZ_RUN"] != "7"),
            "{calls:?}"
        );
    }
}

#[test]
fn zsh_and_fish_tell_about_agents() {
    for (name, args, kind) in [
        ("zsh", &["-f", "-i"][..], Shell::Zsh),
        ("fish", &["--no-config", "-i"][..], Shell::Fish),
    ] {
        let Some(shell) = crate::setup::find_on_path(name) else {
            continue;
        };
        let fake = Fake::new();
        let pid = if kind == Shell::Fish {
            "$fish_pid"
        } else {
            "$$"
        };
        let commands = format!(
            "ls\necho \"none $TRAZ_RUN.\"\ncodex exec \"Fix it\"\nsleep 1\ncd . && codex\n\
             echo \"none $TRAZ_RUN.\"\necho \"pid {pid}\""
        );
        let said = fake.type_into(&shell, args, kind, "true", &commands);
        assert_eq!(said.matches("none .").count(), 2, "{said}");
        let pid = said.lines().find_map(|line| line.strip_prefix("pid "));
        says_what_codex_does(&fake, &said, pid.unwrap());
    }
}

/// What the PowerShells of this computer print when they run `script`, in the
/// folder of a [`Fake`] with its hook in `hook.ps1`.
fn in_powershell(script: &str, check: impl Fn(&Fake, &str)) {
    let mut names = vec!["pwsh"];
    if cfg!(windows) {
        names.push("powershell");
    }
    for name in names {
        let Some(shell) = crate::setup::find_on_path(name) else {
            continue;
        };
        let fake = Fake::new();
        let hook = fake.dir().join("hook.ps1");
        let traz = fake
            .dir()
            .join(if cfg!(windows) { "traz.cmd" } else { "traz" });
        fs::write(&hook, Shell::PowerShell.script(&traz)).unwrap();
        fs::write(fake.dir().join("test.ps1"), script).unwrap();
        let output = Command::new(&shell)
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                "test.ps1",
            ])
            .env_remove("TRAZ_RUN")
            .current_dir(fake.dir())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
        assert!(output.stderr.is_empty(), "{name}: {output:?}");
        check(&fake, &said);
    }
}

#[test]
fn powershell_tells_about_agents() {
    // The console calls these two around every command.
    let script = r#"
        $global:typed = 'Get-Date', 'codex exec "Fix it"', 'cd . && codex', '', 'bad'
        function global:PSConsoleHostReadLine { $global:typed[$global:n] }
        function global:prompt { "own $? $LASTEXITCODE" }
        . ./hook.ps1
        . ./hook.ps1
        foreach ($global:n in 0..4) {
            $line = PSConsoleHostReadLine
            "typed $line"
            if ($line -match 'codex') { ./codex; prompt; Start-Sleep 1 }
            elseif ($line -eq 'bad') { Get-Item ./nothing -ErrorAction SilentlyContinue; prompt }
            else { $null = 1; prompt }
            "none $env:TRAZ_RUN."
        }
        "pid $PID"
    "#;
    in_powershell(script, |fake, said| {
        assert_eq!(said.matches("none .").count(), 5, "{said}");
        assert_eq!(said.matches("own False 3").count(), 3, "{said}");
        let typed = said.matches("typed codex exec \"Fix it\"").count();
        assert_eq!(typed, 1, "{said}");
        let pid = said.lines().find_map(|line| line.strip_prefix("pid "));
        says_what_codex_does(fake, said, pid.unwrap());
    });
}

#[test]
fn powershell_tells_about_agents_under_a_prompt_that_came_later() {
    let script = r#"
        $global:typed = 'codex exec "Fix it"', 'cd . && codex', 'Get-Date'
        function global:PSConsoleHostReadLine { $global:typed[$global:n] }
        . ./hook.ps1
        function global:prompt { 'later' }
        foreach ($global:n in 0..2) {
            $line = PSConsoleHostReadLine
            if ($line -match 'codex') { ./codex; Start-Sleep 1 }
            prompt
        }
        "none $env:TRAZ_RUN."
        "pid $PID"
    "#;
    in_powershell(script, |fake, said| {
        assert!(said.contains("none .") && said.contains("later"), "{said}");
        let pid = said.lines().find_map(|line| line.strip_prefix("pid "));
        says_what_codex_does(fake, said, pid.unwrap());
    });
}
