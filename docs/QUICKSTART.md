# traz — 60-Second Quickstart

This guide gets you from zero to a working AI memory layer in under a minute.

---

## Step 1: Install

Choose your preferred installation method:

::: code-group

```bash [NPM]
# Install globally via NPM
npm install -g @traz-dev/traz
```

```bash [Homebrew]
# Tap the repository and install
brew tap mithilgirish/traz
brew install traz
```

```bash [Shell (macOS & Linux)]
# Install via standalone shell script
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/mithilgirish/traz/releases/latest/download/traz-installer.sh | sh
```

```powershell [PowerShell (Windows)]
# Install via standalone PowerShell script
irm https://github.com/mithilgirish/traz/releases/latest/download/traz-installer.ps1 | iex
```

```bash [Cargo]
# Install from source via Cargo (requires Rust toolchain)
cargo install --git https://github.com/mithilgirish/traz.git traz
```

:::

---

## Step 2: Initialize your project

Navigate to your project folder and run:

```bash
cd your-project
traz init
```

This one command:

1. Creates a `.traz/` directory (git-ignored) that stores your local timeline.
2. Installs git hooks that record every commit, the commits a merging `git pull` brings in (PRs merged on GitHub included), branch switches and pushes. Your existing hooks keep working.
3. Finds your AI coding tools (Claude Code, Codex, Cursor, Antigravity, Gemini CLI, OpenCode), asks once, and connects each to traz: the MCP server, the project rules its agent reads, and for Claude Code hooks that record every turn that edits files.

```
  ✓ Claude Code  MCP server added, work recording hooks added, CLAUDE.md added
  ✓ Codex        MCP server added, AGENTS.md added
  ✓ Cursor       MCP server added, .cursorrules added
    Restart Claude Code, Codex, Cursor so they load traz.
```

---

## Step 3: Restart your AI tools

Restart them so they load traz, then check with:

```bash
traz doctor
```

Running `traz init` again is safe: it repairs what is missing and changes nothing else. To set up one tool later, run `traz setup <tool>` (`claude`, `codex`, `cursor`, `agy`, `gemini` or `opencode`).

---

## Step 4: You're Ready

Now every time your AI tool starts a new session, it will automatically:
1. Call `traz_recent` to retrieve your latest events.
2. Resume right where you left off — no copy-pasting context.

### Verify it works
```bash
# See your recent activity
traz recent

# Log a manual note
traz log "Started migrating auth to JWT tokens"

# See what happened in the last 24 hours
traz recap
```

---

## Troubleshooting

Run the health check at any time:
```bash
traz doctor
```

This checks your SQLite setup, embedding model, and configuration — and tells you exactly what to fix.

---

## Going Deeper

- [User Guide](./USER_GUIDE.md) — full command reference
- [MCP Integration](./MCP_INTEGRATION.md) — connecting every AI tool
- [Architecture](./ARCHITECTURE.md) — how it works under the hood
