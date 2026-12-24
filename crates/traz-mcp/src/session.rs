//! Per-connection MCP session state.
//!
//! Each MCP client launches its own `traz mcp` process over stdio, so one
//! process serves exactly one client. The client names itself in the
//! `initialize` request (`params.clientInfo.name`, e.g. `claude-code`); that
//! name is used as the owner (`tool`) of every event this session writes, so
//! later operations can tell one client's memory from another's.

use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, PoisonError};
use traz_core::{EventOwner, Note};

use crate::active::Live;

/// Environment variable that pins the client name for this server process.
///
/// Set it in the MCP server config (e.g. `"env": {"TRAZ_CLIENT_NAME": "claude"}`)
/// to override what the client reports, for example behind an MCP proxy or to
/// match the platform name used by `traz hook`.
pub const CLIENT_NAME_ENV: &str = "TRAZ_CLIENT_NAME";

/// Owner used when neither the client nor the call identifies the writer.
pub const UNKNOWN_TOOL: &str = "unknown";

/// Longest client name kept, in characters (Unicode scalar values). Real
/// client names are short; the cap keeps hostile or buggy clients from
/// storing arbitrary blobs.
const MAX_CLIENT_NAME_CHARS: usize = 64;

/// Most bytes of a raw client name that are examined. Anything past this is
/// not a plausible client name, and the bound keeps normalization cheap for
/// very large inputs made mostly of separators.
const MAX_CLIENT_NAME_SCAN_BYTES: usize = 4096;

/// Longest accepted `tool` argument, in bytes: the same limit the database
/// applies to the `tool` column.
pub const MAX_TOOL_ARG_BYTES: usize = traz_db::MAX_FIELD_LEN;

/// The client as described in its `initialize` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    /// Normalized client name (see [`normalize_client_name`]).
    pub name: String,
    /// Client version, if sent. Logged only; not stored on events.
    pub version: Option<String>,
}

/// State for one MCP connection.
#[derive(Debug, Default)]
pub struct McpSession {
    /// Whether experimental tools are exposed.
    pub experimental: bool,
    /// Where it is kept what the coding agents are doing, if it is.
    pub(crate) live: Option<Live>,
    /// Client identity from `initialize`, once received.
    client: Option<ClientInfo>,
    /// Normalized `TRAZ_CLIENT_NAME`, which takes precedence over `client`.
    client_override: Option<String>,
    /// The internal notes whose text this client knows, each with the revision
    /// it knows.
    notes_read: Mutex<HashMap<i64, i64>>,
}

impl McpSession {
    /// Create a session. `client_override` is the raw `TRAZ_CLIENT_NAME`
    /// value, if any; it is normalized here and ignored if it normalizes to
    /// nothing.
    pub fn new(experimental: bool, client_override: Option<&str>) -> Self {
        Self {
            experimental,
            live: None,
            client: None,
            client_override: client_override.and_then(normalize_client_name),
            notes_read: Mutex::default(),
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

    /// Remember that the client has seen `note` as it is now.
    pub fn note_was_read(&self, note: &Note) {
        let mut read = self
            .notes_read
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        read.insert(note.id, note.revision);
    }

    /// The revision in which the client last saw the note `id`, if it did.
    pub fn revision_read(&self, id: i64) -> Option<i64> {
        let read = self
            .notes_read
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        read.get(&id).copied()
    }

    /// The name this session writes events under, if the session knows it:
    /// `TRAZ_CLIENT_NAME` first, then the client from `initialize`.
    pub fn session_tool(&self) -> Option<&str> {
        self.client_override
            .as_deref()
            .or(self.client.as_ref().map(|c| c.name.as_str()))
    }

    /// The name to run a destructive operation (one that deletes memory)
    /// under. Unlike [`resolve_tool`](Self::resolve_tool) there is no
    /// fallback: without a client identity, or with the reserved name
    /// [`UNKNOWN_TOOL`] that unidentified clients share, the operation must
    /// not run, because it could not be scoped to this client's own memory.
    pub fn destructive_scope_tool(&self) -> Result<&str, MissingClientIdentity> {
        match self.session_tool() {
            Some(UNKNOWN_TOOL) => Err(MissingClientIdentity::ReservedName),
            Some(tool) => Ok(tool),
            None => Err(MissingClientIdentity::NotSent),
        }
    }

    /// Resolve the `tool` to store for an event, given the value the caller
    /// passed (if any).
    ///
    /// Precedence: `TRAZ_CLIENT_NAME` > client from `initialize` > the
    /// caller's `tool` argument > [`UNKNOWN_TOOL`]. The session identity wins
    /// over the argument because the argument is self-reported by the model
    /// and varies between calls ("claude", "Claude", "claude-code"), while
    /// the owner must be stable for ownership-scoped operations to work.
    ///
    /// A missing or blank argument counts as absent. An argument longer than
    /// [`MAX_TOOL_ARG_BYTES`] (after trimming) is rejected whether or not the
    /// session has an identity, before anything is copied.
    pub fn resolve_tool(
        &self,
        explicit: Option<&str>,
    ) -> Result<ResolvedTool, ToolArgumentTooLong> {
        let explicit = explicit.map(str::trim).filter(|t| !t.is_empty());
        if let Some(arg) = explicit
            && arg.len() > MAX_TOOL_ARG_BYTES
        {
            return Err(ToolArgumentTooLong { len: arg.len() });
        }
        Ok(match (self.session_tool(), explicit) {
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
        })
    }

    /// Owner for events this session writes on its own behalf (checkpoints,
    /// rollup summaries), with an optional subagent. Falls back to
    /// [`UNKNOWN_TOOL`]; writing is not destructive.
    pub fn owner(&self, agent_id: Option<&str>) -> EventOwner {
        EventOwner::new(self.session_tool().unwrap_or(UNKNOWN_TOOL))
            .with_agent(agent_id.map(str::to_string))
    }
}

/// Why a destructive operation cannot be scoped to this client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingClientIdentity {
    /// The client sent no usable `clientInfo.name` and `TRAZ_CLIENT_NAME` is unset.
    NotSent,
    /// The client's name is the reserved fallback [`UNKNOWN_TOOL`].
    ReservedName,
}

impl fmt::Display for MissingClientIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let why = match self {
            MissingClientIdentity::NotSent => {
                "this MCP client did not send clientInfo.name in initialize"
            }
            MissingClientIdentity::ReservedName => {
                "this MCP client identified itself as 'unknown', the name reserved for unidentified clients"
            }
        };
        write!(
            f,
            "This operation deletes memory, so traz must know which client is calling, but {why}. \
             Set TRAZ_CLIENT_NAME in this MCP server's configuration, for example \
             \"env\": {{\"TRAZ_CLIENT_NAME\": \"my-client\"}}, then restart the server."
        )
    }
}

impl std::error::Error for MissingClientIdentity {}

/// A `tool` argument longer than [`MAX_TOOL_ARG_BYTES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolArgumentTooLong {
    /// Length of the (trimmed) argument, in bytes.
    pub len: usize,
}

impl fmt::Display for ToolArgumentTooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Argument 'tool' is too long ({} bytes; the limit is {} bytes)",
            self.len, MAX_TOOL_ARG_BYTES
        )
    }
}

impl std::error::Error for ToolArgumentTooLong {}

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
/// `-`, trims `-` from both ends, and keeps at most
/// [`MAX_CLIENT_NAME_CHARS`] characters (cutting at a character, never inside
/// one). Only the first [`MAX_CLIENT_NAME_SCAN_BYTES`] bytes are examined.
/// Returns `None` if nothing usable remains. `"claude-code"` is unchanged;
/// `"Visual Studio Code"` becomes `"visual-studio-code"`. Normalizing an
/// already normalized name returns it unchanged.
pub fn normalize_client_name(raw: &str) -> Option<String> {
    let raw = prefix_on_char_boundary(raw, MAX_CLIENT_NAME_SCAN_BYTES);
    // Lowercasing can lengthen a character's UTF-8 encoding, so this is only
    // a capacity hint; `len` below is what enforces the cap.
    let mut out = String::with_capacity(raw.len().min(MAX_CLIENT_NAME_CHARS * 4));
    let mut len = 0; // characters in `out`
    let mut pending_sep = false;

    for ch in raw.chars().flat_map(char::to_lowercase) {
        if !(ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-')) {
            pending_sep = true;
            continue;
        }
        // Leading dashes would be trimmed anyway; skipping them keeps room
        // under the cap for real characters.
        if len == 0 && ch == '-' {
            continue;
        }
        let sep = pending_sep && len > 0 && !out.ends_with('-');
        let needed = 1 + usize::from(sep);
        if len + needed > MAX_CLIENT_NAME_CHARS {
            break;
        }
        if sep {
            out.push('-');
        }
        out.push(ch);
        len += needed;
        pending_sep = false;
    }

    let trimmed_len = out.trim_end_matches('-').len();
    out.truncate(trimmed_len);
    (!out.is_empty()).then_some(out)
}

/// The longest prefix of `s` that is at most `max_bytes` long and ends on a
/// character boundary.
fn prefix_on_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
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
        let resolve = |s: &McpSession, t| s.resolve_tool(t).unwrap();
        assert_eq!(
            resolve(&none, None),
            ResolvedTool {
                tool: UNKNOWN_TOOL.into(),
                reported_tool: None
            }
        );
        // No identity: caller's value is kept verbatim (pre-existing behaviour).
        assert_eq!(
            resolve(&none, Some(" Claude ")),
            ResolvedTool {
                tool: "Claude".into(),
                reported_tool: None
            }
        );

        let mut s = McpSession::new(false, None);
        s.record_initialize(Some(&init_params("claude-code")));
        // Identity wins; differing claim is preserved.
        assert_eq!(
            resolve(&s, Some("claude")),
            ResolvedTool {
                tool: "claude-code".into(),
                reported_tool: Some("claude".into())
            }
        );
        // Same name (after normalization) is not recorded as a differing claim.
        assert_eq!(
            resolve(&s, Some("Claude-Code")),
            ResolvedTool {
                tool: "claude-code".into(),
                reported_tool: None
            }
        );
        // Blank argument is treated as absent.
        assert_eq!(
            resolve(&s, Some("  ")),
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

    // ── normalize_client_name boundaries ────────────────────────────────────

    fn n(raw: &str) -> Option<String> {
        normalize_client_name(raw)
    }

    /// Invariants every normalized name satisfies.
    fn assert_invariants(raw: &str) {
        if let Some(out) = n(raw) {
            assert!(
                out.chars().count() <= MAX_CLIENT_NAME_CHARS,
                "{} chars",
                out.chars().count()
            );
            assert!(!out.is_empty());
            assert!(!out.starts_with('-') && !out.ends_with('-'), "{out:?}");
            assert!(
                out.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-')),
                "{out:?}"
            );
            assert_eq!(
                n(&out).as_deref(),
                Some(out.as_str()),
                "not idempotent for {out:?}"
            );
        }
    }

    #[test]
    fn normalize_empty_and_unusable_inputs() {
        for raw in [
            "",
            "   ",
            "\t\n",
            "///",
            " - - ",
            "\u{0}\u{1}\u{7f}",
            "!!!***",
        ] {
            assert_eq!(n(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn normalize_lengths_around_the_cap() {
        let a = |k: usize| "a".repeat(k);
        assert_eq!(n(&a(63)), Some(a(63)));
        assert_eq!(n(&a(64)), Some(a(64)));
        assert_eq!(n(&a(65)), Some(a(64)));
        // 63 chars, a separator, another char: the separator and the char do
        // not both fit, so neither is added (this used to yield 65 chars).
        assert_eq!(n(&format!("{} x", a(63))), Some(a(63)));
        // 62 chars + separator + char fits exactly.
        assert_eq!(n(&format!("{} x", a(62))), Some(format!("{}-x", a(62))));
    }

    #[test]
    fn normalize_separators() {
        assert_eq!(n("a   b").as_deref(), Some("a-b"));
        assert_eq!(n("a / \\ b").as_deref(), Some("a-b"));
        assert_eq!(n("  --a b--  ").as_deref(), Some("a-b"));
        assert_eq!(n("a\u{0}b\u{1f}c").as_deref(), Some("a-b-c"));
        // Leading dashes do not use up the cap.
        let dashed = format!("{}{}", "-".repeat(100), "b".repeat(64));
        assert_eq!(n(&dashed), Some("b".repeat(64)));
    }

    #[test]
    fn normalize_unicode() {
        assert_eq!(n("Ünïcödé Client").as_deref(), Some("ünïcödé-client"));
        assert_eq!(
            n("日本語クライアント").as_deref(),
            Some("日本語クライアント")
        );
        // Multibyte characters near the cap are counted as characters, not bytes.
        let e = "é".repeat(70);
        assert_eq!(n(&e), Some("é".repeat(64)));
        let mixed = format!("{} 日", "é".repeat(63));
        assert_eq!(n(&mixed), Some("é".repeat(63)));
        // Lowercasing that expands one character into two ('İ' -> "i\u{307}")
        // still respects the cap; the combining mark is not kept.
        let expanding = "İ".repeat(100);
        assert_invariants(&expanding);
        assert!(n(&expanding).unwrap().chars().count() <= MAX_CLIENT_NAME_CHARS);
    }

    #[test]
    fn normalize_very_large_input_is_bounded() {
        let huge = "Z".repeat(10_000_000);
        assert_eq!(n(&huge), Some("z".repeat(64)));
        // Only the scan window is examined: a name hidden past it is ignored.
        let hidden = format!("{}name", " ".repeat(MAX_CLIENT_NAME_SCAN_BYTES));
        assert_eq!(n(&hidden), None);
        // The window never splits a character.
        let multibyte = "é".repeat(MAX_CLIENT_NAME_SCAN_BYTES);
        assert_invariants(&multibyte);
    }

    #[test]
    fn normalize_known_client_names_are_stable() {
        for name in [
            "claude-code",
            "cursor-vscode",
            "codex-mcp-client",
            "gemini-cli",
            "zed",
            "vscode",
        ] {
            assert_eq!(n(name).as_deref(), Some(name));
        }
    }

    #[test]
    fn normalize_invariants_hold_across_varied_inputs() {
        let pieces = [
            "a", "Z", " ", "-", ".", "_", "/", "é", "İ", "ß", "日", "\u{0}", "🚀", "--",
        ];
        // Deterministic pseudo-random strings of varied lengths.
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..2000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let len = (seed % 90) as usize;
            let raw: String = (0..len)
                .map(|i| pieces[((seed >> (i % 60)) as usize + i) % pieces.len()])
                .collect();
            assert_invariants(&raw);
            assert_eq!(n(&raw), n(&raw), "deterministic");
        }
    }

    // ── tool argument bound ─────────────────────────────────────────────────

    #[test]
    fn tool_argument_limit_is_in_bytes_and_applies_with_or_without_identity() {
        let mut identified = McpSession::new(false, None);
        identified.record_initialize(Some(&init_params("claude-code")));
        let anonymous = McpSession::new(false, None);

        let exact = "t".repeat(MAX_TOOL_ARG_BYTES);
        let over = "t".repeat(MAX_TOOL_ARG_BYTES + 1);
        // 'é' is 2 bytes: 251 of them are 502 bytes but only 251 characters.
        let multibyte = "é".repeat(MAX_TOOL_ARG_BYTES / 2 + 1);
        for s in [&identified, &anonymous] {
            assert!(s.resolve_tool(Some(&exact)).is_ok());
            assert_eq!(
                s.resolve_tool(Some(&over)),
                Err(ToolArgumentTooLong {
                    len: MAX_TOOL_ARG_BYTES + 1
                })
            );
            assert_eq!(
                s.resolve_tool(Some(&multibyte)),
                Err(ToolArgumentTooLong {
                    len: multibyte.len()
                })
            );
            // Missing and blank arguments still work.
            assert!(s.resolve_tool(None).is_ok());
            assert!(s.resolve_tool(Some("   ")).is_ok());
        }
        // A rejection leaves the session identity untouched.
        assert_eq!(identified.session_tool(), Some("claude-code"));
        // The error never echoes the input.
        let msg = identified
            .resolve_tool(Some(&over))
            .unwrap_err()
            .to_string();
        assert!(!msg.contains(&over[..20]), "{msg}");
    }

    // ── destructive operations ──────────────────────────────────────────────

    #[test]
    fn destructive_scope_requires_a_real_identity() {
        let none = McpSession::new(false, None);
        assert_eq!(
            none.destructive_scope_tool(),
            Err(MissingClientIdentity::NotSent)
        );
        assert!(
            none.destructive_scope_tool()
                .unwrap_err()
                .to_string()
                .contains("TRAZ_CLIENT_NAME")
        );

        let mut reserved = McpSession::new(false, None);
        reserved.record_initialize(Some(&init_params("Unknown")));
        assert_eq!(
            reserved.destructive_scope_tool(),
            Err(MissingClientIdentity::ReservedName)
        );

        let mut ok = McpSession::new(false, None);
        ok.record_initialize(Some(&init_params("cursor")));
        assert_eq!(ok.destructive_scope_tool(), Ok("cursor"));
        assert_eq!(
            McpSession::new(false, Some("pinned")).destructive_scope_tool(),
            Ok("pinned")
        );
    }
}
