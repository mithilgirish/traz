//! Per-connection MCP session state.
//!
//! Each MCP client launches its own `traz mcp` process over stdio, so one
//! process serves exactly one client. The client names itself in the
//! `initialize` request (`params.clientInfo.name`, e.g. `claude-code`); that
//! name is used as the owner (`tool`) of every event this session writes, so
//! later operations can tell one client's memory from another's.

use serde_json::Value;
use traz_core::EventOwner;

/// Environment variable that pins the client name for this server process.
///
/// Set it in the MCP server config (e.g. `"env": {"TRAZ_CLIENT_NAME": "claude"}`)
/// to override what the client reports, for example behind an MCP proxy or to
/// match the platform name used by `traz hook`.
pub const CLIENT_NAME_ENV: &str = "TRAZ_CLIENT_NAME";

/// Owner used when neither the client nor the call identifies the writer.
pub const UNKNOWN_TOOL: &str = "unknown";

/// Longest client name kept, in characters. Real client names are short;
/// the cap keeps hostile or buggy clients from storing arbitrary blobs.
const MAX_CLIENT_NAME_CHARS: usize = 64;

/// The client as described in its `initialize` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    /// Normalized client name (see [`normalize_client_name`]).
    pub name: String,
    /// Client version, if sent. Logged only; not stored on events.
    pub version: Option<String>,
}

/// State for one MCP connection.
#[derive(Debug, Clone, Default)]
pub struct McpSession {
    /// Whether experimental tools are exposed.
    pub experimental: bool,
    /// Client identity from `initialize`, once received.
    client: Option<ClientInfo>,
    /// Normalized `TRAZ_CLIENT_NAME`, which takes precedence over `client`.
    client_override: Option<String>,
}

impl McpSession {
    /// Create a session. `client_override` is the raw `TRAZ_CLIENT_NAME`
    /// value, if any; it is normalized here and ignored if it normalizes to
    /// nothing.
    pub fn new(experimental: bool, client_override: Option<&str>) -> Self {
        Self {
            experimental,
            client: None,
            client_override: client_override.and_then(normalize_client_name),
        }
    }

    /// Create a session from the process environment.
    pub fn from_env(experimental: bool) -> Self {
        let raw = std::env::var(CLIENT_NAME_ENV).ok();
        Self::new(experimental, raw.as_deref())
    }

    /// Record the client named in an `initialize` request's params.
    ///
    /// Returns the recorded client, or `None` if the request carried no
    /// usable `clientInfo.name` (the previous identity, if any, is kept).
    pub fn record_initialize(&mut self, params: Option<&Value>) -> Option<&ClientInfo> {
        let info = params?.get("clientInfo")?;
        let name = normalize_client_name(info.get("name")?.as_str()?)?;
        let version = info
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| v.chars().take(MAX_CLIENT_NAME_CHARS).collect());
        self.client = Some(ClientInfo { name, version });
        self.client.as_ref()
    }

    /// The name this session writes events under, if the session knows it:
    /// `TRAZ_CLIENT_NAME` first, then the client from `initialize`.
    pub fn session_tool(&self) -> Option<&str> {
        self.client_override
            .as_deref()
            .or(self.client.as_ref().map(|c| c.name.as_str()))
    }

    /// Resolve the `tool` to store for an event, given the value the caller
    /// passed (if any).
    ///
    /// Precedence: `TRAZ_CLIENT_NAME` > client from `initialize` > the
    /// caller's `tool` argument > [`UNKNOWN_TOOL`]. The session identity wins
    /// over the argument because the argument is self-reported by the model
    /// and varies between calls ("claude", "Claude", "claude-code"), while
    /// the owner must be stable for ownership-scoped operations to work.
    pub fn resolve_tool(&self, explicit: Option<&str>) -> ResolvedTool {
        let explicit = explicit.map(str::trim).filter(|t| !t.is_empty());
        match (self.session_tool(), explicit) {
            (Some(session), Some(reported)) => {
                let differs = normalize_client_name(reported).as_deref() != Some(session);
                ResolvedTool {
                    tool: session.to_string(),
                    reported_tool: differs.then(|| reported.to_string()),
                }
            }
            (Some(session), None) => ResolvedTool {
                tool: session.to_string(),
                reported_tool: None,
            },
            // No session identity: keep the caller's value as-is, as before.
            (None, Some(reported)) => ResolvedTool {
                tool: reported.to_string(),
                reported_tool: None,
            },
            (None, None) => ResolvedTool {
                tool: UNKNOWN_TOOL.to_string(),
                reported_tool: None,
            },
        }
    }

    /// Owner for events this session writes on its own behalf (checkpoints,
    /// rollups), with an optional subagent.
    pub fn owner(&self, agent_id: Option<&str>) -> EventOwner {
        EventOwner::new(self.resolve_tool(None).tool).with_agent(agent_id.map(str::to_string))
    }
}

/// The `tool` to store for an event, plus the caller's differing claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTool {
    /// Value for the event's `tool` column.
    pub tool: String,
    /// The `tool` argument the caller passed, when it was overridden by the
    /// session identity and differs from it. Stored in metadata so nothing
    /// the caller sent is lost.
    pub reported_tool: Option<String>,
}

/// Normalize a client name into a stable identifier.
///
/// Lowercases, keeps letters, digits, `.`, `_` and `-`, turns every other
/// run of characters (spaces, slashes, control characters…) into a single
/// `-`, trims `-` from both ends, and caps the length. Returns `None` if
/// nothing usable remains. `"claude-code"` is unchanged; `"Visual Studio
/// Code"` becomes `"visual-studio-code"`.
pub fn normalize_client_name(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut pending_dash = false;
    for ch in raw.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            if pending_dash && !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch);
        } else {
            pending_dash = true;
        }
        if out.chars().count() >= MAX_CLIENT_NAME_CHARS {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn init_params(name: &str) -> Value {
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": name, "version": "1.2.3" }
        })
    }

    #[test]
    fn normalize_keeps_common_client_names() {
        assert_eq!(
            normalize_client_name("claude-code").as_deref(),
            Some("claude-code")
        );
        assert_eq!(
            normalize_client_name("cursor-vscode").as_deref(),
            Some("cursor-vscode")
        );
        assert_eq!(
            normalize_client_name("gemini_cli.v2").as_deref(),
            Some("gemini_cli.v2")
        );
    }

    #[test]
    fn normalize_slugifies_and_rejects_garbage() {
        assert_eq!(
            normalize_client_name("  Visual Studio Code ").as_deref(),
            Some("visual-studio-code")
        );
        assert_eq!(
            normalize_client_name("a / b\n\tc").as_deref(),
            Some("a-b-c")
        );
        assert_eq!(normalize_client_name("--x--").as_deref(), Some("x"));
        assert_eq!(normalize_client_name(""), None);
        assert_eq!(normalize_client_name("   "), None);
        assert_eq!(normalize_client_name("///"), None);
    }

    #[test]
    fn normalize_caps_length_without_splitting_characters() {
        let long = "é".repeat(500);
        let n = normalize_client_name(&long).unwrap();
        assert_eq!(n.chars().count(), MAX_CLIENT_NAME_CHARS);
    }

    #[test]
    fn initialize_records_client_identity() {
        let mut s = McpSession::new(false, None);
        assert!(s.session_tool().is_none());
        let info = s
            .record_initialize(Some(&init_params("claude-code")))
            .cloned();
        assert_eq!(
            info,
            Some(ClientInfo {
                name: "claude-code".into(),
                version: Some("1.2.3".into())
            })
        );
        assert_eq!(s.session_tool(), Some("claude-code"));
    }

    #[test]
    fn initialize_without_usable_client_info_keeps_previous_identity() {
        let mut s = McpSession::new(false, None);
        assert!(s.record_initialize(None).is_none());
        assert!(s.record_initialize(Some(&json!({}))).is_none());
        assert!(
            s.record_initialize(Some(&json!({"clientInfo": {"name": 42}})))
                .is_none()
        );
        assert!(s.session_tool().is_none());

        s.record_initialize(Some(&init_params("cursor")));
        assert!(
            s.record_initialize(Some(&json!({"clientInfo": {"name": "  "}})))
                .is_none()
        );
        assert_eq!(s.session_tool(), Some("cursor"));
    }

    #[test]
    fn env_override_beats_client_info() {
        let mut s = McpSession::new(false, Some(" Claude "));
        s.record_initialize(Some(&init_params("claude-code")));
        assert_eq!(s.session_tool(), Some("claude"));
        // A blank override is ignored.
        let mut blank = McpSession::new(false, Some("  "));
        blank.record_initialize(Some(&init_params("claude-code")));
        assert_eq!(blank.session_tool(), Some("claude-code"));
    }

    #[test]
    fn resolve_tool_precedence() {
        // No identity, no argument.
        let none = McpSession::new(false, None);
        assert_eq!(
            none.resolve_tool(None),
            ResolvedTool {
                tool: UNKNOWN_TOOL.into(),
                reported_tool: None
            }
        );
        // No identity: caller's value is kept verbatim (pre-existing behaviour).
        assert_eq!(
            none.resolve_tool(Some(" Claude ")),
            ResolvedTool {
                tool: "Claude".into(),
                reported_tool: None
            }
        );

        let mut s = McpSession::new(false, None);
        s.record_initialize(Some(&init_params("claude-code")));
        // Identity wins; differing claim is preserved.
        assert_eq!(
            s.resolve_tool(Some("claude")),
            ResolvedTool {
                tool: "claude-code".into(),
                reported_tool: Some("claude".into())
            }
        );
        // Same name (after normalization) is not recorded as a differing claim.
        assert_eq!(
            s.resolve_tool(Some("Claude-Code")),
            ResolvedTool {
                tool: "claude-code".into(),
                reported_tool: None
            }
        );
        // Blank argument is treated as absent.
        assert_eq!(
            s.resolve_tool(Some("  ")),
            ResolvedTool {
                tool: "claude-code".into(),
                reported_tool: None
            }
        );
    }

    #[test]
    fn owner_uses_session_identity_and_optional_agent() {
        let mut s = McpSession::new(false, None);
        s.record_initialize(Some(&init_params("codex-mcp-client")));
        assert_eq!(s.owner(None), EventOwner::new("codex-mcp-client"));
        assert_eq!(
            s.owner(Some("reviewer")),
            EventOwner::new("codex-mcp-client").with_agent(Some("reviewer".into()))
        );
        assert_eq!(s.owner(Some(" ")).agent_id, None);
    }
}
