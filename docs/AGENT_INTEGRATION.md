# Agent Integration

How to get the most out of traz with each AI coding tool, for traz v0.1.1. `traz init` connects every tool it finds; [MCP Integration](./MCP_INTEGRATION.md) has the manual steps.

---

## How an agent uses traz

1. **Session start.** The agent calls `traz_recent` (or `traz_recap`) and reads where things stand. From v0.1.2 it calls [`traz_boot`](./MCP_INTEGRATION.md#the-start-of-a-chat) first, which also says whether its files are up to date, who else is at work, and where the latest checkpoint is.
2. **While working.** It calls `traz_add` to record fixes, decisions and refactors, with the files involved.
3. **When the chat gets long.** It calls `traz_checkpoint` with a summary, and you start a new chat that picks up from it.
4. **When you ask for it.** From v0.1.2, it notes things down with `traz_save_note` and reads your notes with `traz_notes`. You can say "note that down for later", and in another chat "do n3".
5. **When others work beside it.** From v0.1.2, it can see with `traz_active` what other agents are doing in the project right now (see [Several agents at once](#several-agents-at-once)).

traz's MCP server sends these instructions when the tool connects, and `traz init` adds them to the rules file each tool reads, so they're hard to miss. To add them by hand, paste this block:

```markdown
## Engineering memory (traz)
- At the start of a session, call traz_recent with format="dense" and limit=5.
  If there is a checkpoint, read it: it says where we left off.
- Record each significant fix, decision or refactor with traz_add.
- When the conversation gets long, call traz_checkpoint, then ask me to start a new chat.
```

From v0.1.2, use this as the first rule instead:

```markdown
- At the start of a session, call traz_boot. If it says that your files are behind,
  pull or ask me before you change code.
```

And add this for your [internal notes](./USER_GUIDE.md#internal-notes):

```markdown
- n1, n2, ... are my internal notes. Read one with traz_notes when I point to it,
  and write one with traz_save_note when I ask you to note something down.
  Mark it as done when you did what it asks. Never start on one by yourself.
```

And this, if you let several agents work at the same time:

```markdown
- Before you change files that another agent may be working on, call traz_active.
```

---

## Claude Code

```bash
traz setup claude     # or traz init for every tool
```

Registers traz with `claude mcp add`, adds the rules to `CLAUDE.md`, and installs hooks that record each turn that edits files: your prompt, Claude's reply, the files and their diff. Claude Code doesn't need to call `traz_add` for that work to be recorded.

From v0.1.2, `traz prompts on` also saves the prompts of turns that edit nothing, such as questions (see [Saved prompts](./USER_GUIDE.md#saved-prompts)). `traz init` asks you about it once.

It also tells traz what Claude Code is doing right now, for [`traz agents`](./USER_GUIDE.md#coding-agents). So do most of the tools below, with hooks of their own.

## OpenAI Codex CLI

```bash
traz setup codex
```

Registers traz with `codex mcp add` and adds the rules to `AGENTS.md`.

From v0.1.2 it also adds hooks to `~/.codex/hooks.json`, with which Codex says what it is doing. Codex runs new hooks only after you trust them: type `/hooks` in it once.

## Antigravity

```bash
traz setup agy
```

Adds traz to `~/.gemini/config/mcp_config.json`, which the `agy` CLI and the app read, and the rules to `AGENTS.md`. Check it with `agy mcp list`.

## Cursor

```bash
traz setup cursor
```

Adds traz to `~/.cursor/mcp.json` and the rules to `.cursorrules`. Cursor's agent reads these rules on every request, so they're the most reliable way to have it check traz first.

## Gemini CLI (paid plans)

Google stopped serving Gemini CLI to Google AI Pro, Ultra and free users on June 18, 2026; the Antigravity CLI (`agy`) replaces it. It still works with Gemini Code Assist Standard or Enterprise and paid API keys, so `traz init` doesn't offer it, but you can still connect it:

```bash
traz setup gemini
```

Adds traz to `~/.gemini/settings.json` and the rules to `GEMINI.md`.

## OpenCode

```bash
traz setup opencode
```

Adds traz to `~/.config/opencode/opencode.jsonc` (or your existing `opencode.json`) and the rules to `AGENTS.md`.

## GitHub Copilot

From v0.1.2, for the Copilot CLI and for Copilot in VS Code, which read the same servers:

```bash
traz setup copilot
```

Registers traz with `copilot mcp add`, or writes `~/.copilot/mcp-config.json` itself if the CLI isn't installed, and adds the rules to `AGENTS.md`. If you moved Copilot's settings with `COPILOT_HOME`, traz uses that folder. Check it with `copilot mcp list`.

## Kiro

From v0.1.2, for the Kiro IDE and the Kiro CLI:

```bash
traz setup kiro
```

Registers traz with `kiro-cli mcp add`, or writes `~/.kiro/settings/mcp.json` itself if the CLI isn't installed, and adds the rules to `AGENTS.md`. Check it with `kiro-cli mcp list`, or in the MCP servers view of the IDE.

Use Kiro IDE 1.4.62 or newer. Version 1.0 and the ones after it started MCP servers outside your project, where traz finds the [shared memory](./USER_GUIDE.md#where-your-timeline-lives) and not your project's.

## Warp

From v0.1.2, for the agent of the Warp terminal:

```bash
traz setup warp
```

Adds traz to `.warp/.mcp.json` in your project and the rules to `AGENTS.md`, or to `WARP.md` if you have one, because Warp then reads only that. The file holds paths of your computer, so traz keeps it out of git. If you had that file before, traz doesn't touch your git settings, and reminds you not to commit it.

Then start traz in Warp, under **Settings > Agents > MCP servers > Detected from Warp**. Warp asks for that each time it opens, because the server belongs to a project.

Claude Code, Codex and the other tools need none of this when you run them inside Warp: they start traz themselves.

---

## Other agents

For aider, `traz setup aider` adds the rules to `CONVENTIONS.md`. Aider, goose, Amp, Gemini CLI and others that have no hooks from traz can still show up in [`traz agents`](./USER_GUIDE.md#coding-agents): your shell tells traz when a command starts one, and how it ended. `traz setup shell` shows the line for that (from v0.1.2).

---

## Several agents at once

From v0.1.2, traz knows which coding agents are at work, so that two of them don't change the same files without knowing of each other:

- **Any agent** that is connected over MCP can call `traz_active`. It lists who is at work in the project, on what, since when, on which branch, and the files each one changed. An agent that crashed is listed as well, with the files that it left behind half done.
- **Claude Code** gets this with each prompt while others are at work.
- **You** see it with `traz agents`, for all your projects, and which one waits for you.

An agent that works in another worktree of the same repository counts to the same project, also if that worktree is outside of the project's folder, and is listed with its own branch.

---

## Subagents

An agent that runs subagents can keep their work apart and tidy it up afterwards:

- Pass `agent_id` to `traz_add` and `traz_checkpoint` so each subagent's events are its own.
- From v0.1.2, pass `agent_id` to `traz_recent`, `traz_context`, `traz_search` or `traz_recap` to read only one subagent's events (see [The memory of one agent](./MCP_INTEGRATION.md#the-memory-of-one-agent)).
- `traz_rollback` with `agent_id` forgets one subagent's work since its own last checkpoint, leaving the main agent and other tools alone.
- `traz_rollup` folds a finished subagent's events into one summary.
- From v0.1.2, `dry_run: true` makes either of them only list what it would delete, and deleting more than 20 events needs `confirm: true` (see [Dry runs and confirmation](./MCP_INTEGRATION.md#dry-runs-and-confirmation)).

See [Rollbacks](./MCP_INTEGRATION.md#rollbacks) and [Rollups](./MCP_INTEGRATION.md#rollups) for exactly what each one deletes.

---

## Spending fewer tokens

- **Use `format: "dense"`** (or `"toon"`) for `traz_recent`, `traz_context` and `traz_recap`. It returns one compact line per event instead of markdown.
- **Read history once per session**, not every turn. When the agent needs older context for a task, `traz_context` with a `query` returns only the related events.
- **Cap the size** with `max_tokens`, and merge repeats with `deduplicate: true`.
- **Search small, then open one event.** From v0.1.2, `traz_search` returns the 10 best matches in about 2,000 tokens at most, each with its ID. `traz_show` with that ID returns the event with the changed lines of each file, and `traz_diff` with `file` the code of one file.
- **Checkpoint and restart** instead of letting a chat grow until the model loses track. The new chat costs one `traz_recent` call to catch up, or from v0.1.2 one `traz_boot` call of about 400 tokens.

---

## A checkpoint, start to finish

```
Agent: The conversation is getting long. Saving a checkpoint.
       → traz_checkpoint: "Fixing the JWT refresh race. Mutex added in
         src/auth.rs, test still failing on CI."
       Checkpoint #42 saved. Please start a new chat.

[New chat]
Agent: → traz_recent (format: "dense", limit: 1)
       We were fixing the JWT refresh race; the CI test still fails. Picking up there.
```
