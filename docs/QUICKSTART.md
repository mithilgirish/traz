# Quickstart

Install traz and set it up in a project. One command connects your AI tools. This guide is for traz v0.1.1.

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
cargo install --git https://github.com/mithilgirish/traz.git --tag v0.1.1 traz
```

:::

To build from source on Windows, put the `usr\bin` folder of Git for Windows on your `PATH` first, for example `C:\Program Files\Git\usr\bin`. The build of SQLite (`libsql-ffi`) runs `cp`, and fails without it. The other ways to install don't need this.

Check it worked:

```bash
traz --version
```

---

## Step 2: Set up your project

In your project folder:

```bash
traz init
```

From v0.1.2, you can also just type `traz` in a new project. It says what it would set up, asks once, and then does the same.

This one command:

1. Creates a `.traz/` folder for the project's timeline and adds it to `.gitignore`.
2. Installs git hooks that record every commit (with its files and diff), the commits a merging `git pull` brings in (so PRs merged on GitHub are recorded), branch switches and pushes. Hooks you already have keep working.
3. Finds your AI coding tools (Claude Code, Codex, Grok Build, which was called Cursor, Antigravity, OpenCode, and from v0.1.2 GitHub Copilot, Kiro and Warp), asks once, and connects each one: the MCP server, the rules file its agent reads, and for Claude Code the hooks that record every turn that edits files. From v0.1.2 it also adds hooks with which they tell traz [what they are doing](./USER_GUIDE.md#coding-agents).

```
  ✓ Claude Code  MCP server added, work recording hooks added, CLAUDE.md added
  ✓ Codex        MCP server added, AGENTS.md added
  ✓ OpenCode     MCP server added, AGENTS.md up to date

    Restart Claude Code, Codex, OpenCode so they load traz. Check everything any time with traz doctor.
```

From v0.1.2, `traz init` ends with what to do next. In a project that has commits already, that includes the command to add the last ones, so your AI tools know what happened before traz.

Running `traz init` again is safe: it repairs what's missing and changes nothing else. To connect one tool later, run `traz setup <tool>` (`claude`, `codex`, `agy`, `cursor` or `opencode`; from v0.1.2 also `grok`, the new name of Cursor, `copilot`, `kiro` or `warp`; or `gemini` for Gemini CLI on a paid plan).

To also search by meaning, not just words, add `--with-embeddings`. It downloads a local model (about 90 MB) once.

---

## Step 3: Restart your AI tools

Restart them so they start traz, then check:

```bash
traz doctor
```

---

## Step 4: Check it

```bash
traz recent                                  # the latest events
traz log "Started moving auth to JWT"        # record a note yourself
traz recap                                   # what happened in the last 24 hours
```

Then start a new session in your AI tool and ask what you were working on. It reads the answer from `traz_recent`, or from v0.1.2 from `traz_boot`. `traz boot` shows you the same.

From v0.1.2, `traz agents` shows what your AI tools are doing right now. Codex runs the hooks for that only after you trust them: type `/hooks` in it.

---

## Tab completion

From v0.1.2, the Tab key can complete traz's commands and options. `traz completions` shows the line that your shell needs. More about it is in the [user guide](./USER_GUIDE.md#tab-completion).

---

## Troubleshooting

```bash
traz doctor
```

Checks the database and its search index, the embedding model, git hooks, Claude Code recording and backups, and says what to fix. From v0.1.2 it also says which of your AI tools start traz, and lists what there is to do at the end. More about it is in the [user guide](./USER_GUIDE.md#troubleshooting).

---

## Next

- [Shared memory](./SHARED_MEMORY.md): hand work from one AI tool to the next
- [User Guide](./USER_GUIDE.md): every command
- [MCP Integration](./MCP_INTEGRATION.md): connecting each AI tool
- [Architecture](./ARCHITECTURE.md): how it works
- [Performance](./PERFORMANCE.md): how fast it is
