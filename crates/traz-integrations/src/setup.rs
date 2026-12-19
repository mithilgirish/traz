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

    /// The project file the tool's agent reads its instructions from.
    pub fn rules_file(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "CLAUDE.md",
            Tool::Codex | Tool::OpenCode => "AGENTS.md",
            Tool::Cursor => ".cursorrules",
            Tool::Antigravity => ".agents/rules/traz.md",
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
                self.has("agy")
                    || self.has("antigravity")
                    || antigravity_config(home).parent().is_some_and(Path::is_dir)
            }
            Tool::GeminiCli => self.has("gemini"),
            Tool::OpenCode => self.has("opencode") || opencode_dir(home).is_dir(),
        }
    }

    /// The installed tools.
    pub fn detected(&self) -> Vec<Tool> {
        Tool::ALL.into_iter().filter(|t| self.detects(*t)).collect()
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
    let text = std::fs::read_to_string(path).unwrap_or_default();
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
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| {
            std::fs::write(
                path,
                serde_json::to_string_pretty(&config).unwrap_or_default() + "\n",
            )
        });
    match written {
        Ok(()) => Outcome::Done,
        Err(e) => Outcome::Failed(format!("could not write {}: {e}", path.display())),
    }
}

fn antigravity_config(home: &Path) -> PathBuf {
    home.join(".gemini")
        .join("antigravity")
        .join("mcp_config.json")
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
    let (registered, current) = run(&program, &["mcp", "get", "traz"], &env.project);
    if registered && mentions(&current, &env.traz_bin) {
        return Outcome::Unchanged;
    }
    if registered {
        // Registered with another command (an older traz, or `traz` on the
        // PATH): replace it so the tool starts this binary.
        let mut remove = vec!["mcp", "remove", "traz"];
        if command == "claude" {
            remove.extend(["-s", "user"]);
        }
        run(&program, &remove, &env.project);
    }
    let mut args: Vec<&str> = add.to_vec();
    args.extend(["--", bin.as_str(), "mcp"]);
    match run(&program, &args, &env.project) {
        (true, _) => Outcome::Done,
        (false, out) if registered && out.to_lowercase().contains("already exists") => {
            Outcome::Manual(format!(
                "traz is registered in {command} with another command; remove it with \
                 `{command} mcp remove traz`, then run `traz setup {}`",
                if command == "claude" {
                    "claude"
                } else {
                    command
                }
            ))
        }
        (false, out) => Outcome::Failed(format!(
            "`{command} {}` failed: {}",
            args.join(" "),
            out.trim()
        )),
    }
}

/// Add traz's rules to the tool's project instructions file, unless they are
/// there already.
fn rules(env: &Env, tool: Tool) -> Outcome {
    let path = env.project.join(tool.rules_file());
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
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
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| std::fs::write(&path, content));
    match written {
        Ok(()) => Outcome::Done,
        Err(e) => Outcome::Failed(format!("could not write {}: {e}", path.display())),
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
        Tool::Antigravity => {
            put_json_entry(&antigravity_config(&env.home), "mcpServers", mcp_entry(env))
        }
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
    fn json_configured_tools_get_the_server_once_and_keep_other_servers() {
        let f = fixture();
        let path = f.env.home.join(".gemini/antigravity/mcp_config.json");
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
        let rules = std::fs::read_to_string(f.env.project.join(".agents/rules/traz.md")).unwrap();
        assert!(rules.contains("traz_add"));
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
    fn binary_paths_match_whatever_the_slashes() {
        assert!(mentions(
            r#"command: "F:/rust/bin/traz.exe""#,
            Path::new(r"F:\rust\bin\traz.exe")
        ));
        assert!(!mentions("command: traz", Path::new("/opt/traz/bin/traz")));
    }
}
