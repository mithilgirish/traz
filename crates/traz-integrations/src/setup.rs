//! One-step setup for AI coding tools: find the ones installed, connect
//! each to traz's MCP server, add the project rules that tell its agent to
//! use traz, and (for Claude Code) install the hooks that record its work.
//!
//! Every step is idempotent: running it again repairs what is missing or out
//! of date (for example after traz moved) and leaves the rest alone.

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

/// An AI coding tool traz can set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    ClaudeCode,
    Codex,
    Cursor,
    Antigravity,
    GeminiCli,
    OpenCode,
}

impl Tool {
    /// Every tool, in the order they are set up and listed.
    pub const ALL: [Tool; 6] = [
        Tool::ClaudeCode,
        Tool::Codex,
        Tool::Cursor,
        Tool::Antigravity,
        Tool::GeminiCli,
        Tool::OpenCode,
    ];

    /// The tool's name, as people know it.
    pub fn name(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "Claude Code",
            Tool::Codex => "Codex",
            Tool::Cursor => "Cursor",
            Tool::Antigravity => "Antigravity",
            Tool::GeminiCli => "Gemini CLI",
            Tool::OpenCode => "OpenCode",
        }
    }

    /// The name used on the command line (`traz setup <id>`, `--tools`).
    pub fn id(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "claude",
            Tool::Codex => "codex",
            Tool::Cursor => "cursor",
            Tool::Antigravity => "agy",
            Tool::GeminiCli => "gemini",
            Tool::OpenCode => "opencode",
        }
    }

    /// The tool for a command-line name, accepting common aliases.
    pub fn from_id(id: &str) -> Option<Tool> {
        Some(match id.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude-code" | "claudecode" => Tool::ClaudeCode,
            "codex" | "openai-codex" => Tool::Codex,
            "cursor" => Tool::Cursor,
            "agy" | "antigravity" => Tool::Antigravity,
            "gemini" | "gemini-cli" => Tool::GeminiCli,
            "opencode" => Tool::OpenCode,
            _ => return None,
        })
    }

    /// The tool that records events under `name`: one of its command-line
    /// names, or the name its MCP client sends, such as `codex-mcp-client`.
    pub fn from_client(name: &str) -> Option<Tool> {
        let name = name.split("-mcp-client").next().unwrap_or(name);
        let name = name.strip_suffix("-client").unwrap_or(name);
        Tool::from_id(name.strip_suffix("-vscode").unwrap_or(name))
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
            Tool::Cursor => ".cursorrules",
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
    /// The traz binary the tools should start.
    pub traz_bin: PathBuf,
    /// Finds a command on the PATH.
    pub find_command: fn(&str) -> Option<PathBuf>,
}

impl Env {
    /// The real environment: the home directory, `project`, this binary and
    /// the PATH.
    pub fn new(project: PathBuf) -> Result<Self> {
        Ok(Self {
            home: home_dir().context("Could not find your home directory")?,
            project,
            traz_bin: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("traz")),
            find_command: find_on_path,
        })
    }

    fn has(&self, command: &str) -> bool {
        (self.find_command)(command).is_some()
    }

    /// Whether `tool` looks installed: its command is on the PATH or its
    /// settings folder exists.
    pub fn detects(&self, tool: Tool) -> bool {
        let home = &self.home;
        match tool {
            Tool::ClaudeCode => self.has("claude") || home.join(".claude").is_dir(),
            Tool::Codex => self.has("codex") || home.join(".codex").is_dir(),
            Tool::Cursor => self.has("cursor") || home.join(".cursor").is_dir(),
            Tool::Antigravity => {
                let gemini = home.join(".gemini");
                self.has("agy")
                    || self.has("antigravity")
                    || ["antigravity", "antigravity-cli", "antigravity-ide"]
                        .iter()
                        .any(|dir| gemini.join(dir).is_dir())
            }
            Tool::GeminiCli => self.has("gemini"),
            Tool::OpenCode => self.has("opencode") || opencode_dir(home).is_dir(),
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

fn home_dir() -> Option<PathBuf> {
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

/// One part of a tool's setup and how it went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What this part is, e.g. "MCP server".
    pub what: &'static str,
    pub outcome: Outcome,
}

/// The MCP server entry the JSON-configured tools use.
fn mcp_entry(env: &Env) -> Value {
    json!({ "command": env.traz_bin.display().to_string(), "args": ["mcp"] })
}

/// Set `config[section]["traz"]` in the JSON file at `path` to `entry`,
/// keeping everything else. Refuses to rewrite a file it cannot parse, and
/// leaves files with comments alone (rewriting them would drop the comments).
fn put_json_entry(path: &Path, section: &str, entry: Value) -> Outcome {
    let text = match crate::git::read_existing(path) {
        Ok(text) => text,
        Err(e) => return Outcome::Failed(format!("{e:#}")),
    };
    let has_comments =
        text.lines().any(|l| l.trim_start().starts_with("//")) || text.contains("/*");
    let snippet = || {
        serde_json::to_string_pretty(&json!({ section: { "traz": entry.clone() } }))
            .unwrap_or_default()
    };
    if has_comments {
        return Outcome::Manual(format!(
            "{} has comments, so traz did not rewrite it. Add this to it:\n{}",
            path.display(),
            snippet()
        ));
    }
    let mut config: Value = if text.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                return Outcome::Manual(format!(
                    "{} is not valid JSON ({e}), so traz did not change it. Add this to it:\n{}",
                    path.display(),
                    snippet()
                ));
            }
        }
    };
    let Some(root) = config.as_object_mut() else {
        return Outcome::Manual(format!("{} does not hold a JSON object", path.display()));
    };
    let servers = root.entry(section).or_insert_with(|| json!({}));
    let Some(servers) = servers.as_object_mut() else {
        return Outcome::Manual(format!(
            "\"{section}\" in {} is not an object",
            path.display()
        ));
    };
    if servers.get("traz") == Some(&entry) {
        return Outcome::Unchanged;
    }
    servers.insert("traz".into(), entry);
    match crate::git::write_atomic(
        path,
        &(serde_json::to_string_pretty(&config).unwrap_or_default() + "\n"),
    ) {
        Ok(()) => Outcome::Done,
        Err(e) => Outcome::Failed(format!("{e:#}")),
    }
}

/// Antigravity's global MCP servers, read by the `agy` CLI and the app.
fn antigravity_config(home: &Path) -> PathBuf {
    home.join(".gemini").join("config").join("mcp_config.json")
}

/// Where older Antigravity versions kept their MCP servers. traz keeps a
/// file here in step only when it already lists servers (an empty one is
/// not in use).
fn antigravity_legacy_configs(home: &Path) -> Vec<PathBuf> {
    ["antigravity", "antigravity-ide"]
        .iter()
        .map(|dir| home.join(".gemini").join(dir).join("mcp_config.json"))
        .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0))
        .collect()
}

/// The outcome of a step made of several file updates: any problem is
/// reported, and it changed if any part changed.
fn combine(a: Outcome, b: Outcome) -> Outcome {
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

fn opencode_dir(home: &Path) -> PathBuf {
    home.join(".config").join("opencode")
}

/// OpenCode's config file: the existing `.jsonc` or `.json`, else `.jsonc`.
fn opencode_config(home: &Path) -> PathBuf {
    let dir = opencode_dir(home);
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

/// Whether `text` mentions `bin`, ignoring slash direction and (on Windows)
/// case.
fn mentions(text: &str, bin: &Path) -> bool {
    let norm = |s: &str| {
        let s = s.replace('\\', "/");
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(text).contains(&norm(&bin.display().to_string()))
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

/// Add traz's rules to the tool's project instructions file, unless they are
/// there already.
fn rules(env: &Env, tool: Tool) -> Outcome {
    let path = env.project.join(tool.rules_file());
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
             - Your file edits are recorded automatically at the end of each turn (prompt, reply, files, diff).\n\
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

/// Set up `tool`: connect it to traz's MCP server, add the project rules,
/// and for Claude Code install the hooks that record its work.
pub fn setup(env: &Env, tool: Tool) -> Vec<Step> {
    let mut steps = Vec::new();
    let mcp = match tool {
        // User scope: one registration serves every project (the server
        // finds each project's memory from the folder it starts in).
        Tool::ClaudeCode => mcp_via_cli(env, "claude", &["mcp", "add", "-s", "user", "traz"]),
        Tool::Codex => mcp_via_cli(env, "codex", &["mcp", "add", "traz"]),
        Tool::Cursor => put_json_entry(
            &env.home.join(".cursor").join("mcp.json"),
            "mcpServers",
            mcp_entry(env),
        ),
        Tool::Antigravity => antigravity_legacy_configs(&env.home).iter().fold(
            put_json_entry(&antigravity_config(&env.home), "mcpServers", mcp_entry(env)),
            |outcome, legacy| {
                combine(
                    outcome,
                    put_json_entry(legacy, "mcpServers", mcp_entry(env)),
                )
            },
        ),
        Tool::GeminiCli => put_json_entry(
            &env.home.join(".gemini").join("settings.json"),
            "mcpServers",
            mcp_entry(env),
        ),
        Tool::OpenCode => put_json_entry(
            &opencode_config(&env.home),
            "mcp",
            json!({
                "type": "local",
                "command": [env.traz_bin.display().to_string(), "mcp"],
                "enabled": true,
            }),
        ),
    };
    steps.push(Step {
        what: "MCP server",
        outcome: mcp,
    });

    if tool == Tool::ClaudeCode {
        let before = crate::claude_settings::installed_claude_hooks(&env.project);
        let outcome =
            match crate::claude_settings::install_claude_hooks(&env.project, &env.traz_bin) {
                Ok(_) if before.iter().all(|(_, on)| *on) && hooks_point_at(env) => {
                    Outcome::Unchanged
                }
                Ok(_) => Outcome::Done,
                Err(e) => Outcome::Failed(format!("{e:#}")),
            };
        steps.push(Step {
            what: "work recording hooks",
            outcome,
        });
    }

    steps.push(Step {
        what: tool.rules_file(),
        outcome: rules(env, tool),
    });
    steps
}

/// Whether the installed Claude Code hooks already run this binary.
fn hooks_point_at(env: &Env) -> bool {
    std::fs::read_to_string(crate::claude_settings::settings_path(&env.project))
        .is_ok_and(|t| mentions(&t, &env.traz_bin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_known_by_the_name_of_its_client() {
        for (name, tool) in [
            ("claude-code", Some(Tool::ClaudeCode)),
            ("Claude", Some(Tool::ClaudeCode)),
            ("codex-mcp-client", Some(Tool::Codex)),
            ("cursor-vscode", Some(Tool::Cursor)),
            ("antigravity-client", Some(Tool::Antigravity)),
            ("gemini-cli-mcp-client", Some(Tool::GeminiCli)),
            ("gemini-cli-mcp-client-traz", Some(Tool::GeminiCli)),
            ("opencode", Some(Tool::OpenCode)),
            ("claude-ai", None),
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

    fn fixture() -> Fixture {
        let root = std::env::temp_dir().join(format!("traz_setup_{}", uuid::Uuid::new_v4()));
        let (home, project) = (root.join("home"), root.join("project"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let env = Env {
            home,
            project,
            traz_bin: PathBuf::from("/opt/traz/bin/traz"),
            find_command: no_commands,
        };
        Fixture { root, env }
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
        assert_eq!(Tool::from_id("Antigravity"), Some(Tool::Antigravity));
        assert_eq!(Tool::from_id("notepad"), None);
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
        assert_eq!(
            steps[0],
            Step {
                what: "MCP server",
                outcome: Outcome::Done
            }
        );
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
        let path = opencode_config(&f.env.home);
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
            serde_json::from_str(&std::fs::read_to_string(opencode_config(&f.env.home)).unwrap())
                .unwrap();
        assert_eq!(v["mcp"]["traz"]["type"], "local");
        assert_eq!(v["mcp"]["traz"]["command"][1], "mcp");
        assert_eq!(v["mcp"]["traz"]["enabled"], true);
    }

    #[test]
    fn rules_are_added_once_after_existing_instructions() {
        let f = fixture();
        std::fs::write(f.env.project.join("AGENTS.md"), "# Our rules\nUse tabs.\n").unwrap();
        assert_eq!(rules(&f.env, Tool::Codex), Outcome::Done);
        assert_eq!(
            rules(&f.env, Tool::OpenCode),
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
            r#"command: "F:/rust/bin/traz.exe""#,
            Path::new(r"F:\rust\bin\traz.exe")
        ));
        assert!(!mentions("command: traz", Path::new("/opt/traz/bin/traz")));
    }
}
