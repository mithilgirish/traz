# Share memory between Claude Code, Codex and Grok Build

You fix a bug with Claude Code in the morning. In the afternoon you open Codex or Grok Build (formerly Cursor), and it knows nothing about it, so you explain everything again. traz gives them one memory: a timeline of your project that every tool can read. This guide is for traz v0.1.1.

---

## Why each tool starts from zero

Rules files such as `CLAUDE.md` and `AGENTS.md` tell an agent how to work in your project. They don't say what happened in it yesterday. Chat history does, but it stays in the tool where the chat took place.

traz keeps that history in your project instead, in `.traz/traz.db`, and gives it to any tool that supports the Model Context Protocol (MCP). It's free and open source, needs no account, and the file stays on your machine.

---

## Set it up

[Install traz](./QUICKSTART.md#step-1-install), then run this in your project:

```bash
traz init
```

It finds Claude Code, Codex, Grok Build, Antigravity and OpenCode (from v0.1.2 also GitHub Copilot, Kiro and Warp), asks once, and connects them. Restart your tools afterwards. For one tool, or to do it by hand, see [Connect your tool](./MCP_INTEGRATION.md#connect-your-tool).

---

## Hand work from one tool to the next

1. **Work as usual.** Your git commits are recorded with their files and diff. So is each Claude Code turn that edits files. The other agents record their fixes and decisions with the `traz_add` tool, which the rules from `traz init` ask them to do.
2. **Before a long chat gets too long,** ask the agent for a checkpoint. It saves where you are and what's left.
3. **Open another tool** and ask what you were working on. It calls `traz_recent` (from v0.1.2, `traz_boot`) and reads the answer.

You can see the same timeline yourself:

```bash
traz recent                  # the latest events
traz search "token refresh"  # find a fix or a decision
traz tui                     # browse everything
```

---

## Questions

### Does Claude Code remember my previous sessions with traz?

Yes. A new session reads the latest events with `traz_recent`, and from v0.1.2 the last checkpoint with `traz_boot`. Turns that edit files are recorded for you; turns that only answer questions are not.

### Does Codex or Grok Build record everything too?

Not every turn. They record what their agent passes to `traz_add`. Your commits are always recorded, whichever tool wrote the code, as long as the git hooks from `traz init` are installed.

### Can two agents work in one project at the same time?

Yes. From v0.1.2 they can see each other: `traz_active` tells an agent who else is at work in the project and which files they changed, and `traz agents` shows it to you. See [Several agents at once](./AGENT_INTEGRATION.md#several-agents-at-once).

### Does my code leave my computer?

traz has no cloud service and doesn't upload your timeline. The AI tool you connect reads your timeline and sends what it reads to its own model provider, as it does with your code. See [Privacy and security](./USER_GUIDE.md#privacy-and-security).

### Are passwords and API keys stored?

traz replaces secrets it recognises with `[REDACTED]` before storing anything, and leaves out the diffs of files such as `.env`. It can't recognise every secret, so keep them out of your commits and prompts. If an older version stored one, [`traz scrub`](./USER_GUIDE.md#removing-stored-secrets) removes it (from v0.1.2).

### Does it work with other MCP clients?

Yes, with any tool that can start a stdio MCP server: use the command `traz` with the argument `mcp`.

### Does it work on Windows, macOS and Linux?

Yes, all three. See the [Quickstart](./QUICKSTART.md).
