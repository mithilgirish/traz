//! What a shell can tell about coding agents that have no hooks: that a command
//! starts one, and how it ended (see [`traz_core::live`]). Warp and others do it
//! the same way, with the functions that a shell calls before and after a command.
//!
//! For agents with hooks it adds the exit code, and that they run before they say
//! so themselves. The shell never waits for traz.

use std::env;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use chrono::Utc;
use traz_core::live::MAX_LIVE_TASK;
use traz_core::redact::{REDACTED, sanitize_text};
use traz_core::{LiveNews, LiveProcess, LiveReport, TrazConfig};
use traz_db::LiveStore;

use crate::hooks::first_line;
use crate::live::{LAUNCHERS, Place};
use crate::process;

/// The coding agents that a command can start, by the name that `traz setup` has
/// for them, if it knows them, and the programs and packages that start them.
const AGENTS: [(&str, &[&str]); 17] = [
    ("claude", &["claude", "claude-code"]),
    ("codex", &["codex"]),
    ("cursor", &["cursor-agent", "grok"]),
    ("agy", &["agy"]),
    ("gemini", &["gemini", "gemini-cli"]),
    ("opencode", &["opencode", "opencode-ai"]),
    ("copilot", &["copilot"]),
    ("kiro", &["kiro-cli"]),
    ("aider", &["aider", "aider-chat"]),
    ("amp", &["amp"]),
    ("auggie", &["auggie"]),
    ("cline", &["cline"]),
    ("crush", &["crush"]),
    ("droid", &["droid"]),
    ("goose", &["goose"]),
    ("kilo", &["kilo", "kilocode"]),
    ("qwen", &["qwen", "qwen-code"]),
];

/// What some of them do besides working on a task, as the first argument.
const NO_WORK: [&str; 40] = [
    "acp",
    "agents",
    "app-server",
    "auth",
    "completion",
    "completions",
    "config",
    "configure",
    "daemon",
    "debug",
    "doctor",
    "export",
    "extensions",
    "features",
    "help",
    "hook",
    "hooks",
    "import",
    "info",
    "install",
    "login",
    "logout",
    "logs",
    "mcp",
    "mcp-server",
    "models",
    "plugin",
    "plugins",
    "serve",
    "sessions",
    "settings",
    "setup-token",
    "skills",
    "stats",
    "uninstall",
    "update",
    "upgrade",
    "usage",
    "version",
    "whoami",
];

/// The same for `grok`. `grok agent` is what an editor starts.
const NO_WORK_OF_GROK: [&str; 8] = [
    "agent",
    "cloud",
    "dashboard",
    "inspect",
    "memory",
    "setup",
    "worktree",
    "wrap",
];

/// Programs that start others, and the words between them and the other.
const STARTERS: [&str; 34] = [
    "&",
    "sudo",
    "doas",
    "env",
    "command",
    "exec",
    "nohup",
    "time",
    "nice",
    "winpty",
    "caffeinate",
    "npx",
    "npm",
    "pnpm",
    "pnpx",
    "yarn",
    "bun",
    "bunx",
    "deno",
    "uv",
    "uvx",
    "pipx",
    "mise",
    "op",
    "doppler",
    "dotenv",
    "python",
    "python3",
    "py",
    "node",
    "x",
    "dlx",
    "run",
    "tool",
];

/// The commands that change the folder.
const CD: [&str; 5] = ["cd", "chdir", "pushd", "set-location", "sl"];

/// An agent that a command starts.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Started {
    agent: &'static str,
    /// The part of the command that starts it. See [`Self::shown`].
    command: String,
    /// The folder that the command changes to before.
    dir: Option<PathBuf>,
}

impl Started {
    /// The command in one line and without secrets.
    fn shown(&self) -> String {
        first_line(&sanitize_text(&self.command), MAX_LIVE_TASK)
    }
}

/// A word of a command, without its quotes, and where it is.
struct Word {
    text: String,
    start: usize,
    end: usize,
}

/// The parts of a command that run one after the other, in words. This is what
/// all shells have in common, and enough to find the name of a program.
fn parts(command: &str) -> Vec<Vec<Word>> {
    let mut parts = vec![Vec::new()];
    let mut word: Option<Word> = None;
    let mut quote = None;
    let mut chars = command.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, next)| *next);
        let end = at + c.len_utf8();
        let is_break = matches!(c, ';' | '|' | '\n') || (c == '(' && word.is_none());
        // `2>&1`, and `& "C:\Program Files\claude.exe"` in PowerShell.
        let is_call = c == '&' && next != Some('&') && word.is_none();
        if quote.is_none() && (c.is_whitespace() || is_break || (c == '&' && !is_call)) {
            let is_redirection = c == '&' && word.as_ref().is_some_and(|w| w.text.ends_with('>'));
            if !is_redirection {
                let part = parts.last_mut().expect("there is always one");
                part.extend(word.take());
                if (is_break || c == '&') && !part.is_empty() {
                    parts.push(Vec::new());
                }
                continue;
            }
        }
        let word = word.get_or_insert(Word {
            text: String::new(),
            start: at,
            end,
        });
        word.end = end;
        match c {
            '\'' | '"' if quote == Some(c) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(c),
            // Windows has it in paths.
            '\\' if quote != Some('\'') && next.is_some_and(|c| " \"'\\$`&;|".contains(c)) => {
                if let Some((at, c)) = chars.next() {
                    word.text.push(c);
                    word.end = at + c.len_utf8();
                }
            }
            c => word.text.push(c),
        }
    }
    let part = parts.last_mut().expect("there is always one");
    part.extend(word);
    parts
}

/// The name of the program or package in `word`: `@openai/codex@latest` and
/// `C:\bin\codex.cmd` are both `codex`.
fn program_name(word: &str) -> String {
    // In "(claude)", it is the end of the part.
    let word = word.trim_end_matches(')');
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let name = name.split('@').next().unwrap_or(name).to_lowercase();
    let ends = [".exe", ".cmd", ".bat", ".ps1"];
    let short = ends.iter().find_map(|end| name.strip_suffix(end));
    short.map(str::to_owned).unwrap_or(name)
}

/// The agent that `command` starts, if it starts one to work.
fn started_by(command: &str) -> Option<Started> {
    let mut dir: Option<PathBuf> = None;
    for part in parts(command) {
        let is_assignment = |word: &&Word| {
            let name = word.text.split_once('=').map_or("", |(name, _)| name);
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        let mut words = part.iter().peekable();
        while words
            .next_if(|word| {
                let text = word.text.as_str();
                is_assignment(word) || text.starts_with('-') || STARTERS.contains(&text)
            })
            .is_some()
        {}
        let Some(program) = words.next() else {
            continue;
        };
        let name = program_name(&program.text);
        let mut arguments = words.map(|word| word.text.as_str());
        if CD.contains(&name.as_str()) {
            if let Some(to) = arguments.find(|argument| !argument.starts_with('-')) {
                dir = Some(dir.unwrap_or_default().join(from_home(to)));
            }
            continue;
        }
        let arguments: Vec<&str> = arguments.collect();
        let first = arguments.iter().find(|argument| !argument.starts_with('-'));
        let known = AGENTS
            .iter()
            .find(|(_, names)| names.contains(&name.as_str()));
        let agent = match (known, name.as_str(), first) {
            (Some(("goose", _)), _, Some(&("session" | "run" | "web"))) => "goose",
            // There is another program of this name, for databases.
            (Some(("goose", _)), ..) => continue,
            // What Grok Build does besides that, and the others do not.
            (Some(("cursor", _)), "grok", Some(&first)) if NO_WORK_OF_GROK.contains(&first) => {
                continue;
            }
            (Some((agent, _)), ..) => agent,
            (None, "cursor", Some(&"agent")) => "cursor",
            _ => continue,
        };
        let only_says =
            |argument: &&str| matches!(*argument, "--help" | "-h" | "--version" | "-v" | "-V");
        if first.is_some_and(|first| NO_WORK.contains(first)) || arguments.iter().any(only_says) {
            continue;
        }
        let from = part.iter().position(|word| word.start == program.start)?;
        return Some(Started {
            agent,
            command: without_values(command, &part[from..]),
            dir,
        });
    }
    None
}

/// `~/work` with the home folder in it.
fn from_home(dir: &str) -> PathBuf {
    match (dir.strip_prefix('~'), crate::setup::home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(dir),
    }
}

/// The part of a command that `words` are, without the values of options like
/// `--api-key`.
fn without_values(command: &str, words: &[Word]) -> String {
    let is_secret = |option: &str| {
        let option = option.to_lowercase();
        let names = ["key", "token", "secret", "password", "passwd", "credential"];
        option.starts_with('-') && names.iter().any(|name| option.contains(name))
    };
    let mut text = String::new();
    let mut is_value_of_secret = false;
    for word in words {
        if !text.is_empty() {
            text.push(' ');
        }
        let raw = &command[word.start..word.end];
        let has_value = raw.split_once('=').filter(|(option, _)| is_secret(option));
        match has_value {
            _ if is_value_of_secret && !word.text.starts_with('-') => text.push_str(REDACTED),
            Some((option, _)) => text.push_str(&format!("{option}={REDACTED}")),
            None => text.push_str(raw),
        }
        is_value_of_secret = has_value.is_none() && is_secret(&word.text);
    }
    text
}

/// Take in what the shell says in the environment: `traz hook shell start` and
/// `traz hook shell end`.
pub async fn hear(event: &str) -> Result<()> {
    let variable = |name| env::var(name).ok().filter(|value| !value.trim().is_empty());
    let Some(run) = variable("TRAZ_RUN") else {
        return Ok(());
    };
    // The agent can have deleted the folder, and has ended all the same.
    let dir = env::current_dir().unwrap_or_default();
    match event {
        "start" => {
            let command = variable("TRAZ_COMMAND").unwrap_or_default();
            let shell = variable("TRAZ_SHELL_PID").and_then(|pid| process::find(pid.parse().ok()?));
            if let Some(shell) = shell.as_ref().filter(|_| variable("TRAZ_AGAIN").is_some()) {
                // By then, the store knows about a command that ended at once.
                std::thread::sleep(Duration::from_secs(1));
                let started = process::children(shell.pid);
                if !can_be_an_agent(started.iter().map(|child| child.name.as_str())) {
                    return Ok(());
                }
            }
            let shell = shell.map(LiveProcess::from);
            let started = start(&run, &command, &dir, shell, TrazConfig::of_folder);
            if let Some((store, report)) = started {
                LiveStore::open(&store).await?.report(&report).await?;
            }
        }
        "end" => {
            // The agent can have started in another folder.
            let store = TrazConfig::of_folder(&dir).live_db;
            let exit_code = variable("TRAZ_EXIT").and_then(|code| code.parse().ok());
            if let Some(store) = store.filter(|store| store.exists()) {
                let store = LiveStore::open(&store).await?;
                store.run_ended(&run, exit_code, Utc::now()).await?;
            }
        }
        _ => bail!("a shell says only \"start\" and \"end\""),
    }
    Ok(())
}

/// Whether `running`, the programs that a shell has started, are or could start an
/// agent. If there is none, nobody knows: a shell on Windows can have others in
/// between.
fn can_be_an_agent<'a>(running: impl Iterator<Item = &'a str>) -> bool {
    let mut running = running.filter(|name| *name != "traz").peekable();
    running.peek().is_none()
        || running.any(|name| {
            // `python3.12`
            let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
            // Node calls itself like this on Linux.
            name == "mainthread"
                || is_agent(name)
                || STARTERS.contains(&name)
                || LAUNCHERS.contains(&name)
        })
}

/// Whether a program of this name is a coding agent.
pub(crate) fn is_agent(program: &str) -> bool {
    AGENTS.iter().any(|(_, names)| names.contains(&program))
}

/// What there is to say about a command that a shell runs in `dir`, and the store
/// that it belongs in.
fn start(
    run: &str,
    command: &str,
    dir: &Path,
    shell: Option<LiveProcess>,
    config: fn(&Path) -> TrazConfig,
) -> Option<(PathBuf, LiveReport)> {
    let started = started_by(command)?;
    let dir = match &started.dir {
        Some(to) => dir.join(to),
        None => dir.to_path_buf(),
    };
    let place = Place::of(Some(&dir), config)?;
    let task = Some(started.shown());
    let news = place.fits(LiveNews::Asked { task })?;
    let report = LiveReport {
        process: shell,
        ..place.put_in(LiveReport::from_shell(started.agent, run, news))
    };
    Some((place.store, report))
}

/// `text`, which has its quotes doubled, as a text in PowerShell. That reads what a
/// program prints in an old code page, which has other letters or none for `ü`.
fn in_ascii(text: &str) -> String {
    let mut parts = String::from("('");
    for c in text.chars() {
        if c.is_ascii() {
            parts.push(c);
            continue;
        }
        for unit in c.encode_utf16(&mut [0; 2]) {
            parts.push_str(&format!("' + [char]0x{unit:x} + '"));
        }
    }
    parts + "')"
}

/// A shell that traz has a script for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
    PowerShell,
}

impl Shell {
    pub const ALL: [Shell; 4] = [Shell::Zsh, Shell::Bash, Shell::Fish, Shell::PowerShell];

    /// The name that `traz shell-hook` takes.
    pub fn name(self) -> &'static str {
        match self {
            Shell::Zsh => "zsh",
            Shell::Bash => "bash",
            Shell::Fish => "fish",
            Shell::PowerShell => "powershell",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim().to_lowercase();
        let name = if name == "pwsh" { "powershell" } else { &name };
        Self::ALL.into_iter().find(|shell| shell.name() == name)
    }

    /// The file that the shell reads when it starts.
    pub fn file(self) -> &'static str {
        match self {
            Shell::Zsh => "~/.zshrc",
            Shell::Bash => "~/.bashrc",
            Shell::Fish => "~/.config/fish/config.fish",
            Shell::PowerShell => "$PROFILE",
        }
    }

    /// The line for that file, with which the shell runs what `traz <command>` prints
    /// for it. `command` is `shell-hook` or `completions`.
    pub fn line(self, command: &str) -> String {
        let print = format!("traz {command} {}", self.name());
        match self {
            Shell::Zsh | Shell::Bash => format!("eval \"$({print})\""),
            Shell::Fish => format!("{print} | source"),
            Shell::PowerShell => format!("{print} | Out-String | Invoke-Expression"),
        }
    }

    /// For instructions: the shell with its file, and the line for `command` below.
    pub fn place(self, command: &str) -> String {
        let (name, file, line) = (self.name(), self.file(), self.line(command));
        format!("\n  {name:<11} {file}\n              {line}\n")
    }

    /// What this line runs: the functions that tell `traz_bin` about agents.
    pub fn script(self, traz_bin: &Path) -> String {
        let bin = traz_bin.display().to_string();
        let (script, bin) = match self {
            Shell::PowerShell => (include_str!("shell/traz.ps1"), bin.replace('\'', "''")),
            // Git for Windows takes both, but only one of them everywhere.
            _ if cfg!(windows) => (self.posix_script(), bin.replace('\\', "/")),
            _ => (self.posix_script(), bin),
        };
        let bin = match self {
            Shell::PowerShell => in_ascii(&bin),
            Shell::Fish => format!("'{}'", bin.replace('\\', r"\\").replace('\'', r"\'")),
            Shell::Zsh | Shell::Bash => format!("'{}'", bin.replace('\'', r"'\''")),
        };
        script
            .replace("\r\n", "\n")
            .replace("__TRAZ__", &bin)
            .replace("__AGENTS__", &self.agents())
    }

    fn posix_script(self) -> &'static str {
        match self {
            Shell::Zsh => include_str!("shell/traz.zsh"),
            Shell::Bash => include_str!("shell/traz.bash"),
            _ => include_str!("shell/traz.fish"),
        }
    }

    /// A pattern for the commands that can start an agent, so that traz is not
    /// started for every other one. Which of them do is up to [`started_by`].
    fn agents(self) -> String {
        let names = AGENTS.iter().flat_map(|(_, names)| names.iter().copied());
        let names: Vec<_> = names.chain(["cursor"]).collect();
        let names = names.join("|");
        match self {
            // The syntax of `grep -E`.
            Shell::Zsh | Shell::Bash => {
                format!(r#"(^|[[:space:]"/&;|(])({names})([[:space:]"@.&;|)]|$)"#)
            }
            Shell::Fish => format!(r#"(^|[\s"/&;|(])({names})([\s"@.&;|)]|$)"#),
            Shell::PowerShell => format!(r#"(^|[\s"/\\&;|(])({names})([\s"@.&;|)]|$)"#),
        }
    }
}

#[cfg(test)]
mod tests;
