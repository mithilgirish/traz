//! An MCP client that starts the real `traz mcp`, as an AI tool does.
//!
//! It checks every line that traz writes to stdout. One that is no message would break
//! the connection to a real client, too.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;

/// The name that the client gives itself.
pub const NAME: &str = "claude-code";

/// How long traz may take for one answer. If it never comes, a test has to fail instead
/// of waiting forever.
const PATIENCE: Duration = Duration::from_secs(60);

/// A Git repository with a memory of its own, apart from all others on this computer.
pub struct Project {
    dir: TempDir,
}

impl Project {
    pub fn new() -> Self {
        let project = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(project.memory().parent().unwrap()).unwrap();
        let mut git = project.command("git");
        let made = git.args(["init", "--quiet", "--initial-branch=main"]);
        assert!(made.status().unwrap().success());
        project
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    /// The database.
    pub fn memory(&self) -> PathBuf {
        self.folder().join(".traz").join("traz.db")
    }

    /// Give the project these settings, as the text of its `config.toml`.
    pub fn configure(&self, settings: &str) {
        fs::write(self.memory().with_file_name("config.toml"), settings).unwrap();
    }

    /// `traz` in this project, with these arguments.
    pub fn traz(&self, arguments: &[&str]) -> Command {
        let mut traz = self.command(env!("CARGO_BIN_EXE_traz"));
        traz.args(arguments);
        traz
    }

    pub fn mcp(&self) -> Command {
        self.traz(&["mcp"])
    }

    /// `program` in this project, without the settings of whoever runs the tests.
    fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command.current_dir(self.folder());
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            if ["TRAZ_", "GIT_"].iter().any(|own| text.starts_with(own)) {
                command.env_remove(&name);
            }
        }
        command
            .env("TRAZ_SAFETY_DIR", self.dir.path().join("safety"))
            .env("TRAZ_LIVE_DB", self.dir.path().join("live.db"));
        command
    }
}

/// A connection to a traz of its own.
pub struct Client {
    traz: Child,
    stdin: Option<ChildStdin>,
    /// What traz writes to stdout, line by line.
    lines: Receiver<Vec<u8>>,
    /// All that it wrote to stderr, once it has ended.
    log: Option<JoinHandle<String>>,
    /// The ID of the last request.
    id: i64,
    /// The tools that were called.
    pub called: BTreeSet<String>,
}

impl Client {
    /// Start `traz`, without a word to it.
    pub fn start(mut traz: Command) -> Self {
        let traz = traz
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut traz = traz.spawn().unwrap();
        let mut stdout = BufReader::new(traz.stdout.take().unwrap());
        let mut stderr = traz.stderr.take().unwrap();
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            loop {
                let mut line = Vec::new();
                let read = stdout.read_until(b'\n', &mut line);
                if !matches!(read, Ok(1..)) || sender.send(line).is_err() {
                    break;
                }
            }
        });
        let log = thread::spawn(move || {
            let mut log = Vec::new();
            let _ = stderr.read_to_end(&mut log);
            String::from_utf8_lossy(&log).into_owned()
        });
        Self {
            stdin: traz.stdin.take(),
            traz,
            lines,
            log: Some(log),
            id: 0,
            called: BTreeSet::new(),
        }
    }

    /// Start `traz`, and say hello as MCP wants it.
    pub fn connect(traz: Command) -> Self {
        let mut client = Self::start(traz);
        let [latest, ..] = traz_mcp::VERSIONS;
        client.initialize(latest);
        client
    }

    /// Say hello in this `version` of MCP. Returns what traz says about itself.
    pub fn initialize(&mut self, version: &str) -> Value {
        let about = json!({
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": { "name": NAME, "version": "1.0.0" },
        });
        let hello = self.ask("initialize", about);
        // An answer to this would be taken for the one to the next request.
        self.send(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
        hello
    }

    /// Call `tool`, which has to work. Returns its text.
    pub fn call(&mut self, tool: &str, arguments: Value) -> String {
        self.called.insert(tool.to_owned());
        let call = json!({ "name": tool, "arguments": arguments });
        let result = self.ask("tools/call", call);
        match &result["content"][0]["text"] {
            Value::String(text) if result["isError"].is_null() => text.clone(),
            _ => self.fail(&format!("{tool} answers {result}")),
        }
    }

    /// The result of a request, which has to have one.
    pub fn ask(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = json!(self.id);
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send(format!("{request}\n").as_bytes());
        let mut answer = self.receive(&id);
        match answer.get_mut("result") {
            Some(result) => result.take(),
            None => self.fail(&format!("{method} is answered with {answer}")),
        }
    }

    /// Send these bytes as they are.
    pub fn send(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().unwrap();
        if let Err(e) = stdin.write_all(bytes).and_then(|()| stdin.flush()) {
            self.fail(&format!("traz does not listen any more: {e}"));
        }
    }

    /// The next message from traz, which has to be the answer to the request `id`.
    pub fn receive(&mut self, id: &Value) -> Value {
        match self.next_message() {
            Some(answer) if answer["id"] == *id => answer,
            Some(other) => self.fail(&format!("not the answer to {id}, but {other}")),
            None => self.fail(&format!("traz ended before it answered {id}")),
        }
    }

    /// The next message from traz, or `None` once it has ended.
    fn next_message(&mut self) -> Option<Value> {
        let line = match self.lines.recv_timeout(PATIENCE) {
            Ok(line) => line,
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => self.fail("traz does not answer"),
        };
        match answer_in(&line) {
            Ok(answer) => Some(answer),
            Err(why) => {
                let line = String::from_utf8_lossy(&line);
                self.fail(&format!("{why}, but on stdout: {line:?}"))
            }
        }
    }

    /// Say no more. traz still answers what it was asked before.
    pub fn hang_up(&mut self) {
        self.stdin = None;
    }

    /// End the connection as MCP wants it from a client. traz has to end by itself then,
    /// without another word on stdout. Returns its log.
    pub fn close(mut self) -> String {
        self.hang_up();
        if let Some(message) = self.next_message() {
            self.fail(&format!("nobody asked for {message}"));
        }
        let end = self.traz.wait().unwrap();
        let log = self.take_log();
        assert!(end.success(), "traz ended with {end}. Its log:\n{log}");
        log
    }

    /// End the test with what traz said about it.
    fn fail(&mut self, why: &str) -> ! {
        let _ = self.traz.kill();
        panic!("{why}\nThe log of traz:\n{}", self.take_log());
    }

    fn take_log(&mut self) -> String {
        let log = self.log.take().map(JoinHandle::join);
        log.and_then(Result::ok).unwrap_or_default()
    }
}

/// The answer in a `line` of stdout, or why it is none.
fn answer_in(line: &[u8]) -> Result<Value, String> {
    let line = std::str::from_utf8(line).map_err(|e| format!("not UTF-8: {e}"))?;
    let line = line.strip_suffix('\n').ok_or("a line without an end")?;
    let answer: Value = serde_json::from_str(line).map_err(|e| format!("not JSON: {e}"))?;
    let has = |part: &str| answer.get(part).is_some();
    if answer["jsonrpc"] == "2.0" && has("id") && has("result") != has("error") {
        Ok(answer)
    } else {
        Err("no answer of JSON-RPC".to_owned())
    }
}
