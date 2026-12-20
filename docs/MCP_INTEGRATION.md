# MCP Integration

traz gives AI tools its timeline through the Model Context Protocol (MCP). This page covers traz v0.1.0.

## The server

```bash
traz mcp
```

Your AI tool starts this itself once it's configured; you don't run it by hand. It talks over stdin and stdout and uses the project's `.traz/traz.db` when the tool starts it in your project folder.

When a tool connects, traz sends it short instructions: read the latest events at the start of a session, log decisions and fixes with `traz_add`, and save a checkpoint when the chat gets long. Tools that support server instructions follow them without extra setup. For the others, `traz init` can add the same rules to `CLAUDE.md`, `AGENTS.md` and `.cursorrules`.

## Tools

| Tool | What it does |
|---|---|
| `traz_recent` | The latest events. Start a session with this. |
| `traz_recap` | What happened in the last N hours |
| `traz_context` | A summary of recent work, or only what relates to a `query` |
| `traz_search` | Events matching words, and by meaning when embeddings are on |
| `traz_show` | Everything about one event |
| `traz_diff` | The patch recorded with one event |
| `traz_stats` | Event counts by tool |
| `traz_add` | Record a fix, decision or refactor |
| `traz_checkpoint` | Save where a session got to, so a new chat can pick it up |

Three more are off by default because they may change: `traz_timeline`, `traz_delete` and `traz_compress`. Set `TRAZ_EXPERIMENTAL=1` in the server's environment to turn them on.

### Shorter output

`traz_recent`, `traz_context` and `traz_recap` take `format: "dense"`, which returns one compact line per event instead of markdown. Agents that read history often should use it. `max_tokens` cuts the output to a budget, and `deduplicate: true` merges near-duplicate events.

### Checkpoints

When a chat gets long, the agent calls `traz_checkpoint` with a summary of where things stand, and you start a new chat. The new session calls `traz_recent`, finds the checkpoint, and carries on from it.

## Connect your tool

`traz setup <tool>` prints these steps. For Claude Code, Codex and Antigravity it also offers to run the command for you. Restart the tool afterwards.

### Claude Code

```bash
claude mcp add traz -- traz mcp
```

### OpenAI Codex CLI

```bash
codex mcp add traz -- traz mcp
```

Or add to `~/.codex/config.toml`:

```toml
[mcp_servers.traz]
command = "traz"
args = ["mcp"]
```

### Antigravity

```bash
agy mcp add traz -- traz mcp
```

Check it with `agy mcp list`.

### Cursor

Add to `~/.cursor/mcp.json`, or to `.cursor/mcp.json` in your project:

```json
{
  "mcpServers": {
    "traz": {
      "command": "traz",
      "args": ["mcp"]
    }
  }
}
```

### Gemini CLI

Add to `~/.gemini/settings.json`:

```json
{
  "mcpServers": {
    "traz": {
      "command": "traz",
      "args": ["mcp"]
    }
  }
}
```

### OpenCode

Add to `~/.config/opencode/opencode.jsonc`, or `opencode.jsonc` in your project:

```json
{
  "mcp": {
    "traz": {
      "type": "local",
      "command": ["traz", "mcp"],
      "enabled": true
    }
  }
}
```

### Any other MCP tool

Configure a stdio server with the command `traz` and the argument `mcp`.

Tools without MCP can use the REST API instead: run `traz serve` and use `http://localhost:4000/events`.
