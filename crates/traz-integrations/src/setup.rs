//! One-step setup for AI coding tools: find the ones installed, connect
//! each to traz's MCP server, add the project rules that tell its agent to
//! use traz, and install the hooks that say what it is doing (and for Claude
//! Code those that record its work).
//!
//! Every step is idempotent: running it again repairs what is missing or out
//! of date (for example after traz moved) and leaves the rest alone.

use crate::claude_settings::{Live, version_in};
use crate::settings_file::{is_plain_json, put_entry, traz_entry};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use traz_core::TrazConfig;

/// An AI coding tool traz can set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    ClaudeCode,
    Codex,
    /// Grok Build, which was called Cursor until November 30, 2026: the app, and
    /// the terminal tool `grok`, which reads the app's MCP servers.
    Cursor,
    Antigravity,
    GeminiCli,
    OpenCode,
    /// GitHub Copilot: its CLI, and Copilot in VS Code, which reads the same
    /// servers.
    Copilot,
    /// Kiro: the IDE and `kiro-cli`, which share their settings.
    Kiro,
    /// The agent of the Warp terminal.
    Warp,
}

impl Tool {
    /// Every tool, in the order they are set up and listed.
    pub const ALL: [Tool; 9] = [
        Tool::ClaudeCode,
        Tool::Codex,
        Tool::Cursor,
        Tool::Antigravity,
        Tool::GeminiCli,
        Tool::OpenCode,
        Tool::Copilot,
        Tool::Kiro,
        Tool::Warp,
    ];

    /// The tool's name, as people know it.
    pub fn name(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "Claude Code",
            Tool::Codex => "Codex",
            Tool::Cursor => "Grok Build",
            Tool::Antigravity => "Antigravity",
            Tool::GeminiCli => "Gemini CLI",
            Tool::OpenCode => "OpenCode",
            Tool::Copilot => "GitHub Copilot",
            Tool::Kiro => "Kiro",
            Tool::Warp => "Warp",
        }
    }

    /// The tool's name for somebody who may only know the one it had before.
    pub fn full_name(self) -> &'static str {
        match self {
            Tool::Cursor => "Grok Build (formerly Cursor)",
            tool => tool.name(),
        }
    }

    /// The name to use on the command line (`traz setup <name>`, `--tools`).
    pub fn command_name(self) -> &'static str {
        match self {
            Tool::Cursor => "grok",
            tool => tool.id(),
        }
    }

    /// The name by which traz keeps what belongs to the tool, such as its hooks. It
    /// never changes, and works on the command line, too.
    pub fn id(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "claude",
            Tool::Codex => "codex",
            Tool::Cursor => "cursor",
            Tool::Antigravity => "agy",
            Tool::GeminiCli => "gemini",
            Tool::OpenCode => "opencode",
            Tool::Copilot => "copilot",
            Tool::Kiro => "kiro",
            Tool::Warp => "warp",
        }
    }

    /// The tool for a command-line name, accepting common aliases.
    pub fn from_id(id: &str) -> Option<Tool> {
        Some(match id.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude-code" | "claudecode" => Tool::ClaudeCode,
            "codex" | "openai-codex" => Tool::Codex,
            "cursor" | "grok" | "grok-build" => Tool::Cursor,
            "agy" | "antigravity" => Tool::Antigravity,
            "gemini" | "gemini-cli" => Tool::GeminiCli,
            "opencode" => Tool::OpenCode,
            "copilot" | "copilot-cli" | "github-copilot" | "vscode" | "vs-code" => Tool::Copilot,
            "kiro" | "kiro-cli" => Tool::Kiro,
            "warp" => Tool::Warp,
            _ => return None,
        })
    }

    /// The tool that records events under `name`: one of its command-line
    /// names, or the name its MCP client sends, such as `codex-mcp-client`.
    pub fn from_client(name: &str) -> Option<Tool> {
        let name = name.split("-mcp-client").next().unwrap_or(name);
        let name = name.strip_suffix("-client").unwrap_or(name);
        let name = name.strip_suffix("-vscode").unwrap_or(name);
        Tool::from_id(name).or_else(|| match name.to_ascii_lowercase().as_str() {
            // `github-copilot-developer` is the CLI, and other editors put
            // their own name in front: `jetbrains-iu-copilot-intellij`.
            name if name.contains("copilot") => Some(Tool::Copilot),
            name if name.starts_with("visual-studio-code") => Some(Tool::Copilot),
            // Kiro's CLI grew out of Amazon Q's and still has its name.
            "q-dev-cli" => Some(Tool::Kiro),
            // In a terminal, Grok Build adds the name of the server:
            // `grok-shell-traz`.
            name if name == "grok-shell" || name.starts_with("grok-shell-") => Some(Tool::Cursor),
            // The rest is the build: `dev.warp.warp-stable`.
            name if name.starts_with("dev.warp.") => Some(Tool::Warp),
            _ => None,
        })
    }

    /// Tools traz still sets up by name (`traz setup gemini`,
    /// `--tools gemini`) but no longer finds and offers by itself.
    ///
    /// Google stopped serving Gemini CLI to Google AI Pro, Ultra and free
    /// users on June 18, 2026, in favour of the Antigravity CLI (`agy`). It
    /// still works with Gemini Code Assist Standard or Enterprise and paid
    /// API keys, so those users can still connect it.
    pub fn is_legacy(self) -> bool {
        matches!(self, Tool::GeminiCli)
    }

    /// The project file the tool's agent reads its instructions from.
    pub fn rules_file(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "CLAUDE.md",
            // Antigravity (the `agy` CLI and the app) reads GEMINI.md and
            // AGENTS.md from the working folder up to the repository root.
            Tool::Codex | Tool::OpenCode | Tool::Antigravity => "AGENTS.md",
            Tool::Copilot | Tool::Kiro | Tool::Warp => "AGENTS.md",
            // Its app still reads `.cursorrules`, but not for long, and `grok` in
            // a terminal never did.
            Tool::Cursor => "AGENTS.md",
            Tool::GeminiCli => "GEMINI.md",
        }
    }
}

/// Where setup looks and what it runs.
pub struct Env {
    /// The user's home directory.
    pub home: PathBuf,
    /// The project being set up (its repository root).
    pub project: PathBuf,
    /// The folder that setup runs in: the project, or a folder in it.
    pub folder: PathBuf,
    /// The traz binary the tools should start.
    pub traz_bin: PathBuf,
    /// Finds a command on the PATH.
    pub find_command: fn(&str) -> Option<PathBuf>,
    /// Reads an environment variable that names a folder.
    pub folder_variable: fn(&str) -> Option<PathBuf>,
    /// Whether the tools should say what they are doing (`traz agents`).
    pub wants_live: bool,
}

impl Env {
    /// The real environment: the home directory, `project`, this binary and
    /// the PATH.
    pub fn new(project: PathBuf) -> Result<Self> {
        Ok(Self {
            home: home_dir().context("Could not find your home directory")?,
            folder: std::env::current_dir().unwrap_or_else(|_| project.clone()),
            wants_live: TrazConfig::of_folder(&project).live_store().is_some(),
            project,
            traz_bin: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("traz")),
            find_command: find_on_path,
            folder_variable: |name| {
                std::env::var_os(name)
                    .filter(|folder| !folder.is_empty())
                    .map(PathBuf::from)
            },
        })
    }

    /// The folder to start traz in, so that it finds the memory of this folder. A
    /// part of a repository can have a memory of its own.
    fn memory_folder(&self) -> &Path {
        let mut folders = self.folder.ancestors();
        let mut is_inside = true;
        folders
            .find(|folder| {
                let is_it = is_inside && folder.join(".traz").is_dir();
                is_inside &= !folder.join(".git").exists();
                is_it
            })
            .unwrap_or(&self.project)
    }

    fn has(&self, command: &str) -> bool {
        (self.find_command)(command).is_some()
    }

    /// The folder that the environment variable `name` names, or else `usual` in the
    /// home directory.
    fn folder(&self, name: &str, usual: &str) -> PathBuf {
        (self.folder_variable)(name).unwrap_or_else(|| self.home.join(usual))
    }

    /// The settings folder of Claude Code.
    pub(crate) fn claude_folder(&self) -> PathBuf {
        self.folder("CLAUDE_CONFIG_DIR", ".claude")
    }

    /// The settings folder of OpenCode, which is the same on every system.
    pub(crate) fn opencode_folder(&self) -> PathBuf {
        self.folder("XDG_CONFIG_HOME", ".config").join("opencode")
    }

    /// The settings folder of Gemini CLI. The variable names what it takes for the
    /// home directory.
    fn gemini_folder(&self) -> PathBuf {
        self.folder("GEMINI_CLI_HOME", "").join(".gemini")
    }

    /// Where Warp keeps its data on macOS, Windows and Linux. (`warp-cli` on the
    /// PATH is no sign of it: that is Cloudflare's.)
    fn warp_folders(&self) -> [PathBuf; 4] {
        [
            self.home.join(".warp"),
            self.folder("LOCALAPPDATA", "AppData/Local")
                .join("warp/Warp"),
            self.folder("XDG_CONFIG_HOME", ".config")
                .join("warp-terminal"),
            self.folder("XDG_STATE_HOME", ".local/state")
                .join("warp-terminal"),
        ]
    }

    /// The settings folder of Codex.
    pub(crate) fn codex_folder(&self) -> PathBuf {
        self.folder("CODEX_HOME", ".codex")
    }

    /// The settings folder of Grok Build in a terminal. The app still has
    /// `~/.cursor`.
    pub(crate) fn grok_folder(&self) -> PathBuf {
        self.folder("GROK_HOME", ".grok")
    }

    /// Whether Grok Build looks installed for the terminal.
    pub(crate) fn has_grok_in_terminal(&self) -> bool {
        self.has("grok") || self.grok_folder().is_dir()
    }

    /// The settings folder of GitHub Copilot.
    pub(crate) fn copilot_folder(&self) -> PathBuf {
        self.folder("COPILOT_HOME", ".copilot")
    }

    /// The settings folder of Kiro.
    pub(crate) fn kiro_folder(&self) -> PathBuf {
        self.folder("KIRO_HOME", ".kiro")
    }

    /// Whether `tool` looks installed: its command is on the PATH or its
    /// settings folder exists.
    pub fn detects(&self, tool: Tool) -> bool {
        let home = &self.home;
        match tool {
            Tool::ClaudeCode => self.has("claude") || self.claude_folder().is_dir(),
            Tool::Codex => self.has("codex") || self.codex_folder().is_dir(),
            Tool::Cursor => {
                self.has("cursor") || home.join(".cursor").is_dir() || self.has_grok_in_terminal()
            }
            Tool::Antigravity => {
                let gemini = home.join(".gemini");
                self.has("agy")
                    || self.has("antigravity")
                    || ["antigravity", "antigravity-cli", "antigravity-ide"]
                        .iter()
                        .any(|dir| gemini.join(dir).is_dir())
            }
            Tool::GeminiCli => self.has("gemini"),
            Tool::OpenCode => self.has("opencode") || self.opencode_folder().is_dir(),
            Tool::Copilot => self.has("copilot") || self.copilot_folder().is_dir(),
            Tool::Kiro => self.has("kiro-cli") || self.has("kiro") || self.kiro_folder().is_dir(),
            Tool::Warp => {
                self.has("warp-terminal") || self.warp_folders().iter().any(|dir| dir.is_dir())
            }
        }
    }

    /// The installed tools `traz init` offers to set up. Legacy tools are
    /// left out (see [`Tool::is_legacy`]).
    pub fn detected(&self) -> Vec<Tool> {
        Tool::ALL
            .into_iter()
            .filter(|t| !t.is_legacy() && self.detects(*t))
            .collect()
    }
}

/// The home folder of the user.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

/// Find `command` on the PATH. On Windows this includes `.cmd` and `.bat`
/// shims, which is how npm installs `claude`, `codex` and `gemini`.
pub fn find_on_path(command: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{command}{ext}")))
            .find(|p| p.is_file())
    })
}

/// What happened to one part of a tool's setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Changed now.
    Done,
    /// Already set up; nothing changed.
    Unchanged,
    /// traz could not do it safely; the text says what to do instead.
    Manual(String),
    /// It failed; the text says why.
    Failed(String),
}

/// What the part of the setup is called that connects the MCP server.
pub const SERVER_STEP: &str = "MCP server";

/// One part of a tool's setup and how it went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What this part is, e.g. "MCP server".
    pub what: &'static str,
    pub outcome: Outcome,
    /// What is left to do in the tool itself after this change.
    pub hint: Option<&'static str>,
}

impl Step {
    fn new(what: &'static str, outcome: Outcome) -> Self {
        Self {
            what,
            outcome,
            hint: None,
        }
    }
}

/// The MCP server entry the JSON-configured tools use.
fn mcp_entry(env: &Env) -> Value {
    json!({ "command": env.traz_bin.display().to_string(), "args": ["mcp"] })
}

/// Antigravity's global MCP servers, read by the `agy` CLI and the app.
fn antigravity_config(home: &Path) -> PathBuf {
    home.join(".gemini").join("config").join("mcp_config.json")
}

/// Where older Antigravity versions kept their MCP servers. traz keeps a
/// file here in step only when it already lists servers (an empty one is
/// not in use).
pub(crate) fn antigravity_legacy_configs(home: &Path) -> Vec<PathBuf> {
    ["antigravity", "antigravity-ide"]
        .iter()
        .map(|dir| home.join(".gemini").join(dir).join("mcp_config.json"))
        .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0))
        .collect()
}

/// The outcome of a step made of several file updates: any problem is
/// reported, and it changed if any part changed.
pub(crate) fn combine(a: Outcome, b: Outcome) -> Outcome {
    use Outcome::*;
    match (a, b) {
        (Failed(x), Failed(y)) => Failed(format!("{x}\n{y}")),
        (Failed(x), _) | (_, Failed(x)) => Failed(x),
        (Manual(x), Manual(y)) => Manual(format!("{x}\n{y}")),
        (Manual(x), _) | (_, Manual(x)) => Manual(x),
        (Done, _) | (_, Done) => Done,
        (Unchanged, Unchanged) => Unchanged,
    }
}

/// OpenCode's config file: the existing `.jsonc` or `.json`, else `.jsonc`.
fn opencode_config(env: &Env) -> PathBuf {
    let dir = env.opencode_folder();
    let json = dir.join("opencode.json");
    let jsonc = dir.join("opencode.jsonc");
    if !jsonc.exists() && json.exists() {
        json
    } else {
        jsonc
    }
}

/// Run `program args` and return (success, stdout + stderr).
fn run(program: &Path, args: &[&str], dir: &Path) -> (bool, String) {
    match Command::new(program).args(args).current_dir(dir).output() {
        Ok(out) => (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        ),
        Err(e) => (false, e.to_string()),
    }
}

/// How long a tool's own command may take.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });

/// Run `program args`, and stop it if it does not come to an end: an old or
/// half installed tool can wait for a login that nobody sees. Returns what it
/// printed, which must be short, or `None` if it was stopped.
pub(crate) fn run_for_a_while(program: &Path, args: &[&str], dir: &Path) -> Option<String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().ok()?;
    let mut output = child.stdout.take()?;
    // Read meanwhile, or a program with more to say would wait for it.
    let (say, said) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = output.read_to_end(&mut bytes);
        let _ = say.send(String::from_utf8_lossy(&bytes).into_owned());
    });
    let start = Instant::now();
    while matches!(child.try_wait(), Ok(None)) {
        if start.elapsed() > PATIENCE {
            stop_with_its_children(&mut child);
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    // Something that it has started can still have the output open.
    said.recv_timeout(Duration::from_secs(1)).ok()
}

/// Stop a program and what it has started. A command that npm installed is only
/// a script around the real program, which would go on alone and could write its
/// settings file after traz has.
fn stop_with_its_children(child: &mut Child) {
    let pid = child.id().to_string();
    let mut stop = if cfg!(windows) {
        let mut stop = Command::new("taskkill");
        stop.args(["/F", "/T", "/PID", &pid]);
        stop
    } else {
        let mut stop = Command::new("sh");
        stop.args(["-c", "kill -KILL -\"$0\"", &pid]);
        stop
    };
    let _ = stop
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

/// Register traz in the settings file at `path`, with the tool's own `add`
/// command where that is installed: it knows how its version writes the file.
///
/// What counts is the file, not what the command says. It can be too old for
/// `add`, or only a launcher (VS Code brings a `copilot` that offers to
/// install the real one), and then traz writes the entry itself. An entry that
/// is there already is repaired in the file, where the rest of it stays. A file
/// with comments is the user's to change: the command could drop them.
fn mcp_via_cli_or_file(
    env: &Env,
    command: &str,
    add: &[&str],
    path: &Path,
    entry: Value,
) -> Outcome {
    let before = std::fs::read(path).ok();
    if traz_entry(path).is_none()
        && is_plain_json(path)
        && let Some(program) = (env.find_command)(command)
    {
        run_for_a_while(&program, add, &env.project);
    }
    match put_entry(path, "mcpServers", entry) {
        Outcome::Unchanged if std::fs::read(path).ok() != before => Outcome::Done,
        outcome => outcome,
    }
}

/// Where Warp looks for the servers of a project.
pub(crate) const WARP_SERVERS: &str = ".warp/.mcp.json";

/// Warp never starts the servers of a project by itself.
const WARP_HINT: &str = "Start it in Warp: Settings > Agents > MCP servers > Detected from Warp.\n\
     Warp asks for that each time it opens, because the server belongs to this project.";

/// The same, where git does not ignore the file. It was there before, so it is
/// the user's, who may want to share the other servers in it.
const WARP_HINT_IN_GIT: &str = "Do not commit .warp/.mcp.json as it is: traz's part of it has paths of this computer.\n\
     Start traz in Warp: Settings > Agents > MCP servers > Detected from Warp.\n\
     Warp asks for that each time it opens, because the server belongs to this project.";

/// Add traz to the servers of this project in Warp.
///
/// Warp also has a file for every project, `~/.warp/.mcp.json`, but starts the
/// servers in it in the home folder. There traz finds the memory that projects
/// without their own share, and not the one of the project.
fn warp_server(env: &Env) -> Outcome {
    let path = env.project.join(WARP_SERVERS);
    let is_shared = crate::git::is_tracked(&env.project, WARP_SERVERS);
    // Warp lists the servers of these files as well, and traz would be there
    // twice.
    let mut files = vec![".mcp.json", ".agents/.mcp.json"];
    files.extend(is_shared.then_some(WARP_SERVERS));
    for file in files {
        if let Some(entry) = traz_entry(&env.project.join(file)) {
            return why_it_cannot_start(env, file, &entry)
                .map_or(Outcome::Unchanged, Outcome::Manual);
        }
    }
    if is_shared {
        return Outcome::Manual(format!(
            "{WARP_SERVERS} belongs to everyone on the project, so traz did not write the path \
             of this computer into it. If they all have traz, add this to it:\n{}",
            serde_json::to_string_pretty(
                &json!({ "mcpServers": { "traz": { "command": "traz", "args": ["mcp"] } } })
            )
            .unwrap_or_default()
        ));
    }
    if !env.project.join(".git").exists() {
        return Outcome::Manual(
            "Warp finds the servers of a project only in a git repository. Run `git init`, \
             then `traz setup warp` again."
                .to_owned(),
        );
    }
    let is_new = !path.exists();
    let mut entry = mcp_entry(env);
    entry["working_directory"] = json!(env.memory_folder().display().to_string());
    let outcome = put_entry(&path, "mcpServers", entry);
    // It holds paths of this computer. A file that was there before is the
    // user's, who may want to share it.
    if is_new && outcome == Outcome::Done {
        crate::git::keep_out_of_git(
            &env.project,
            WARP_SERVERS,
            "traz: machine-specific MCP servers for Warp",
        );
    }
    outcome
}

/// Why the server that is called traz in `file`, which others may use as well,
/// does not start on this computer, if traz can tell.
fn why_it_cannot_start(env: &Env, file: &str, entry: &Value) -> Option<String> {
    if entry.get("disabled") == Some(&Value::Bool(true)) {
        return Some(format!(
            "traz is switched off in {file} (\"disabled\": true). Switch it on there to use it."
        ));
    }
    let command = entry.get("command")?.as_str()?;
    let is_path = command.contains(['/', '\\']);
    if !is_path || mentions(command, &env.traz_bin) || env.project.join(command).is_file() {
        return None;
    }
    Some(format!(
        "{file} starts traz with \"{command}\", which is not on this computer. Others may use \
         that file, too, so traz did not change it. Set the command to \"traz\", which works for \
         everyone who has traz on the PATH."
    ))
}

/// Whether `text` mentions `bin`, ignoring slash direction and (on Windows)
/// case.
fn mentions(text: &str, bin: &Path) -> bool {
    normal(text).contains(&normal(&bin.display().to_string()))
}

/// Whether `text` is the path `path`, compared like that.
pub(crate) fn same_path(text: &str, path: &Path) -> bool {
    normal(text).trim_end_matches('/') == normal(&path.display().to_string()).trim_end_matches('/')
}

fn normal(path: &str) -> String {
    let path = path.replace('\\', "/");
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path
    }
}

/// Register traz with a tool that has an `mcp add/get/remove` command
/// (Claude Code, Codex).
fn mcp_via_cli(env: &Env, command: &str, add: &[&str]) -> Outcome {
    let Some(program) = (env.find_command)(command) else {
        return Outcome::Manual(format!(
            "`{command}` is not on your PATH; once it is, run `traz setup {command}`"
        ));
    };
    let bin = env.traz_bin.display().to_string();
    let mut add_args: Vec<&str> = add.to_vec();
    add_args.extend(["--", bin.as_str(), "mcp"]);
    let add_command = format!("{command} {}", add_args.join(" "));

    // Replace registrations that start another command (an older traz, or
    // `traz` from the PATH). Claude Code has several scopes and `mcp get`
    // shows the one in effect, so repeat until none is left that would
    // shadow the new one.
    let mut replaced = false;
    for _ in 0..3 {
        let (registered, current) = run(&program, &["mcp", "get", "traz"], &env.project);
        if !registered {
            break;
        }
        if mentions(&current, &env.traz_bin) {
            return if replaced {
                Outcome::Done
            } else {
                Outcome::Unchanged
            };
        }
        let mut remove = vec!["mcp", "remove", "traz"];
        if command == "claude" {
            match claude_scope(&current) {
                Some("project") => {
                    return Outcome::Manual(format!(
                        "This project's .mcp.json registers traz with another command, and \
                         it is shared with everyone on the project, so traz did not change it. \
                         Set its command to \"{bin}\" (or remove the entry), then run \
                         `traz setup claude` again."
                    ));
                }
                Some(scope) => remove.extend(["-s", scope]),
                None => {
                    return Outcome::Manual(
                        "traz is registered in Claude Code with another command. Remove it \
                         with `claude mcp remove traz`, then run `traz setup claude` again."
                            .to_string(),
                    );
                }
            }
        }
        let (removed, out) = run(&program, &remove, &env.project);
        if !removed {
            return Outcome::Failed(format!(
                "could not replace the old registration (`{command} {}`): {}",
                remove.join(" "),
                out.trim()
            ));
        }
        replaced = true;
    }
    match run(&program, &add_args, &env.project) {
        (true, _) => Outcome::Done,
        (false, out) => Outcome::Failed(format!(
            "`{add_command}` failed: {}{}",
            out.trim(),
            if replaced {
                "\nThe old registration was removed; run that command to add traz again."
            } else {
                ""
            }
        )),
    }
}

/// The scope (`local`, `project` or `user`) of the server `claude mcp get`
/// describes.
fn claude_scope(get_output: &str) -> Option<&'static str> {
    // "Scope: Local config (private to you in this project)",
    // "Scope: User config (available in all your projects)": the first word
    // names the scope; the rest can mention the others.
    let line = get_output
        .lines()
        .map(str::trim_start)
        .find(|l| l.to_lowercase().starts_with("scope:"))?;
    let word = line["scope:".len()..]
        .split_whitespace()
        .next()?
        .to_lowercase();
    ["local", "project", "user"]
        .into_iter()
        .find(|scope| *scope == word)
}

/// What `traz setup copilot` wrote its rules to before v0.1.2.
const COPILOT_RULES: &str = ".github/copilot-instructions.md";

/// The file of this project that the rules for `tool` belong in: the one that
/// its agent reads, or that has them already.
fn rules_file_in(project: &Path, tool: Tool) -> &'static str {
    match tool {
        // In a folder that has both, Warp reads only this one.
        Tool::Warp if project.join("WARP.md").is_file() => "WARP.md",
        Tool::Copilot
            if std::fs::read_to_string(project.join(COPILOT_RULES))
                .is_ok_and(|text| text.contains("traz_add")) =>
        {
            COPILOT_RULES
        }
        tool => tool.rules_file(),
    }
}

/// Add traz's rules to `file`, the tool's instructions for this project,
/// unless they are there already.
fn rules(env: &Env, tool: Tool, file: &str) -> Outcome {
    let path = env.project.join(file);
    let existing = match crate::git::read_existing(&path) {
        Ok(text) => text,
        Err(e) => return Outcome::Failed(format!("{e:#}")),
    };
    if existing.contains("traz_add") {
        return Outcome::Unchanged;
    }
    let mut prompt = crate::adapters::active_sync_prompt().to_string();
    if tool == Tool::ClaudeCode {
        // The hooks already record each turn's edits; ask only for what
        // the code does not show.
        prompt = prompt.replace(
            "### WRITE (Do this after significant work)\n",
            "### WRITE (Do this after significant work)\n\
             - In Claude Code, your file edits are recorded automatically at the end of each turn (prompt, reply, files, diff).\n\
             \x20 Use `traz_add` for decisions, findings and context the code does not show.\n",
        );
    }
    let content = if existing.trim().is_empty() {
        format!("{prompt}\n")
    } else {
        format!("{}\n\n{prompt}\n", existing.trim_end())
    };
    match crate::git::write_atomic(&path, &content) {
        Ok(()) => Outcome::Done,
        Err(e) => Outcome::Failed(format!("{e:#}")),
    }
}

/// Which hooks Claude Code gets besides those that record its work.
fn live_hooks_of_claude(env: &Env) -> Live {
    if !env.wants_live {
        return Live::No;
    }
    let program = (env.find_command)("claude");
    let version = program.and_then(|claude| run_for_a_while(&claude, &["--version"], &env.home));
    Live::For(version.as_deref().and_then(version_in))
}

/// Codex runs no hook that its user has not seen.
const CODEX_HINT: &str = "Codex asks before it runs new hooks: type /hooks in Codex and trust \
     traz's. Until then it skips them.";

/// Where traz put the rules for Cursor before v0.1.2.
const CURSOR_RULES: &str = ".cursorrules";

const CURSOR_RULES_HINT: &str = "Grok Build reads traz's rules in AGENTS.md now. An older traz also wrote them into \
     .cursorrules:\nyou can remove them there, so that it does not read them twice.";

/// Whether the rules for traz are still in [`CURSOR_RULES`], besides those that
/// Grok Build reads now.
fn has_old_cursor_rules(project: &Path) -> bool {
    std::fs::read_to_string(project.join(CURSOR_RULES)).is_ok_and(|text| text.contains("traz_add"))
}

/// The file in which traz writes the server for `tool`, for every project. `None` for
/// Claude Code and Codex, whose own commands do it, and for Warp, which has a file in
/// each project.
pub(crate) fn servers_file(env: &Env, tool: Tool) -> Option<PathBuf> {
    Some(match tool {
        // The app and `grok` in a terminal both read this one.
        Tool::Cursor => env.home.join(".cursor").join("mcp.json"),
        Tool::Antigravity => antigravity_config(&env.home),
        Tool::GeminiCli => env.gemini_folder().join("settings.json"),
        Tool::OpenCode => opencode_config(env),
        Tool::Copilot => env.copilot_folder().join("mcp-config.json"),
        Tool::Kiro => env.kiro_folder().join("settings").join("mcp.json"),
        Tool::ClaudeCode | Tool::Codex | Tool::Warp => return None,
    })
}

/// Set up `tool`: connect it to traz's MCP server, install the hooks that say
/// what it is doing (and for Claude Code those that record its work), and add
/// the project rules.
pub fn setup(env: &Env, tool: Tool) -> Vec<Step> {
    let mut steps = Vec::new();
    let bin = env.traz_bin.display().to_string();
    let file = servers_file(env, tool).unwrap_or_default();
    let mcp = match tool {
        // User scope: one registration serves every project (the server
        // finds each project's memory from the folder it starts in).
        Tool::ClaudeCode => mcp_via_cli(env, "claude", &["mcp", "add", "-s", "user", "traz"]),
        Tool::Codex => mcp_via_cli(env, "codex", &["mcp", "add", "traz"]),
        Tool::Cursor | Tool::GeminiCli => put_entry(&file, "mcpServers", mcp_entry(env)),
        Tool::Antigravity => antigravity_legacy_configs(&env.home).iter().fold(
            put_entry(&file, "mcpServers", mcp_entry(env)),
            |outcome, legacy| combine(outcome, put_entry(legacy, "mcpServers", mcp_entry(env))),
        ),
        Tool::OpenCode => put_entry(
            &file,
            "mcp",
            json!({
                "type": "local",
                "command": [bin, "mcp"],
                "enabled": true,
            }),
        ),
        Tool::Copilot => mcp_via_cli_or_file(
            env,
            "copilot",
            &["mcp", "add", "traz", "--", &bin, "mcp"],
            &file,
            json!({ "type": "local", "command": bin, "args": ["mcp"], "tools": ["*"] }),
        ),
        Tool::Kiro => mcp_via_cli_or_file(
            env,
            "kiro-cli",
            &[
                "mcp",
                "add",
                "--name",
                "traz",
                "--scope",
                "global",
                "--command",
                &bin,
                "--args",
                "mcp",
            ],
            &file,
            mcp_entry(env),
        ),
        Tool::Warp => warp_server(env),
    };
    let is_started_by_hand = tool == Tool::Warp && mcp == Outcome::Done;
    steps.push(Step {
        hint: is_started_by_hand.then(|| {
            if crate::git::is_ignored(&env.project, WARP_SERVERS) {
                WARP_HINT
            } else {
                WARP_HINT_IN_GIT
            }
        }),
        ..Step::new(SERVER_STEP, mcp)
    });

    if tool == Tool::ClaudeCode {
        use crate::claude_settings::{
            install_claude_hooks, installed_claude_hooks, installed_live_hooks,
        };
        let live = live_hooks_of_claude(env);
        let mut before = installed_claude_hooks(&env.project);
        before.extend(installed_live_hooks(&env.project, live));
        let was_complete = before.iter().all(|(_, on)| *on) && hooks_point_at(env);
        let outcome = match install_claude_hooks(&env.project, &env.traz_bin, live) {
            Ok(_) if was_complete => Outcome::Unchanged,
            Ok(_) => Outcome::Done,
            Err(e) => Outcome::Failed(format!("{e:#}")),
        };
        steps.push(Step::new("work recording hooks", outcome));
    } else if env.wants_live
        && let Some(outcome) = crate::live_hooks::install(env, tool)
    {
        let is_new = outcome == Outcome::Done;
        steps.push(Step {
            hint: (tool == Tool::Codex && is_new).then_some(CODEX_HINT),
            ..Step::new("live status hooks", outcome)
        });
    }

    let file = rules_file_in(&env.project, tool);
    let is_twice = tool == Tool::Cursor && has_old_cursor_rules(&env.project);
    steps.push(Step {
        hint: is_twice.then_some(CURSOR_RULES_HINT),
        ..Step::new(file, rules(env, tool, file))
    });
    steps
}

/// Whether the installed Claude Code hooks already run this binary.
fn hooks_point_at(env: &Env) -> bool {
    std::fs::read_to_string(crate::claude_settings::settings_path(&env.project))
        .is_ok_and(|t| mentions(&t, &env.traz_bin))
}

/// Write a shell script that a test runs.
///
/// Another program writes it. While this one has a file open, so has every program
/// that another test starts at that moment, and Linux does not run a file that
/// somebody can still write to ("text file busy").
#[cfg(test)]
pub(crate) fn write_script(path: &Path, script: &str) {
    use std::io::Write;
    let mut shell = Command::new("sh")
        .args(["-c", "cat >\"$0\" && chmod +x \"$0\""])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = shell.stdin.take().unwrap();
    input.write_all(script.as_bytes()).unwrap();
    drop(input);
    assert!(shell.wait().unwrap().success(), "{}", path.display());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_tool_is_known_by_the_name_of_its_client() {
        for (name, tool) in [
            ("claude-code", Some(Tool::ClaudeCode)),
            ("Claude", Some(Tool::ClaudeCode)),
            ("codex-mcp-client", Some(Tool::Codex)),
            ("cursor-vscode", Some(Tool::Cursor)),
            ("grok-shell-traz", Some(Tool::Cursor)),
            ("grok-shell", Some(Tool::Cursor)),
            ("grok-build", Some(Tool::Cursor)),
            ("grok-shellfish", None),
            ("grokking", None),
            ("antigravity-client", Some(Tool::Antigravity)),
            ("gemini-cli-mcp-client", Some(Tool::GeminiCli)),
            ("gemini-cli-mcp-client-traz", Some(Tool::GeminiCli)),
            ("opencode", Some(Tool::OpenCode)),
            ("github-copilot-developer", Some(Tool::Copilot)),
            ("copilot-cli", Some(Tool::Copilot)),
            ("jetbrains-iu-copilot-intellij", Some(Tool::Copilot)),
            ("visual-studio-code", Some(Tool::Copilot)),
            ("visual-studio-code--insiders", Some(Tool::Copilot)),
            ("q-dev-cli", Some(Tool::Kiro)),
            ("kiro", Some(Tool::Kiro)),
            ("dev.warp.warp-stable", Some(Tool::Warp)),
            ("dev.warp.Warp-Preview", Some(Tool::Warp)),
            ("warp", Some(Tool::Warp)),
            ("claude-ai", None),
            ("visual-studio", None),
            ("warpdrive", None),
            ("git", None),
            ("", None),
        ] {
            assert_eq!(Tool::from_client(name), tool, "{name}");
        }
    }

    struct Fixture {
        root: PathBuf,
        env: Env,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn no_commands(_: &str) -> Option<PathBuf> {
        None
    }

    fn no_variables(_: &str) -> Option<PathBuf> {
        None
    }

    thread_local! {
        /// The command that [`installed`] finds in this test.
        static INSTALLED: RefCell<PathBuf> = RefCell::default();
        /// The folder that [`moved`] finds the settings of every tool in.
        static MOVED: RefCell<PathBuf> = RefCell::default();
    }

    fn installed(command: &str) -> Option<PathBuf> {
        let program = INSTALLED.with_borrow(Clone::clone);
        (program.file_stem()? == command).then_some(program)
    }

    fn moved(variable: &str) -> Option<PathBuf> {
        Some(MOVED.with_borrow(|folder| folder.join(variable)))
    }

    fn fixture() -> Fixture {
        let root = std::env::temp_dir().join(format!("traz_setup_{}", uuid::Uuid::new_v4()));
        let (home, project) = (root.join("home"), root.join("project"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let env = Env {
            home,
            folder: project.clone(),
            project,
            traz_bin: PathBuf::from("/opt/traz/bin/traz"),
            find_command: no_commands,
            folder_variable: no_variables,
            wants_live: false,
        };
        Fixture { root, env }
    }

    impl Fixture {
        /// Install `command` for this test: a script that notes how it was
        /// called and then does `windows` or `unix`.
        fn install(&mut self, command: &str, windows: &str, unix: &str) {
            let bin = self.root.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let calls = bin.join("calls.txt");
            let program = if cfg!(windows) {
                let program = bin.join(format!("{command}.cmd"));
                let script = format!(
                    "@echo off\r\necho %*>>\"{}\"\r\n{windows}\r\n",
                    calls.display()
                );
                std::fs::write(&program, script).unwrap();
                program
            } else {
                let program = bin.join(command);
                let script = format!("#!/bin/sh\necho \"$@\" >>\"{}\"\n{unix}\n", calls.display());
                write_script(&program, &script);
                program
            };
            INSTALLED.set(program);
            self.env.find_command = installed;
        }

        /// How the installed command was called, one line for each call.
        fn calls(&self) -> String {
            let calls = std::fs::read_to_string(self.root.join("bin/calls.txt"));
            calls.unwrap_or_default().replace("\r\n", "\n")
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git")
                .args(["-c", "core.hooksPath=no-hooks"])
                .args(args)
                .current_dir(&self.env.project)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap()
        }

        /// Write `text` to `file` in the project.
        fn write(&self, file: &str, text: &str) -> PathBuf {
            let path = self.env.project.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }
    }

    /// The servers in the settings file at `path`.
    fn servers_in(path: &Path) -> Value {
        let text = std::fs::read_to_string(path).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["mcpServers"].clone()
    }

    /// What GitHub Copilot, or Kiro, needs to start traz.
    fn entry_of(tool: Tool) -> Value {
        match tool {
            Tool::Copilot => json!({
                "type": "local", "command": "/opt/traz/bin/traz", "args": ["mcp"], "tools": ["*"],
            }),
            _ => json!({ "command": "/opt/traz/bin/traz", "args": ["mcp"] }),
        }
    }

    /// Tools with a settings file and an own command that writes it.
    const WITH_COMMAND: [(Tool, &str, &str, &str); 2] = [
        (
            Tool::Copilot,
            ".copilot/mcp-config.json",
            "copilot",
            "mcp add traz -- /opt/traz/bin/traz mcp\n",
        ),
        (
            Tool::Kiro,
            ".kiro/settings/mcp.json",
            "kiro-cli",
            "mcp add --name traz --scope global --command /opt/traz/bin/traz --args mcp\n",
        ),
    ];

    #[test]
    fn copilot_and_kiro_get_the_server_in_their_settings() {
        for (tool, file, ..) in WITH_COMMAND {
            let f = fixture();
            let path = f.env.home.join(file);
            assert_eq!(
                setup(&f.env, tool),
                [
                    Step::new("MCP server", Outcome::Done),
                    Step::new("AGENTS.md", Outcome::Done),
                ]
            );
            assert_eq!(servers_in(&path), json!({ "traz": entry_of(tool) }));

            let text = std::fs::read_to_string(&path).unwrap();
            let again = setup(&f.env, tool);
            assert!(
                again.iter().all(|s| s.outcome == Outcome::Unchanged),
                "{again:?}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

            // What is there already stays.
            std::fs::write(
                &path,
                r#"{"mcpServers":{"github":{"command":"npx"}},"more":[1]}"#,
            )
            .unwrap();
            assert_eq!(setup(&f.env, tool)[0].outcome, Outcome::Done);
            assert_eq!(
                servers_in(&path),
                json!({ "github": { "command": "npx" }, "traz": entry_of(tool) })
            );
            assert!(std::fs::read_to_string(&path).unwrap().contains("\"more\""));
        }
    }

    #[test]
    fn copilot_and_kiro_are_found_where_their_settings_moved_to() {
        for (tool, variable, file) in [
            (Tool::Copilot, "COPILOT_HOME", "mcp-config.json"),
            (Tool::Kiro, "KIRO_HOME", "settings/mcp.json"),
        ] {
            let mut f = fixture();
            MOVED.set(f.root.clone());
            f.env.folder_variable = moved;
            // The usual folder is not in use.
            std::fs::create_dir_all(f.env.home.join(".copilot")).unwrap();
            std::fs::create_dir_all(f.env.home.join(".kiro")).unwrap();
            assert!(!f.env.detects(tool), "{tool:?}");
            std::fs::create_dir_all(f.root.join(variable)).unwrap();
            assert_eq!(f.env.detected(), [tool]);

            assert_eq!(setup(&f.env, tool)[0].outcome, Outcome::Done);
            let servers = servers_in(&f.root.join(variable).join(file));
            assert_eq!(servers["traz"], entry_of(tool));
            assert!(!f.env.home.join(".copilot/mcp-config.json").exists());
            assert!(!f.env.home.join(".kiro/settings").exists());
        }
    }

    #[test]
    fn others_are_found_where_their_settings_moved_to() {
        let mut f = fixture();
        MOVED.set(f.root.clone());
        f.env.folder_variable = moved;
        // The usual folders are not in use.
        for folder in [".claude", ".config/opencode", ".config/warp-terminal"] {
            std::fs::create_dir_all(f.env.home.join(folder)).unwrap();
        }
        assert!(f.env.detected().is_empty());
        for (folder, tool) in [
            ("CLAUDE_CONFIG_DIR", Tool::ClaudeCode),
            ("XDG_CONFIG_HOME/opencode", Tool::OpenCode),
            ("XDG_CONFIG_HOME/warp-terminal", Tool::Warp),
        ] {
            std::fs::create_dir_all(f.root.join(folder)).unwrap();
            assert!(f.env.detects(tool), "{tool:?}");
        }

        for (tool, file) in [
            (Tool::OpenCode, "XDG_CONFIG_HOME/opencode/opencode.jsonc"),
            (Tool::GeminiCli, "GEMINI_CLI_HOME/.gemini/settings.json"),
        ] {
            assert_eq!(setup(&f.env, tool)[0].outcome, Outcome::Done);
            assert!(f.root.join(file).is_file(), "{file}");
        }
        assert!(!f.env.home.join(".config/opencode/opencode.jsonc").exists());
        assert!(!f.env.home.join(".gemini").exists());
    }

    #[test]
    fn a_tool_adds_traz_with_its_own_command() {
        for (tool, file, command, call) in WITH_COMMAND {
            let mut f = fixture();
            let path = f.env.home.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            // It may write more than traz knows of.
            let mut entry = entry_of(tool);
            entry["env"] = json!({});
            let written = f.root.join("written.json");
            let text = json!({ "mcpServers": { "traz": entry } }).to_string();
            std::fs::write(&written, &text).unwrap();
            let (from, to) = (written.display(), path.display());
            f.install(
                command,
                &format!("copy /y \"{from}\" \"{to}\" >nul"),
                &format!("cp \"{from}\" \"{to}\""),
            );

            assert!(f.env.detects(tool));
            assert_eq!(setup(&f.env, tool)[0].outcome, Outcome::Done);
            assert_eq!(f.calls(), call);
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                text,
                "as it wrote it"
            );

            assert_eq!(setup(&f.env, tool)[0].outcome, Outcome::Unchanged);
            assert_eq!(f.calls(), call, "not called again");
        }
    }

    #[test]
    fn a_command_that_does_not_add_traz_is_no_problem() {
        for (tool, file, command, call) in WITH_COMMAND {
            let mut f = fixture();
            let path = f.env.home.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            // It is only a launcher and finds nothing to launch.
            f.install(command, "exit /b 127", "exit 127");
            assert_eq!(setup(&f.env, tool)[0].outcome, Outcome::Done);
            assert_eq!(f.calls(), call);
            assert_eq!(servers_in(&path), json!({ "traz": entry_of(tool) }));

            // It writes something that does not start traz.
            let mut entry = entry_of(tool);
            entry["command"] = json!("/opt/traz/bin/traz mcp");
            entry["args"] = json!([]);
            let written = f.root.join("written.json");
            let text = json!({ "mcpServers": { "traz": entry } }).to_string();
            std::fs::write(&written, text).unwrap();
            std::fs::remove_file(&path).unwrap();
            let (from, to) = (written.display(), path.display());
            f.install(
                command,
                &format!("copy /y \"{from}\" \"{to}\" >nul"),
                &format!("cp \"{from}\" \"{to}\""),
            );
            assert_eq!(setup(&f.env, tool)[0].outcome, Outcome::Done);
            assert_eq!(servers_in(&path), json!({ "traz": entry_of(tool) }));
        }
    }

    #[test]
    fn a_command_that_never_ends_is_stopped() {
        let mut f = fixture();
        // What it starts itself would write something in the end.
        let late = f.root.join("late.txt");
        let (windows, unix) = (
            format!(
                "cmd /d /c \"ping -n 7 127.0.0.1 >nul & echo late >{}\"",
                late.display()
            ),
            format!("sh -c 'sleep 6; echo late >\"{}\"'; true", late.display()),
        );
        f.install("copilot", &windows, &unix);
        let start = Instant::now();
        assert_eq!(setup(&f.env, Tool::Copilot)[0].outcome, Outcome::Done);
        assert!(start.elapsed() >= PATIENCE, "it was not even started");
        assert!(
            start.elapsed() < Duration::from_millis(5500),
            "waited for it"
        );
        let path = f.env.home.join(".copilot/mcp-config.json");
        assert_eq!(
            servers_in(&path),
            json!({ "traz": entry_of(Tool::Copilot) })
        );
        std::thread::sleep(Duration::from_millis(7500).saturating_sub(start.elapsed()));
        assert!(!late.exists(), "what it had started went on");
    }

    #[test]
    fn a_command_does_not_get_a_file_with_comments() {
        for (tool, file, command, _) in WITH_COMMAND {
            let mut f = fixture();
            f.install(command, "exit /b 0", "exit 0");
            let path = f.env.home.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let text = "{\n  // servers for work\n  \"mcpServers\": {}\n}\n";
            std::fs::write(&path, text).unwrap();
            assert!(
                matches!(&setup(&f.env, tool)[0].outcome, Outcome::Manual(how)
                    if how.contains("has comments")),
                "{tool:?}"
            );
            assert_eq!(f.calls(), "", "it could write the file without them");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn warp_starts_traz_where_the_memory_is() {
        let mut f = fixture();
        f.git(&["init", "-q"]);
        let part = f.env.project.join("packages").join("api");
        std::fs::create_dir_all(part.join("src")).unwrap();
        let started_in = |f: &Fixture| {
            setup(&f.env, Tool::Warp);
            let servers = servers_in(&f.env.project.join(WARP_SERVERS));
            PathBuf::from(servers["traz"]["working_directory"].as_str().unwrap())
        };
        f.env.folder = part.join("src");
        // The memory of a folder around the repository is found from the project,
        // too.
        std::fs::create_dir_all(f.root.join(".traz")).unwrap();
        assert_eq!(started_in(&f), f.env.project);
        std::fs::create_dir_all(f.env.project.join(".traz")).unwrap();
        assert_eq!(started_in(&f), f.env.project);
        std::fs::create_dir_all(part.join(".traz")).unwrap();
        assert_eq!(started_in(&f), part);
        f.env.folder = f.env.project.clone();
        assert_eq!(started_in(&f), f.env.project);
    }

    #[test]
    fn a_shared_server_that_cannot_start_here_is_told() {
        for file in [".mcp.json", ".agents/.mcp.json", WARP_SERVERS] {
            let f = fixture();
            f.git(&["init", "-q"]);
            f.write("tools/traz", "");
            for (entry, problem) in [
                (json!({ "command": "traz" }), None),
                (json!({ "command": "/opt/traz/bin/traz" }), None),
                (json!({ "command": "tools/traz" }), None),
                (json!({ "url": "http://localhost:4000" }), None),
                (json!({ "command": "/Users/bob/traz" }), Some("/Users/bob")),
                (json!({ "command": "C:\\bob\\traz.exe" }), Some("bob")),
                (
                    json!({ "command": "traz", "disabled": true }),
                    Some("switched off"),
                ),
            ] {
                let text = json!({ "mcpServers": { "traz": entry } }).to_string();
                f.write(file, &text);
                f.git(&["add", file]);
                match (&setup(&f.env, Tool::Warp)[0].outcome, problem) {
                    (Outcome::Unchanged, None) => {}
                    (Outcome::Manual(how), Some(word)) => {
                        assert!(how.contains(word) && how.contains(file), "{how}");
                    }
                    (other, _) => panic!("{file}: {text}: {other:?}"),
                }
                let path = f.env.project.join(file);
                assert_eq!(std::fs::read_to_string(path).unwrap(), text);
            }
        }
    }

    #[test]
    fn warp_gets_the_server_in_the_project_and_not_in_git() {
        let f = fixture();
        assert!(
            matches!(&setup(&f.env, Tool::Warp)[0].outcome, Outcome::Manual(how)
                if how.contains("git init")),
            "Warp looks only in repositories"
        );
        assert!(!f.env.project.join(".warp").exists());

        f.git(&["init", "-q"]);
        let steps = setup(&f.env, Tool::Warp);
        assert_eq!(steps[0].outcome, Outcome::Done);
        let hint = steps[0].hint.unwrap();
        assert!(hint.contains("Detected from Warp") && !hint.contains("commit"));
        let path = f.env.project.join(WARP_SERVERS);
        assert_eq!(
            servers_in(&path),
            json!({ "traz": {
                "command": "/opt/traz/bin/traz",
                "args": ["mcp"],
                "working_directory": f.env.project.display().to_string(),
            } })
        );
        assert!(
            !f.env.home.join(".warp").exists(),
            "from there, Warp starts it outside the project"
        );
        assert_eq!(
            f.git(&["status", "--porcelain", "--untracked-files=all"]),
            "?? AGENTS.md\n"
        );

        let again = setup(&f.env, Tool::Warp);
        assert_eq!(
            again,
            [
                Step::new("MCP server", Outcome::Unchanged),
                Step::new("AGENTS.md", Outcome::Unchanged),
            ]
        );
    }

    #[test]
    fn warps_file_stays_in_git_when_it_is_the_users_own() {
        let f = fixture();
        f.git(&["init", "-q"]);
        let path = f.write(WARP_SERVERS, r#"{"mcpServers":{"db":{"command":"npx"}}}"#);
        let step = &setup(&f.env, Tool::Warp)[0];
        assert_eq!(step.outcome, Outcome::Done);
        assert!(step.hint.unwrap().contains("Do not commit"), "{step:?}");
        let servers = servers_in(&path);
        assert_eq!(servers["db"]["command"], "npx");
        assert_eq!(servers["traz"]["command"], "/opt/traz/bin/traz");
        let status = f.git(&["status", "--porcelain", "--untracked-files=all"]);
        assert!(status.contains(WARP_SERVERS), "{status}");
    }

    #[test]
    fn warps_file_is_left_alone_when_everyone_has_it() {
        let f = fixture();
        f.git(&["init", "-q"]);
        let text = r#"{"mcpServers":{"db":{"command":"npx"}}}"#;
        let path = f.write(WARP_SERVERS, text);
        f.git(&["add", WARP_SERVERS]);
        let Outcome::Manual(how) = setup(&f.env, Tool::Warp)[0].outcome.clone() else {
            panic!("expected instructions");
        };
        assert!(how.contains("\"command\": \"traz\""), "{how}");
        assert!(!how.contains("/opt"), "{how}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        // Somebody did that, so there is nothing left to do.
        f.write(
            WARP_SERVERS,
            r#"{"mcpServers":{"traz":{"command":"traz","args":["mcp"]}}}"#,
        );
        assert_eq!(setup(&f.env, Tool::Warp)[0].outcome, Outcome::Unchanged);
    }

    #[test]
    fn warp_is_not_told_twice_about_traz() {
        for file in [".mcp.json", ".agents/.mcp.json"] {
            let f = fixture();
            f.git(&["init", "-q"]);
            f.write(file, r#"{"mcpServers":{"db":{"command":"npx"}}}"#);
            assert_eq!(setup(&f.env, Tool::Warp)[0].outcome, Outcome::Done);
            std::fs::remove_dir_all(f.env.project.join(".warp")).unwrap();

            f.write(file, r#"{"mcpServers":{"traz":{"command":"traz"}}}"#);
            assert_eq!(
                setup(&f.env, Tool::Warp)[0].outcome,
                Outcome::Unchanged,
                "Warp reads {file} as well"
            );
            assert!(!f.env.project.join(".warp").exists());
        }
    }

    #[test]
    fn rules_go_to_the_file_that_the_agent_reads() {
        // Warp does not read AGENTS.md next to WARP.md.
        let f = fixture();
        f.write("WARP.md", "# Ours\n");
        assert_eq!(
            setup(&f.env, Tool::Warp)[1],
            Step::new("WARP.md", Outcome::Done)
        );
        let rules = std::fs::read_to_string(f.env.project.join("WARP.md")).unwrap();
        assert!(rules.starts_with("# Ours\n\n## Traz"), "{rules}");
        assert!(!f.env.project.join("AGENTS.md").exists());

        // Copilot reads both of its files, and v0.1.1 wrote this one.
        let f = fixture();
        f.write(COPILOT_RULES, "Use `traz_add`.\n");
        assert_eq!(
            setup(&f.env, Tool::Copilot)[1],
            Step::new(COPILOT_RULES, Outcome::Unchanged)
        );
        assert!(!f.env.project.join("AGENTS.md").exists());
        f.write(COPILOT_RULES, "Use tabs.\n");
        assert_eq!(
            setup(&f.env, Tool::Copilot)[1],
            Step::new("AGENTS.md", Outcome::Done)
        );
    }

    #[test]
    fn copilot_kiro_and_warp_are_detected() {
        for (command, tools) in [
            ("copilot", vec![Tool::Copilot]),
            ("kiro", vec![Tool::Kiro]),
            ("kiro-cli", vec![Tool::Kiro]),
            ("warp-terminal", vec![Tool::Warp]),
            // Cloudflare's.
            ("warp-cli", vec![]),
        ] {
            let mut f = fixture();
            INSTALLED.set(PathBuf::from(command));
            f.env.find_command = installed;
            assert_eq!(f.env.detected(), tools, "{command}");
        }
        for (folder, tools) in [
            (".copilot", vec![Tool::Copilot]),
            (".kiro", vec![Tool::Kiro]),
            (".warp", vec![Tool::Warp]),
            ("AppData/Local/warp/Warp", vec![Tool::Warp]),
            (".config/warp-terminal", vec![Tool::Warp]),
            (".local/state/warp-terminal", vec![Tool::Warp]),
            (".config", vec![]),
        ] {
            let f = fixture();
            std::fs::create_dir_all(f.env.home.join(folder)).unwrap();
            assert_eq!(f.env.detected(), tools, "{folder}");
        }
    }

    #[test]
    fn tools_are_detected_by_their_settings_folders() {
        let f = fixture();
        assert!(f.env.detected().is_empty());
        std::fs::create_dir_all(f.env.home.join(".cursor")).unwrap();
        std::fs::create_dir_all(f.env.home.join(".gemini/antigravity")).unwrap();
        assert_eq!(f.env.detected(), vec![Tool::Cursor, Tool::Antigravity]);
        for tool in Tool::ALL {
            assert_eq!(Tool::from_id(tool.id()), Some(tool));
        }
        for tool in Tool::ALL {
            assert_eq!(Tool::from_id(tool.command_name()), Some(tool));
        }
        assert_eq!(Tool::from_id("Antigravity"), Some(Tool::Antigravity));
        assert_eq!(Tool::from_id("notepad"), None);
    }

    #[test]
    fn grok_build_is_found_as_an_app_and_in_the_terminal() {
        fn grok_only(command: &str) -> Option<PathBuf> {
            (command == "grok").then(|| PathBuf::from("/usr/local/bin/grok"))
        }
        // Its folder can be somewhere else.
        let mut f = fixture();
        MOVED.set(f.root.clone());
        f.env.folder_variable = moved;
        assert!(f.env.detected().is_empty());
        std::fs::create_dir_all(f.root.join("GROK_HOME")).unwrap();
        assert_eq!(f.env.detected(), [Tool::Cursor]);

        let mut f = fixture();
        f.env.find_command = grok_only;
        assert_eq!(f.env.detected(), [Tool::Cursor]);
        let steps = setup(&f.env, Tool::Cursor);
        assert_eq!(
            steps,
            [
                Step::new("MCP server", Outcome::Done),
                Step::new("AGENTS.md", Outcome::Done),
            ]
        );
        // Both read this file.
        let servers = servers_in(&f.env.home.join(".cursor/mcp.json"));
        assert_eq!(servers["traz"]["command"], "/opt/traz/bin/traz");
        assert!(!f.env.project.join(".cursorrules").exists());
    }

    #[test]
    fn the_old_rules_of_cursor_are_left_to_the_user() {
        let f = fixture();
        let old = "Use tabs.\n\n- Call `traz_add` after a fix.\n";
        let path = f.write(".cursorrules", old);
        for outcome in [Outcome::Done, Outcome::Unchanged] {
            let rules = setup(&f.env, Tool::Cursor).pop().unwrap();
            assert_eq!((rules.what, rules.outcome), ("AGENTS.md", outcome));
            assert_eq!(rules.hint, Some(CURSOR_RULES_HINT));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        }
        assert_eq!(setup(&f.env, Tool::Codex).pop().unwrap().hint, None);
        // Without them there is nothing to do.
        f.write(".cursorrules", "Use tabs.\n");
        assert_eq!(setup(&f.env, Tool::Cursor).pop().unwrap().hint, None);
    }

    #[test]
    fn gemini_cli_is_set_up_by_name_but_not_offered() {
        fn gemini_only(command: &str) -> Option<PathBuf> {
            (command == "gemini").then(|| PathBuf::from("/usr/local/bin/gemini"))
        }
        let mut f = fixture();
        f.env.find_command = gemini_only;
        assert!(f.env.detects(Tool::GeminiCli));
        assert!(
            f.env.detected().is_empty(),
            "traz init must not offer Gemini CLI"
        );
        assert_eq!(Tool::from_id("gemini"), Some(Tool::GeminiCli));
        assert!(Tool::GeminiCli.is_legacy());
        assert!(
            Tool::ALL
                .iter()
                .filter(|t| t.is_legacy())
                .eq([Tool::GeminiCli].iter())
        );

        // `traz setup gemini` still writes its config and rules file.
        let steps = setup(&f.env, Tool::GeminiCli);
        assert!(
            steps.iter().all(|s| matches!(s.outcome, Outcome::Done)),
            "{steps:?}"
        );
        let settings = std::fs::read_to_string(f.env.home.join(".gemini/settings.json")).unwrap();
        assert!(settings.contains("\"traz\""), "{settings}");
        assert!(f.env.project.join("GEMINI.md").is_file());
    }

    #[test]
    fn json_configured_tools_get_the_server_once_and_keep_other_servers() {
        let f = fixture();
        let path = f.env.home.join(".gemini/config/mcp_config.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"mcpServers":{"supabase":{"command":"npx"}}}"#).unwrap();

        let steps = setup(&f.env, Tool::Antigravity);
        assert_eq!(steps[0], Step::new("MCP server", Outcome::Done));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            v["mcpServers"]["supabase"]["command"], "npx",
            "other servers kept"
        );
        assert_eq!(v["mcpServers"]["traz"]["command"], "/opt/traz/bin/traz");
        assert_eq!(v["mcpServers"]["traz"]["args"][0], "mcp");

        let again = setup(&f.env, Tool::Antigravity);
        assert!(
            again.iter().all(|s| s.outcome == Outcome::Unchanged),
            "{again:?}"
        );
        let rules = std::fs::read_to_string(f.env.project.join("AGENTS.md")).unwrap();
        assert!(rules.contains("traz_add"));
    }

    #[test]
    fn antigravity_uses_the_global_config_and_keeps_an_older_one_in_step() {
        let f = fixture();
        let gemini = f.env.home.join(".gemini");
        // The CLI's global file exists but is empty, as a fresh install
        // leaves it; the older app file lists a server; another older file
        // is empty and so not in use.
        let current = gemini.join("config/mcp_config.json");
        let legacy = gemini.join("antigravity/mcp_config.json");
        let unused = gemini.join("antigravity-ide/mcp_config.json");
        for path in [&current, &legacy, &unused] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        std::fs::write(&current, "").unwrap();
        std::fs::write(&legacy, r#"{"mcpServers":{"supabase":{"command":"npx"}}}"#).unwrap();
        std::fs::write(&unused, "").unwrap();

        assert_eq!(setup(&f.env, Tool::Antigravity)[0].outcome, Outcome::Done);
        for path in [&current, &legacy] {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            assert_eq!(
                v["mcpServers"]["traz"]["command"],
                "/opt/traz/bin/traz",
                "{}",
                path.display()
            );
        }
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&legacy).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["supabase"]["command"], "npx");
        assert_eq!(
            std::fs::read_to_string(&unused).unwrap(),
            "",
            "unused file left alone"
        );
        assert_eq!(
            setup(&f.env, Tool::Antigravity)[0].outcome,
            Outcome::Unchanged
        );

        // A problem with either file is reported, even if the other changed.
        std::fs::write(&legacy, "{ not json").unwrap();
        std::fs::remove_file(&current).unwrap();
        assert!(
            matches!(setup(&f.env, Tool::Antigravity)[0].outcome, Outcome::Manual(ref m) if m.contains("antigravity")),
        );
        assert!(current.is_file(), "the current file is still written");
    }

    #[test]
    fn antigravity_is_detected_by_its_cli_folder() {
        let f = fixture();
        std::fs::create_dir_all(f.env.home.join(".gemini/antigravity-cli")).unwrap();
        assert_eq!(f.env.detected(), vec![Tool::Antigravity]);
    }

    #[test]
    fn an_old_server_entry_is_replaced() {
        let f = fixture();
        let path = f.env.home.join(".cursor/mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"traz":{"command":"traz","args":["mcp"]}}}"#,
        )
        .unwrap();
        assert_eq!(setup(&f.env, Tool::Cursor)[0].outcome, Outcome::Done);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["traz"]["command"], "/opt/traz/bin/traz");
    }

    #[test]
    fn files_with_comments_or_bad_json_are_not_rewritten() {
        let f = fixture();
        let path = opencode_config(&f.env);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let commented = "{\n  // my settings\n  \"theme\": \"dark\"\n}\n";
        std::fs::write(&path, commented).unwrap();
        let Outcome::Manual(how) = setup(&f.env, Tool::OpenCode)[0].outcome.clone() else {
            panic!("expected manual instructions");
        };
        assert!(
            how.contains("has comments") && how.contains("\"mcp\""),
            "{how}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            commented,
            "untouched"
        );

        let cursor = f.env.home.join(".cursor/mcp.json");
        std::fs::create_dir_all(cursor.parent().unwrap()).unwrap();
        std::fs::write(&cursor, "{ broken").unwrap();
        assert!(matches!(
            setup(&f.env, Tool::Cursor)[0].outcome,
            Outcome::Manual(_)
        ));
        assert_eq!(std::fs::read_to_string(&cursor).unwrap(), "{ broken");
    }

    #[test]
    fn opencode_gets_its_own_entry_format() {
        let f = fixture();
        setup(&f.env, Tool::OpenCode);
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(opencode_config(&f.env)).unwrap())
                .unwrap();
        assert_eq!(v["mcp"]["traz"]["type"], "local");
        assert_eq!(v["mcp"]["traz"]["command"][1], "mcp");
        assert_eq!(v["mcp"]["traz"]["enabled"], true);
    }

    #[test]
    fn rules_are_added_once_after_existing_instructions() {
        let f = fixture();
        std::fs::write(f.env.project.join("AGENTS.md"), "# Our rules\nUse tabs.\n").unwrap();
        assert_eq!(rules(&f.env, Tool::Codex, "AGENTS.md"), Outcome::Done);
        assert_eq!(
            rules(&f.env, Tool::OpenCode, "AGENTS.md"),
            Outcome::Unchanged,
            "same file"
        );
        let text = std::fs::read_to_string(f.env.project.join("AGENTS.md")).unwrap();
        assert!(
            text.starts_with("# Our rules\nUse tabs.\n\n## Traz"),
            "{text}"
        );
    }

    #[test]
    fn a_missing_cli_asks_for_it_rather_than_failing() {
        let f = fixture();
        let steps = setup(&f.env, Tool::ClaudeCode);
        assert!(matches!(&steps[0].outcome, Outcome::Manual(m) if m.contains("not on your PATH")));
        assert_eq!(steps[1].what, "work recording hooks");
        assert_eq!(steps[1].outcome, Outcome::Done);
        assert_eq!(
            setup(&f.env, Tool::ClaudeCode)[1].outcome,
            Outcome::Unchanged
        );
    }

    #[test]
    fn claude_scopes_are_read_from_the_first_word() {
        let out = |scope: &str| format!("traz:\n  Scope: {scope}\n  Command: traz\n");
        assert_eq!(
            claude_scope(&out("Local config (private to you in this project)")),
            Some("local")
        );
        assert_eq!(
            claude_scope(&out("User config (available in all your projects)")),
            Some("user")
        );
        assert_eq!(
            claude_scope(&out("Project config (shared via .mcp.json)")),
            Some("project")
        );
        assert_eq!(claude_scope("traz:\n  Command: traz\n"), None);
    }

    #[test]
    fn a_config_that_is_not_utf8_is_left_alone() {
        let f = fixture();
        let path = f.env.home.join(".cursor/mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // UTF-16, as Windows PowerShell 5.1 writes with `>`.
        let utf16: Vec<u8> = std::iter::once(0xFEFFu16)
            .chain(r#"{"mcpServers":{"github":{}}}"#.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&path, &utf16).unwrap();
        let outcome = setup(&f.env, Tool::Cursor)[0].outcome.clone();
        assert!(
            matches!(&outcome, Outcome::Failed(m) if m.contains("left it unchanged")),
            "{outcome:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), utf16, "untouched");
    }

    #[test]
    fn binary_paths_match_whatever_the_slashes() {
        assert!(mentions(
            r#"command: "C:/tools/bin/traz.exe""#,
            Path::new(r"C:\tools\bin\traz.exe")
        ));
        assert!(!mentions("command: traz", Path::new("/opt/traz/bin/traz")));
    }
}
