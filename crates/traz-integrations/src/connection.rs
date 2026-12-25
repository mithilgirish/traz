//! Whether the AI tools on this computer start traz, by what their settings say.

use crate::settings_file::{entry_in, read, traz_entry};
use crate::setup::{
    Env, Tool, WARP_SERVERS, antigravity_legacy_configs, mentions, run_for_a_while, same_path,
    servers_file,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// How an AI tool is connected to traz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// It starts the traz that runs now.
    This,
    /// It starts traz with this command, or finds it at this address.
    Other(String),
    /// It would start this, which is not on this computer.
    Broken(String),
    /// Somebody switched traz off in the tool.
    Off,
    /// The tool does not know traz.
    None,
}

/// How `tool` is connected to traz in the project of `env`. Nothing is changed.
pub fn connection(env: &Env, tool: Tool) -> Connection {
    match entry(env, tool) {
        Some(entry) => judge(env, &entry),
        None => Connection::None,
    }
}

/// What the settings of `tool` say about the server that is called traz.
fn entry(env: &Env, tool: Tool) -> Option<Value> {
    let in_project = |file: &str| traz_entry(&env.project.join(file));
    match tool {
        Tool::ClaudeCode => of_claude(env).or_else(|| by_its_command(env, "claude")),
        Tool::Codex => of_codex(env).or_else(|| by_its_command(env, "codex")),
        Tool::Warp => [".mcp.json", ".agents/.mcp.json", WARP_SERVERS]
            .into_iter()
            .find_map(in_project),
        Tool::OpenCode => entry_in(&servers_file(env, tool)?, "mcp"),
        Tool::Antigravity => traz_entry(&servers_file(env, tool)?).or_else(|| {
            let older = antigravity_legacy_configs(&env.home);
            older.iter().find_map(|path| traz_entry(path))
        }),
        Tool::Cursor => {
            in_project(".cursor/mcp.json").or_else(|| traz_entry(&servers_file(env, tool)?))
        }
        Tool::GeminiCli | Tool::Copilot | Tool::Kiro => traz_entry(&servers_file(env, tool)?),
    }
}

/// Claude Code has servers for one project, shared ones in the project, and those for
/// every project. The first one counts.
fn of_claude(env: &Env) -> Option<Value> {
    let folder = (env.folder_variable)("CLAUDE_CONFIG_DIR").unwrap_or_else(|| env.home.clone());
    let settings = read(&folder.join(".claude.json")).unwrap_or_default();
    let projects = settings["projects"].as_object().into_iter().flatten();
    let mut here = projects.filter(|(folder, _)| same_path(folder, &env.project));
    here.find_map(|(_, project)| project["mcpServers"].get("traz").cloned())
        .or_else(|| traz_entry(&env.project.join(".mcp.json")))
        .or_else(|| settings["mcpServers"].get("traz").cloned())
}

fn of_codex(env: &Env) -> Option<Value> {
    let text = std::fs::read_to_string(env.codex_folder().join("config.toml")).ok()?;
    let settings: Value = toml::from_str(&text).ok()?;
    settings["mcp_servers"].get("traz").cloned()
}

/// What the tool's own command says. It is slower, but knows more places than traz,
/// such as plugins and what a company sets for everybody.
fn by_its_command(env: &Env, command: &str) -> Option<Value> {
    let program = (env.find_command)(command)?;
    let said = run_for_a_while(&program, &["mcp", "get", "traz"], &env.project)?;
    Some(json!({ "command": command_in(&said)? }))
}

/// "  Command: /usr/bin/traz" is `/usr/bin/traz`.
fn command_in(said: &str) -> Option<&str> {
    let mut lines = said.lines().filter_map(|line| line.split_once(':'));
    let (_, command) = lines.find(|(name, _)| name.trim().eq_ignore_ascii_case("command"))?;
    Some(command.trim()).filter(|command| !command.is_empty())
}

fn judge(env: &Env, entry: &Value) -> Connection {
    if entry["disabled"] == true || entry["enabled"] == false {
        return Connection::Off;
    }
    let command = match &entry["command"] {
        Value::Array(parts) => parts.first().and_then(Value::as_str),
        command => command.as_str(),
    };
    let Some(command) = command else {
        let address = entry["url"].as_str().or(entry["httpUrl"].as_str());
        return address.map_or(Connection::None, |url| Connection::Other(url.to_owned()));
    };
    if mentions(command, &env.traz_bin) {
        return Connection::This;
    }
    // The tool puts something else in the place of these.
    if command.starts_with('~') || command.contains(['$', '%']) {
        return Connection::Other(command.to_owned());
    }
    let program = if command.contains(['/', '\\']) {
        on_disk(&env.project.join(command))
    } else {
        (env.find_command)(command)
    };
    match program {
        Some(program) if is_same_file(&program, &env.traz_bin) => Connection::This,
        Some(_) => Connection::Other(command.to_owned()),
        None => Connection::Broken(command.to_owned()),
    }
}

/// The program at `path`. On Windows, its name can be without `.exe`.
fn on_disk(path: &Path) -> Option<PathBuf> {
    let mut whole = path.as_os_str().to_owned();
    whole.push(std::env::consts::EXE_SUFFIX);
    [path.to_owned(), PathBuf::from(whole)]
        .into_iter()
        .find(|path| path.is_file())
}

/// Whether both are the same program: a package manager puts a link on the PATH.
fn is_same_file(a: &Path, b: &Path) -> bool {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    real(a).is_some_and(|a| Some(a) == real(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::setup;

    fn env(root: &Path) -> Env {
        let (home, project) = (root.join("home"), root.join("project"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        Env {
            home,
            folder: project.clone(),
            project,
            // A program that is there.
            traz_bin: std::env::current_exe().unwrap(),
            find_command: |_| None,
            folder_variable: |_| None,
            wants_live: false,
        }
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Settings with a server called traz that `entry` describes.
    fn servers(entry: Value) -> String {
        json!({ "mcpServers": { "other": { "command": "x" }, "traz": entry } }).to_string()
    }

    #[test]
    fn what_setup_writes_is_a_connection() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        for tool in [
            Tool::Cursor,
            Tool::Antigravity,
            Tool::GeminiCli,
            Tool::OpenCode,
            Tool::Copilot,
            Tool::Kiro,
        ] {
            assert_eq!(connection(&env, tool), Connection::None, "{tool:?}");
            setup(&env, tool);
            assert_eq!(connection(&env, tool), Connection::This, "{tool:?}");
        }

        assert_eq!(connection(&env, Tool::Warp), Connection::None);
        let ours = json!({ "command": env.traz_bin.display().to_string(), "args": ["mcp"] });
        write(&env.project.join(WARP_SERVERS), &servers(ours));
        assert_eq!(connection(&env, Tool::Warp), Connection::This);
    }

    #[test]
    fn claude_code_takes_the_server_nearest_to_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        let of = || connection(&env, Tool::ClaudeCode);
        assert_eq!(of(), Connection::None);

        let ours = json!({ "command": env.traz_bin.display().to_string(), "args": ["mcp"] });
        let gone = |name: &str| format!("/gone/{name}/traz");
        let settings = env.home.join(".claude.json");
        write(&settings, &servers(ours.clone()));
        assert_eq!(of(), Connection::This);

        let shared = env.project.join(".mcp.json");
        write(&shared, &servers(json!({ "command": gone("shared") })));
        assert_eq!(of(), Connection::Broken(gone("shared")));

        let here = env.project.display().to_string().replace('\\', "/");
        let mut all = json!({ "mcpServers": { "traz": ours }, "projects": {} });
        all["projects"]["/somewhere/else"] =
            json!({ "mcpServers": { "traz": { "command": gone("else") } } });
        write(&settings, &all.to_string());
        assert_eq!(of(), Connection::Broken(gone("shared")));
        all["projects"][here] = json!({ "mcpServers": { "traz": { "command": gone("own") } } });
        write(&settings, &all.to_string());
        assert_eq!(of(), Connection::Broken(gone("own")));
    }

    #[test]
    fn codex_has_its_servers_in_toml() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        let settings = env.home.join(".codex").join("config.toml");
        write(
            &settings,
            "model = \"o\"\n[mcp_servers.other]\ncommand = \"x\"\n",
        );
        assert_eq!(connection(&env, Tool::Codex), Connection::None);
        let bin = env.traz_bin.display();
        let ours = format!("[mcp_servers.traz]\ncommand = '{bin}'\nargs = [\"mcp\"]\n");
        write(&settings, &ours);
        assert_eq!(connection(&env, Tool::Codex), Connection::This);
        write(&settings, &format!("{ours}enabled = false\n"));
        assert_eq!(connection(&env, Tool::Codex), Connection::Off);
    }

    #[test]
    fn a_server_is_judged_by_what_it_starts() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = env(dir.path());
        let other = dir
            .path()
            .join(format!("old{}", std::env::consts::EXE_SUFFIX));
        write(&other, "");
        let other = other.display().to_string();
        let without_end = other.trim_end_matches(".exe").to_owned();
        let of = |env: &Env, entry: Value| judge(env, &entry);
        let other_one = |command: &str| Connection::Other(command.to_owned());
        for (entry, expected) in [
            (json!({ "command": &other }), other_one(&other)),
            (json!({ "command": &without_end }), other_one(&without_end)),
            (json!({ "command": [&other, "mcp"] }), other_one(&other)),
            (json!({ "command": "~/bin/traz" }), other_one("~/bin/traz")),
            (json!({ "url": "http://x/mcp" }), other_one("http://x/mcp")),
            (
                json!({ "command": "traz" }),
                Connection::Broken("traz".into()),
            ),
            (
                json!({ "command": &other, "disabled": true }),
                Connection::Off,
            ),
            (
                json!({ "command": [&other], "enabled": false }),
                Connection::Off,
            ),
            (json!({}), Connection::None),
            (json!("traz"), Connection::None),
        ] {
            assert_eq!(of(&env, entry.clone()), expected, "{entry}");
        }

        // From the PATH, and it is the one that runs.
        env.find_command = |name| std::env::current_exe().ok().filter(|_| name == "traz");
        assert_eq!(of(&env, json!({ "command": "traz" })), Connection::This);
    }

    #[test]
    fn the_command_of_a_tool_says_what_it_starts() {
        let claude = "traz:\n  Scope: User config (available in all your projects)\n  \
                      Status: ✓ Connected\n  Type: stdio\n  Command: C:\\bin\\traz.exe\n  Args: mcp\n";
        assert_eq!(command_in(claude), Some("C:\\bin\\traz.exe"));
        let codex =
            "traz\n  enabled: true\n  transport: stdio\n  command: /opt/traz\n  args: mcp\n";
        assert_eq!(command_in(codex), Some("/opt/traz"));
        assert_eq!(command_in("No MCP server named 'traz' found."), None);
        assert_eq!(command_in("command:\n"), None);
    }
}
