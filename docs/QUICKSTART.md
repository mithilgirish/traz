# Quickstart

Install traz, set it up in a project, and connect your AI tool. This guide is for traz v0.1.0.

---

## Step 1: Install

::: code-group

```bash [macOS and Linux]
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/mithilgirish/traz/releases/latest/download/traz-installer.sh | sh
```

```powershell [Windows]
irm https://github.com/mithilgirish/traz/releases/latest/download/traz-installer.ps1 | iex
```

```bash [npm]
npm install -g @traz-dev/traz
```

```bash [Homebrew]
brew install mithilgirish/traz/traz
```

```bash [Cargo]
# Builds from source; needs a Rust toolchain
cargo install --git https://github.com/mithilgirish/traz.git --tag v0.1.0 traz
```

:::

Check it worked:

```bash
traz --version
```

---

## Step 2: Set up your project

In your project folder:

```bash
traz init --hook
```

This:

1. Creates a `.traz/` folder for the project's timeline and adds it to `.gitignore`.
2. Asks whether to add traz's rules to `.cursorrules`, `CLAUDE.md`, `AGENTS.md` and `.agents/rules/traz.md`, so your agents know to read and write the timeline.
3. With `--hook`, installs three git hooks: commits (with their files and diff), branch switches and pushes are recorded. A hook you already have is kept, and traz's line is added to it.

To also search by meaning, not just keywords, add `--with-embeddings`. It downloads a small local model (about 25 MB) once.

---

## Step 3: Connect your AI tool

Run the setup command for each tool you use:

```bash
traz setup claude     # Claude Code
traz setup codex      # OpenAI Codex CLI
traz setup agy        # Antigravity
traz setup cursor     # Cursor
traz setup gemini     # Gemini CLI
traz setup opencode   # OpenCode
```

Each one prints the config to add. For Claude Code, Codex and Antigravity, if their command line tool is installed, traz offers to run the `mcp add` command for you. Restart the tool afterwards so it starts traz.

See [MCP Integration](./MCP_INTEGRATION.md) for each tool's exact config.

---

## Step 4: Check it

```bash
traz recent                                  # the latest events
traz log "Started moving auth to JWT"        # record a note yourself
traz recap                                   # what happened in the last 24 hours
```

Then start a new session in your AI tool and ask what you were working on. It reads the answer from `traz_recent`.

---

## Troubleshooting

```bash
traz doctor
```

Checks SQLite, the embedding model files and the data path, and says what to fix.

---

## Next

- [User Guide](./USER_GUIDE.md): every command
- [MCP Integration](./MCP_INTEGRATION.md): connecting each AI tool
- [Architecture](./ARCHITECTURE.md): how it works
