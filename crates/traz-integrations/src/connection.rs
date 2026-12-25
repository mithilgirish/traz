//! Whether the AI tools on this computer start traz, by what their settings say.

use crate::git::is_tracked;
use crate::settings_file::{entry_in, read, traz_entry};
use crate::setup::{
    Env, Tool, WARP_SERVERS, antigravity_legacy_configs, run_for_a_while, same_path, servers_file,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// How an AI tool is connected to traz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// It starts the traz that runs now.
    This,
    /// It starts another traz, or finds one at an address.
    Other(Server),
    /// What it would start is not on this computer.
    Broken(Server),
    /// Somebody switched traz off in the tool.
    Off,
    /// The tool does not know traz.
    None,
}

/// What a tool takes for traz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// The command, or an address.
    pub command: String,
    /// The file of the project that says so, if `traz setup` leaves it alone: others on
    /// the project can use it, too.
    pub file: Option<&'static str>,
}

/// What the settings of a tool say about the server that is called traz.
struct Entry {
    server: Value,
    /// As in [`Server`].
    file: Option<&'static str>,
}

impl Entry {
    /// From settings that `traz setup` changes.
    fn own(server: Value) -> Self {
        Self { server, file: None }
    }
}

/// How `tool` is connected to traz in the project of `env`. Nothing is changed.
pub fn connection(env: &Env, tool: Tool) -> Connection {
    match entry(env, tool) {
        Some(entry) => judge(env, &entry),
        None => Connection::None,
    }
}

/// What `tool` goes by in the project of `env`: its settings there come first.
fn entry(env: &Env, tool: Tool) -> Option<Entry> {
    let in_project = |files: &[&'static str], section: &str| {
        files.iter().find_map(|&file| {
            Some(Entry {
                server: entry_in(&env.project.join(file), section)?,
                file: Some(file),
            })
        })
    };
    let for_all = |section: &str| {
        let file = servers_file(env, tool)?;
        entry_in(&file, section).map(Entry::own)
    };
    let servers = "mcpServers";
    match tool {
        Tool::ClaudeCode => of_claude(env).or_else(|| by_its_command(env, "claude")),
        Tool::Codex => of_codex(env).or_else(|| by_its_command(env, "codex")),
        Tool::Warp => {
            let files = [".mcp.json", ".agents/.mcp.json", WARP_SERVERS];
            let mut entry = in_project(&files, servers)?;
            // Setup changes this one if it is only for this computer.
            if entry.file == Some(WARP_SERVERS) && !is_tracked(&env.project, WARP_SERVERS) {
                entry.file = None;
            }
            Some(entry)
        }
        Tool::OpenCode => {
            in_project(&["opencode.jsonc", "opencode.json"], "mcp").or_else(|| for_all("mcp"))
        }
        Tool::Antigravity => for_all(servers).or_else(|| {
            let older = antigravity_legacy_configs(&env.home);
            older
                .iter()
                .find_map(|path| traz_entry(path))
                .map(Entry::own)
        }),
        Tool::Cursor => in_project(&[".cursor/mcp.json"], servers).or_else(|| for_all(servers)),
        Tool::GeminiCli => {
            in_project(&[".gemini/settings.json"], servers).or_else(|| for_all(servers))
        }
        Tool::Kiro => {
            in_project(&[".kiro/settings/mcp.json"], servers).or_else(|| for_all(servers))
        }
        Tool::Copilot => for_all(servers),
    }
}

/// Claude Code has servers for one project, shared ones in the project, and those for
/// every project. The first one counts that is not switched off.
fn of_claude(env: &Env) -> Option<Entry> {
    let folder = (env.folder_variable)("CLAUDE_CONFIG_DIR").unwrap_or_else(|| env.home.clone());
    let settings = read(&folder.join(".claude.json")).unwrap_or_default();
    let projects = settings["projects"].as_object().into_iter().flatten();
    let here: Vec<&Value> = projects
        .filter(|(folder, _)| same_path(folder, &env.project))
        .map(|(_, project)| project)
        .collect();
    let has_traz = |settings: &Value, list: &str| {
        let names = settings[list].as_array();
        names.is_some_and(|names| names.iter().any(|name| name == "traz"))
    };
    let off = || Some(Entry::own(json!({ "disabled": true })));
    if here.iter().any(|it| has_traz(it, "disabledMcpServers")) {
        return off();
    }
    let mut own = here.iter().filter_map(|it| it["mcpServers"].get("traz"));
    if let Some(server) = own.next() {
        return Some(Entry::own(server.clone()));
    }

    // Claude Code asks before it starts the servers of the project.
    let shared = traz_entry(&env.project.join(".mcp.json"));
    let is_rejected = || {
        let list = "disabledMcpjsonServers";
        let of_project = env.project.join(".claude");
        let files = [
            env.claude_folder().join("settings.json"),
            of_project.join("settings.json"),
            of_project.join("settings.local.json"),
        ];
        let mut settings = files.iter().filter_map(|file| read(file));
        here.iter().any(|it| has_traz(it, list)) || settings.any(|it| has_traz(&it, list))
    };
    let is_off = shared.is_some() && is_rejected();
    if let Some(server) = shared.filter(|_| !is_off) {
        return Some(Entry {
            server,
            file: Some(".mcp.json"),
        });
    }
    let for_all = settings["mcpServers"].get("traz").cloned();
    match for_all {
        None if is_off => off(),
        server => server.map(Entry::own),
    }
}

fn of_codex(env: &Env) -> Option<Entry> {
    let text = std::fs::read_to_string(env.codex_folder().join("config.toml")).ok()?;
    let settings: Value = toml::from_str(&text).ok()?;
    let server = settings["mcp_servers"].get("traz").cloned();
    server.map(Entry::own)
}

/// What the tool's own command says. It is slower, but knows more places than traz,
/// such as plugins and what a company sets for everybody.
fn by_its_command(env: &Env, command: &str) -> Option<Entry> {
    let program = (env.find_command)(command)?;
    let said = run_for_a_while(&program, &["mcp", "get", "traz"], &env.project)?;
    let server = json!({ "command": command_in(&said)? });
    Some(Entry::own(server))
}

/// "  Command: /usr/bin/traz" is `/usr/bin/traz`.
fn command_in(said: &str) -> Option<&str> {
    let mut lines = said.lines().filter_map(|line| line.split_once(':'));
    let (_, command) = lines.find(|(name, _)| name.trim().eq_ignore_ascii_case("command"))?;
    Some(command.trim()).filter(|command| !command.is_empty())
}

fn judge(env: &Env, entry: &Entry) -> Connection {
    let Entry { server, file } = entry;
    if server["disabled"] == true || server["enabled"] == false {
        return Connection::Off;
    }
    let what = |command: &str| Server {
        command: command.to_owned(),
        file: *file,
    };
    let command = match &server["command"] {
        Value::Array(parts) => parts.first().and_then(Value::as_str),
        command => command.as_str(),
    };
    let Some(command) = command else {
        let address = server["url"].as_str().or(server["httpUrl"].as_str());
        return address.map_or(Connection::None, |url| Connection::Other(what(url)));
    };
    if same_path(command, &env.traz_bin) {
        return Connection::This;
    }
    // The tool puts something else in the place of these.
    if command.starts_with('~') || command.contains(['$', '%']) {
        return Connection::Other(what(command));
    }
    let program = if command.contains(['/', '\\']) {
        on_disk(&env.project.join(command))
    } else {
        (env.find_command)(command)
    };
    match program {
        Some(program) if starts(&program, &env.traz_bin) => Connection::This,
        Some(_) => Connection::Other(what(command)),
        None => Connection::Broken(what(command)),
    }
}

/// Whether `program` starts the traz at `bin`: a package manager puts a link to it on the
/// PATH, and npm a script.
fn starts(program: &Path, bin: &Path) -> bool {
    if is_same_file(program, bin) {
        return true;
    }
    let Some(script) = npm_script(bin) else {
        return false;
    };
    // On Windows, npm makes small files that start the script.
    let is_small = std::fs::metadata(program).is_ok_and(|file| file.len() < 10_000);
    is_same_file(program, &script)
        || is_small && std::fs::read_to_string(program).is_ok_and(|text| text.contains(NPM_SCRIPT))
}

/// The script with which npm starts traz.
const NPM_SCRIPT: &str = "run-traz.js";

/// Where that is, if npm installed the traz at `bin`: `node_modules/.bin_real/traz` in the
/// folder of the script.
fn npm_script(bin: &Path) -> Option<PathBuf> {
    let package = bin.ancestors().nth(3)?;
    let script = package.join(NPM_SCRIPT);
    script.is_file().then_some(script)
}

/// The program at `path`. On Windows, its name can be without `.exe`.
fn on_disk(path: &Path) -> Option<PathBuf> {
    let mut whole = path.as_os_str().to_owned();
    whole.push(std::env::consts::EXE_SUFFIX);
    [path.to_owned(), PathBuf::from(whole)]
        .into_iter()
        .find(|path| path.is_file())
}

/// Whether both are the same file, or links to it.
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
        let broken = |name: &str, file| {
            let command = gone(name);
            Connection::Broken(Server { command, file })
        };
        let settings = env.home.join(".claude.json");
        write(&settings, &servers(ours.clone()));
        assert_eq!(of(), Connection::This);

        let shared = env.project.join(".mcp.json");
        write(&shared, &servers(json!({ "command": gone("shared") })));
        assert_eq!(of(), broken("shared", Some(".mcp.json")));

        let here = env.project.display().to_string().replace('\\', "/");
        let mut all = json!({ "mcpServers": { "traz": ours }, "projects": {} });
        all["projects"]["/somewhere/else"] =
            json!({ "mcpServers": { "traz": { "command": gone("else") } } });
        write(&settings, &all.to_string());
        assert_eq!(of(), broken("shared", Some(".mcp.json")));
        all["projects"][&here] = json!({ "mcpServers": { "traz": { "command": gone("own") } } });
        write(&settings, &all.to_string());
        assert_eq!(of(), broken("own", None));
        all["projects"][&here]["disabledMcpServers"] = json!(["other", "traz"]);
        write(&settings, &all.to_string());
        assert_eq!(of(), Connection::Off);
    }

    #[test]
    fn a_server_of_the_project_can_be_rejected_in_claude_code() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        let of = || connection(&env, Tool::ClaudeCode);
        let ours = json!({ "command": env.traz_bin.display().to_string(), "args": ["mcp"] });
        write(&env.project.join(".mcp.json"), &servers(ours.clone()));
        assert_eq!(of(), Connection::This);

        let rejected = json!({ "disabledMcpjsonServers": ["traz"] });
        let local = env.project.join(".claude").join("settings.local.json");
        write(&local, &rejected.to_string());
        assert_eq!(of(), Connection::Off);
        std::fs::remove_file(&local).unwrap();
        assert_eq!(of(), Connection::This);

        let here = env.project.display().to_string();
        let mut all = json!({ "projects": {} });
        all["projects"][here] = rejected;
        let settings = env.home.join(".claude.json");
        write(&settings, &all.to_string());
        assert_eq!(of(), Connection::Off);
        // The one for every project is still there.
        all["mcpServers"] = json!({ "traz": ours });
        write(&settings, &all.to_string());
        assert_eq!(of(), Connection::This);
    }

    #[test]
    fn the_settings_of_the_project_come_first() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path());
        for (tool, file, section) in [
            (Tool::Cursor, ".cursor/mcp.json", "mcpServers"),
            (Tool::GeminiCli, ".gemini/settings.json", "mcpServers"),
            (Tool::Kiro, ".kiro/settings/mcp.json", "mcpServers"),
            (Tool::OpenCode, "opencode.jsonc", "mcp"),
        ] {
            setup(&env, tool);
            let mut settings = json!({});
            settings[section] = json!({ "traz": { "command": "/gone/traz" } });
            write(&env.project.join(file), &settings.to_string());
            let expected = Connection::Broken(Server {
                command: "/gone/traz".to_owned(),
                file: Some(file),
            });
            assert_eq!(connection(&env, tool), expected);
        }
    }

    #[test]
    fn npm_starts_traz_with_a_script() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = env(dir.path());
        let package = dir.path().join("node_modules").join("traz");
        env.traz_bin = package.join("node_modules").join(".bin_real").join("traz");
        write(&env.traz_bin, "the program");
        let script = package.join("run-traz.js");
        let shim = dir.path().join("traz.cmd");
        write(
            &shim,
            r#""%_prog%" "%dp0%\node_modules\traz\run-traz.js" %*"#,
        );
        let of = |command: &Path| {
            let server = json!({ "command": command.display().to_string() });
            judge(&env, &Entry::own(server))
        };
        assert_ne!(of(&shim), Connection::This, "npm did not install this traz");
        write(&script, "run()");
        assert_eq!(of(&script), Connection::This);
        assert_eq!(of(&shim), Connection::This);
        let other = dir.path().join("other");
        write(&other, "another program");
        assert_ne!(of(&other), Connection::This);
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
        let of = |env: &Env, server: Value| judge(env, &Entry::own(server));
        let server = |command: &str| Server {
            command: command.to_owned(),
            file: None,
        };
        let other_one = |command: &str| Connection::Other(server(command));
        // The path of the traz that runs is only a part of this one.
        let longer = format!("{}-0.1.0", env.traz_bin.display());
        for (entry, expected) in [
            (json!({ "command": &other }), other_one(&other)),
            (json!({ "command": &without_end }), other_one(&without_end)),
            (json!({ "command": [&other, "mcp"] }), other_one(&other)),
            (json!({ "command": "~/bin/traz" }), other_one("~/bin/traz")),
            (json!({ "url": "http://x/mcp" }), other_one("http://x/mcp")),
            (
                json!({ "command": "traz" }),
                Connection::Broken(server("traz")),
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
            (
                json!({ "command": &longer }),
                Connection::Broken(server(&longer)),
            ),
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
