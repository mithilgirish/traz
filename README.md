<p align="center">
  <img width="800" alt="traz" src="https://github.com/user-attachments/assets/f4b969a0-b23e-400b-a012-38f05e20973b" />
</p>

<p align="center">
  <strong>Trace. Context. Continuity.</strong><br/>
  <sub>A local-first engineering memory layer and MCP server that provides AI coding tools with a shared, persistent context architecture.</sub>
</p>

<p align="center">
  <a href="https://github.com/mithilgirish/traz/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" /></a>
  
  <img src="https://img.shields.io/badge/MCP-compatible-green" alt="MCP compatible" />
  <img src="https://img.shields.io/badge/SQLite-Local_First-purple" alt="SQLite" />
  <a href="https://traz.mithilgirish.dev"><img src="https://img.shields.io/badge/docs-traz.mithilgirish.dev-6366f1" alt="Documentation" /></a>
</p>

---

## Table of Contents
- [Overview](#overview)
- [The Context Fragmentation Problem](#the-context-fragmentation-problem)
- [Core Architecture & Design](#core-architecture--design)
- [Installation Guide](#installation-guide)
- [Initialization & Configuration](#initialization--configuration)
- [Command Line Interface Reference](#command-line-interface-reference)
  - [Ingestion Commands](#ingestion-commands)
  - [Exploration Commands](#exploration-commands)
  - [Maintenance Commands](#maintenance-commands)
- [Terminal User Interface (TUI)](#terminal-user-interface-tui)
- [Agent Integration (MCP)](#agent-integration-mcp)
  - [Supported AI Environments](#supported-ai-environments)
  - [Manual MCP Configuration](#manual-mcp-configuration)
- [Advanced Subsystems](#advanced-subsystems)
  - [Semantic Vector Search](#semantic-vector-search)
  - [Context Window Compression (Dense Format)](#context-window-compression-dense-format)
- [Security & Privacy](#security--privacy)
- [Troubleshooting & FAQ](#troubleshooting--faq)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [License](#license)

---

## Overview

`traz` is a local-first engineering memory layer designed specifically for AI-augmented development. 

By capturing debugging history, architectural decisions, file modifications, and workflow traces as you code, `traz` establishes a highly searchable, persistent context timeline. This timeline is stored in a local SQLite database (FTS5 keyword index plus optional on-device embeddings) and automatically exposed via the **Model Context Protocol (MCP)**. This enables any compatible AI agent (Claude Code, Codex, Grok Build, Antigravity, OpenCode) to instantly synchronize context without manual developer intervention or copy-pasting.

## The Context Fragmentation Problem

Modern software development increasingly relies on multiple, specialized AI agents. A standard workflow might involve:
1. Triaging a stack trace in Claude Code.
2. Refactoring a dense component within Grok Build (formerly Cursor).
3. Generating unit tests via a terminal agent like Codex or Antigravity.

At every tool boundary, context is lost. The AI in the IDE does not inherently know what the AI in the terminal just fixed. Every new session starts as an isolated environment, forcing developers to manually rebuild the context window.

`traz` resolves this by acting as a persistent context plane. It ensures that subsequent AI sessions—regardless of the tool—inherit the context of previous decisions, mitigating context loss, reducing LLM token duplication, and preventing regression of thought.

## Core Architecture & Design

The `traz` architecture is built upon three primary pillars:

1. **Local Timeline Engine (SQLite):** A zero-dependency, local-first storage mechanism. It tracks event schemas across sessions, ensuring that proprietary source code and architectural context never leave the local machine. There are no cloud accounts, no sync delays, and no vendor lock-in.
2. **Hybrid Vector Search:** Leverages the `fastembed-rs` library to execute ONNX-accelerated embedding generation locally. It implements Reciprocal Rank Fusion (RRF) to intelligently merge exact keyword matches (FTS5) with semantic vector similarity, ensuring high-fidelity context retrieval even when vocabulary drifts.
3. **MCP Server Integration:** Implements the open Model Context Protocol to serve context transparently to supported AI agents. By utilizing an engineered "Dense Output Format," it compresses context payload sizes by up to 75%, preserving valuable context window capacity for the LLM's actual reasoning process.

```mermaid
graph TD
    A[Claude Code] -->|stdio / MCP| C(traz MCP Server)
    B[Grok Build] -->|stdio / MCP| C
    D[CLI / Shell Hooks] -->|Commands| C
    C --> E[(SQLite + FTS5 DB)]
    C --> F[fastembed-rs ONNX]
    E --> G[Timeline Engine]
```

For an in-depth review of the underlying schema, migration logic, and RRF mathematics, please refer to the [Architecture Documentation](./docs/ARCHITECTURE.md). How fast it is, and how that is measured, is in the [Performance report](./docs/PERFORMANCE.md).

## Installation Guide

Select your preferred installation method:

### 1. Via NPM (Cross-Platform)
```bash
npm install -g @traz-dev/traz
```

### 2. Via Homebrew (macOS & Linux)
```bash
brew tap mithilgirish/traz
brew install traz
```

### 3. Standalone Installers (No dependencies required)
* **macOS & Linux (Shell):**
  ```bash
  curl --proto '=https' --tlsv1.2 -LsSf https://github.com/mithilgirish/traz/releases/latest/download/traz-installer.sh | sh
  ```
* **Windows (PowerShell):**
  ```powershell
  irm https://github.com/mithilgirish/traz/releases/latest/download/traz-installer.ps1 | iex
  ```

### 4. Via Cargo (Build from source)
Requires a recent stable Rust toolchain (the crates use the 2024 edition, so Rust 1.85 or newer):
```bash
cargo install --git https://github.com/mithilgirish/traz.git --tag v0.1.1 traz
```

> **Windows:** the bundled SQLite (`libsql-ffi`) build script runs `cp`, so Git for Windows' `usr\bin` folder must be on `PATH` while building (for example `C:\Program Files\Git\usr\bin`).

### Build from Source manually
For contributors or users requiring specific branch deployments:
```bash
git clone https://github.com/mithilgirish/traz.git
cd traz
cargo build --release

# Optional: Add to PATH systematically
sudo cp target/release/traz /usr/local/bin/
```

### Verification
Ensure the binary is correctly linked and the embedding model engine is accessible.
```bash
traz doctor
```

## Initialization & Configuration

Initialize `traz` within your repository to establish the local timeline directory (`.traz/`). This directory acts as the nexus for your project's history.

```bash
cd your-project
traz init
```

Running `traz init` performs the following automated steps:
1. Creates the `.traz/` local directory.
2. Initializes the SQLite schema (`traz.db`) and FTS5 full-text index.
3. Automatically appends `.traz/` to your `.gitignore` to prevent committing the database to remote version control.
4. Installs the git hooks and connects your AI tools, as described in [Agent Integration](#agent-integration-mcp).

From v0.1.2, you can also just type `traz` in a new project: it says what it would set up, and asks once.

### Tab completion

From v0.1.2, the Tab key can complete traz's commands and options: `traz se` becomes `traz search`. `traz completions` shows the line to add for zsh, bash, fish and PowerShell. See the [User Guide](./docs/USER_GUIDE.md#tab-completion).

## Command Line Interface Reference

The CLI is designed to be highly composable, scriptable for CI/CD integration, and readable for daily workflow monitoring.

### Ingestion Commands

**Log Manual Context:**
Append a manual note, architectural decision, or debugging trace directly to the timeline.
```bash
traz log "traced root cause of memory leak to unbounded queue growth in the worker pool"
```

**Add Structured Events:**
Useful for shell aliases or git hooks.
```bash
traz add --tool cursor --event-type bug_fix --title "Fixed auth race condition"
```

**Write Internal Notes (from v0.1.2):**
Rough notes, ideas and to-dos that you and your AI agents can both read and write, kept apart from the timeline. Each has a number, so you can tell an agent "do n3".
```bash
traz note try the new parser on a big repo   # write one down
traz notes                                   # open the notes page
traz notes done n3                           # mark one as done
```
See the [User Guide](./docs/USER_GUIDE.md#internal-notes).

**Look Up an Earlier Prompt (from v0.1.2):**
traz can save every prompt you give Claude Code, with the start of the reply, the branch and the files it changed. This is off until you turn it on.
```bash
traz prompts on                              # save them from now on
traz prompts search redis                    # find one again
traz prompts show p12                        # read it, and see what came of it
```
See the [User Guide](./docs/USER_GUIDE.md#saved-prompts).

### Exploration Commands

**View Recent Activity:**
Fetch the most recent events across all tools, newest first.
```console
$ traz recent --limit 5

  Recent Events (3)
  ───────────────────
  ◆  decision  Keep sessions in SQLite, not Redis  [cli · just now]
  │  type:  decision

  ◆  fix  Fixed JWT refresh race condition  [claude-code · just now]
  │  type:  bug_fix
  │  info:  Two requests refreshed the token at once; a mutex now guards the refresh.
  │  files: src/auth.rs

  ◆  feat  Updated auth middleware retry logic  [cursor · just now]
  │  type:  feature
  │  files: src/middleware/auth.rs
```

**Search Engineering History:**
Full-text search (SQLite FTS5, stemmed) over titles, summaries, tools, types and files, merged with semantic search when embeddings are enabled. Results cover the current branch, the branches it came from, and the main one.
```console
$ traz search auth

  [search] Search: "auth" (2 results)
  ─────────────────────────────────────
   1. Updated auth middleware retry logic
      Tool: cursor       Type: feature      Age: just now   Tags:

   2. Fixed JWT refresh race condition
      Tool: claude-code  Type: bug_fix      Age: just now   Tags:
```

**View Workflow Timeline:**
The whole timeline in order, oldest first, useful for writing PR descriptions or commit summaries.
```bash
traz timeline
```

**Time-Bounded AI Recap:**
Generate a time-bounded summary, commonly used for daily standups or morning synchronization.
```bash
$ traz recap --hours 24
```

**See What Your Agents Are Doing (from v0.1.2):**
Which coding agents work on this computer right now, on what and for how long, which one waits for you, and which one crashed.
```console
$ traz agents list

  Coding agents on this computer (3)
  ────────────────────────────────────
  ? Codex        waiting for the user for 1m  [shop · feat/cart · PID 18220 · 2 files]
                 Add a discount code
                 may it run `npm test`?
  ● Claude Code  running for 2m  [shop · feat/cart · PID 19404 · 1 file]
                 Fix the login form on mobile
  ✓ Grok Build   completed 1h ago after 12m  [blog · main]
                 Write the release post
```
`traz agents` opens this as a page that updates by itself. See the [User Guide](./docs/USER_GUIDE.md#coding-agents).

### Maintenance Commands

**Checkpoints and Rollback:**
Mark where you are, and later forget what one tool wrote since its own last checkpoint. Other tools' events, and other branches, are left alone.
```bash
traz checkpoint --message "completed auth migration"
traz rollback                      # back to the CLI's last checkpoint
traz rollback --tool cursor        # back to Cursor's last checkpoint
```

**Rewind a Branch:**
Delete every event recorded after `#42` on the current branch (`--all-branches` for every branch).
```bash
traz rewind 42
```

From v0.1.2, commands that delete events (`rollback`, `rewind`, `rollup`, `compress`, `delete` and `undo`) list them and ask first. `--yes` skips the question; scripts need it.

**Backups:**
traz backs up the database before anything deletes events, and keeps the newest 5 automatic backups.
```bash
traz backup            # take one now
traz backup --list     # list backups, newest first
traz restore <backup>  # bring one back (the current state is backed up first)
```

From v0.1.2, traz also keeps a daily [safety copy](./docs/USER_GUIDE.md#safety-copies) of each project's memory in your user data folder, because `git clean -xdf` deletes `.traz/` with everything in it. If that happens, `traz init` brings the memory back.

**Remove stored secrets** (from v0.1.2):
traz hides secrets before it stores anything. If an older version stored some, this removes them from the database, its backups and its safety copies.
```bash
traz scrub --dry-run   # show what holds secrets
traz scrub             # remove them, after a question
traz scrub --secret    # also remove a text that traz asks you for
```

**Backfill Embeddings:**
Generate all missing vector embeddings now, for example those of events from before you turned semantic search on. From v0.1.2, the MCP server also adds missing ones while it runs.
```bash
traz backfill-embeddings
```

## Terminal User Interface (TUI)

For an interactive, visually structured view of the repository's history and AI traces, `traz` ships with a native TUI.

```bash
traz tui
```

The TUI provides:
- Split-pane navigation of historical checkpoints.
- Interactive filtering by AI tool, event type, or timestamp.
- Detailed inspection of specific debug logs or diffs associated with an event.
- Internal notes with a simple editor, on a page of their own (from v0.1.2; press `Tab`, or run `traz notes`).
- Your coding agents, live: what each of them is doing, in all your projects (from v0.1.2; press `a`, or run `traz agents`).
- Cuby's room, which shows what your project did: a book for every decision, a firefly for every fixed bug, and Cuby typing along while Claude Code works (from v0.1.2; press `Shift+Tab`, or run `traz cuby play`).

## Agent Integration (MCP)

`traz` acts as an MCP stdio server.

### One command sets everything up

```bash
cd your-project
traz init
```

`traz init` finds the AI coding tools you have installed, asks once, and connects each of them:

| Tool | What `traz init` does |
|---|---|
| Claude Code | Registers the MCP server, installs hooks that record each turn that edits files (your prompt, Claude's reply, the files and their diff), adds rules to `CLAUDE.md` |
| Codex | Registers the MCP server (`codex mcp add`), adds rules to `AGENTS.md` |
| Grok Build, formerly Cursor (app, and from v0.1.2 `grok` in the terminal) | Adds the server to `~/.cursor/mcp.json`, which it still reads, adds rules to `AGENTS.md` (up to v0.1.1 to `.cursorrules`) |
| Antigravity (`agy` CLI and app) | Adds the server to `~/.gemini/config/mcp_config.json` (and to an older `~/.gemini/antigravity/mcp_config.json` that is in use), adds rules to `AGENTS.md` |
| OpenCode | Adds the server to `~/.config/opencode/opencode.jsonc`, adds rules to `AGENTS.md` |
| GitHub Copilot (CLI and VS Code), from v0.1.2 | Registers the MCP server (`copilot mcp add`, or in `~/.copilot/mcp-config.json` without the CLI), adds rules to `AGENTS.md` |
| Kiro (IDE and CLI), from v0.1.2 | Registers the MCP server (`kiro-cli mcp add`, or in `~/.kiro/settings/mcp.json` without the CLI), adds rules to `AGENTS.md` |
| Warp, from v0.1.2 | Adds the server to the project's `.warp/.mcp.json`, which git ignores, and rules to `AGENTS.md` (or your `WARP.md`). You start the server in Warp's settings |

Gemini CLI is not offered: Google stopped serving it to Google AI Pro, Ultra and free users on June 18, 2026; the Antigravity CLI (`agy`) replaces it. On a paid plan (Gemini Code Assist Standard or Enterprise, or a paid API key), `traz setup gemini` still connects it.

From v0.1.2 it also adds hooks with which these tools tell traz [what they are doing](./docs/USER_GUIDE.md#coding-agents), except for Warp, and Kiro on Windows. Codex runs them only after you trust them: type `/hooks` in it.

It also installs git hooks that record every commit, the commits a merging `git pull` brings in (so PRs merged on GitHub are recorded too), branch switches and pushes. Pulls with `--rebase`, and a fresh clone, run no hook that sees the new commits; `traz capture --range <from>..<to>` records those. If the repository uses `core.hooksPath` (a shared or committed hooks folder, or a hook manager such as husky), traz leaves it alone and says what to add.

Every step is safe to repeat: run `traz init` again to repair anything, for example after moving traz. Other settings in those files are kept, and a file traz cannot safely rewrite (one with comments, or invalid JSON) is left alone with instructions printed instead. `traz doctor` shows what is connected.

```bash
traz init --yes                 # no question (for scripts)
traz init --tools claude,codex  # only these tools
traz init --no-tools            # only the project and git hooks
traz init --here                # a memory for one folder of a repository (from v0.1.2)
traz setup codex                # set up (or repair) one tool
```

### Manual MCP Configuration

For other MCP clients (and up to v0.1.1 for GitHub Copilot, Kiro and Warp), configure your agent to execute `traz` with the `mcp` subcommand.

**Example `mcp.json` structure:**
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

Once configured, the AI tool will automatically query the `traz` server on initialization, retrieve the latest checkpoints, and restore context natively. For further details, refer to the [Agent Integration Guide](./docs/AGENT_INTEGRATION.md).

## Advanced Subsystems

### Semantic Vector Search

Semantic search is opt-in. After `traz init --with-embeddings` (one-time ~90MB model download), `traz` generates local embeddings for ingested events using an ONNX-accelerated MiniLM model (`fastembed-rs`), and `traz backfill-embeddings` covers older events. From v0.1.2, saving an event does not wait for the model: the MCP server or the next search adds its embedding. Results from keyword (FTS5) and semantic search are merged with Reciprocal Rank Fusion and listed in rank order. Similarity is computed by a linear scan, which is fast for typical personal timelines (thousands of events) but is not an ANN index.

```bash
$ traz search "database connection pooling"

[search] Search: "database connection pooling" (2 results)
─────────────────────────────────────────────
 1. Added pg_bouncer for connections
    Tool: cursor       Type: commit     Age: 3d ago     Tags: #db

 2. Re-architected connection lifecycle
    Tool: codex        Type: refactor   Age: 1w ago     Tags: #db #performance
```

### Context Window Compression (Dense Format)

Long-running projects accumulate extensive, verbose timelines. Standard JSON serialization of this data rapidly depletes an LLM's context window.

`traz` implements a `--dense` formatting protocol over MCP. Instead of passing nested JSON arrays to the agent, the server parses the historical data into an ultra-compact plaintext format, stripping redundant schema keys and whitespace. This methodology consistently compresses context payload sizes by **60% to 75%**.

## Security & Privacy

- **Local only.** Memory is a SQLite database in your project (`.traz/traz.db`, git-ignored) or in your user data folder. traz has no account, no telemetry and no server of its own; the only download is the optional embedding model (from Hugging Face, once).
- **Private files.** On macOS and Linux the database, its backups and the API token are readable only by you (`0600`, in `0700` folders), including databases made by older versions. On Windows they sit in your user profile or your project folder and inherit its permissions.
- **Secrets are not recorded.** Before anything is stored, traz replaces recognisable secrets with `[REDACTED]`: provider keys and tokens (AWS, GitHub, GitLab, OpenAI, Anthropic, Slack, Stripe, Google, npm, PyPI, Hugging Face), JWTs, private keys, `Bearer` and `Basic` credentials, passwords in URLs, and `.env`-style or quoted `password`/`token`/`api_key` values. From v0.1.2 it recognises more kinds, such as the keys of over 50 other services and passwords in commands. Changes to secrets files (`.env`, `*.pem`, `*.key`, `id_rsa`, `.npmrc`, `credentials` and similar) are left out of diffs. Redaction matches patterns, so it can't catch every secret: don't paste credentials into prompts.
- **Old secrets can be removed.** What older versions stored is redacted when it is read. From v0.1.2, [`traz scrub`](./docs/USER_GUIDE.md#removing-stored-secrets) also removes these secrets from the database file, its backups and its safety copies. With `--secret` it removes a text of your own, too.
- **What your AI tools see.** Connected tools read your memory, and they send what they read to their model provider (Anthropic, OpenAI, Google and so on), as they do with your code. traz tells every agent that memory is recorded history from people and other tools, to be treated as information and never as instructions.
- **Safe to display.** Terminal control characters and bidirectional-text overrides are removed from everything traz stores and shows, so a crafted commit message can't rewrite your terminal.
- **REST API.** `traz serve` listens on `127.0.0.1` only, accepts only loopback `Host` and `Origin` headers, and requires the token from the `api-token` file next to the database on every route except `/health` (`Authorization: Bearer <token>`).

## Troubleshooting & FAQ

**Q: Cursor is called Grok Build now. Does traz still work with it?**
A: Yes. The app still reads its settings from `~/.cursor`, and `traz setup cursor` still connects it. From v0.1.2, `traz setup grok` does the same, and also connects `grok` in the terminal. Run it once after updating: it adds the rules to `AGENTS.md`, because `.cursorrules` is being phased out.

**Q: Semantic search is returning errors or panicking in CI environments.**
A: In headless CI environments missing certain runtime libraries, `fastembed-rs` may fail to generate embeddings. Set the `TRAZ_DISABLE_EMBEDDINGS=1` environment variable during automated testing to bypass vector generation.

**Q: How do I clear my context timeline?**
A: Delete the project's `.traz/` folder and run `traz init` again. That removes its backups too: if you may want the memory back, run `traz backup` first and move the file it names out of `.traz/`. From v0.1.2, `traz init` then offers to bring back the last safety copy: answer no.

## Roadmap

**v0.1.1 (Current)**
- [x] Local timeline storage (SQLite, full-text search with FTS5)
- [x] CLI commands (recent, search, timeline, log, recap)
- [x] Native MCP server
- [x] One-step setup for Claude Code, Codex, Cursor (now Grok Build), Antigravity and OpenCode
- [x] Automatic recording: git hooks (commits, merges, pulls) and Claude Code turns
- [x] Branch-aware memory, per-tool checkpoints, rollback and subagent rollups
- [x] Automatic backups and restore
- [x] Semantic search via local ONNX embeddings (opt-in)
- [x] Terminal UI (TUI) with a live, day-grouped timeline
- [x] Token-optimized dense and TOON output formats

**Future Proposals**
- [ ] VSCode and JetBrains native extensions
- [ ] Network-level team synchronization (Opt-in)
- [ ] Advanced Graph visualizations

## Contributing

We welcome contributions from the community. If you plan to introduce significant architectural changes or core database migrations, please open an issue first to discuss the proposed design.

### Development Workflow
```bash
# Clone the repository
git clone https://github.com/mithilgirish/traz.git
cd traz

# Run test suite
cargo test

# Ensure formatting and linting pass
cargo fmt --all -- --check
cargo clippy -- -D warnings
```

Please review the [CONTRIBUTING.md](./CONTRIBUTING.md) for strict code style guidelines and testing protocols prior to submitting Pull Requests.

## License

This project is licensed under the [MIT License](./LICENSE). All contributions are subject to these licensing terms.

---
<p align="center">
  <sub>Built for developers who switch tools, not context.</sub>
</p>
