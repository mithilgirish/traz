# Agent Integration

How to get the most out of traz with each AI coding tool, for traz v0.1.0. To connect a tool in the first place, see [MCP Integration](./MCP_INTEGRATION.md).

---

## How an agent uses traz

1. **Session start.** The agent calls `traz_recent` (or `traz_recap`) and reads where things stand, including the latest checkpoint.
2. **While working.** It calls `traz_add` to record fixes, decisions and refactors, with the files involved.
3. **When the chat gets long.** It calls `traz_checkpoint` with a summary, and you start a new chat that picks up from it.

traz's MCP server sends these instructions when the tool connects. Adding them to the project's rules file as well makes them hard to miss. `traz init` offers to add them to `CLAUDE.md`, `AGENTS.md`, `.cursorrules` and `.agents/rules/traz.md`, or you can paste the block below.

```markdown
## Engineering memory (traz)
- At the start of a session, call traz_recent with format="dense" and limit=5.
  If there is a checkpoint, read it: it says where we left off.
- Record each significant fix, decision or refactor with traz_add.
- When the conversation gets long, call traz_checkpoint, then ask me to start a new chat.
```

---

## Claude Code

```bash
traz setup claude     # offers to run: claude mcp add traz -- traz mcp
```

Rules file: `CLAUDE.md` in the project.

## OpenAI Codex CLI

```bash
traz setup codex      # offers to run: codex mcp add traz -- traz mcp
```

Rules file: `AGENTS.md` in the project.

## Antigravity

```bash
traz setup agy        # offers to run: agy mcp add traz -- traz mcp
```

Rules file: `AGENTS.md` in the project. Check the connection with `agy mcp list`.

## Cursor

```bash
traz setup cursor     # prints the config for ~/.cursor/mcp.json
```

Rules file: `.cursorrules` in the project. Cursor's agent reads these rules on every request, so they're the most reliable way to have it check traz first.

## Gemini CLI

```bash
traz setup gemini     # prints the config for ~/.gemini/settings.json
```

Rules file: `GEMINI.md` in the project.

## OpenCode

```bash
traz setup opencode   # prints the config for opencode.jsonc
```

Rules file: `AGENTS.md` in the project.

---

## Spending fewer tokens

- **Use `format: "dense"`** for `traz_recent`, `traz_context` and `traz_recap`. It returns one compact line per event instead of markdown.
- **Read history once per session**, not every turn. When the agent needs older context for a task, `traz_context` with a `query` returns only the related events.
- **Cap the size** with `max_tokens`, and merge repeats with `deduplicate: true`.
- **Checkpoint and restart** instead of letting a chat grow until the model loses track. The new chat costs one `traz_recent` call to catch up.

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
