# Commands

The commands you need day to day. [All commands](./all-commands.md) has every option of each one, and `traz help <command>` shows the same in your terminal.

## See what happened

```bash
traz recent                 # the latest 10 events, newest first
traz recent --tool codex    # only events from one tool
traz recent --agent-id planner  # only events from one subagent
traz recent --type bug_fix  # only one kind of event
traz recent --limit 30

traz timeline               # the whole timeline, oldest first
traz recap                  # the last 24 hours
traz recap --hours 72
traz show 42                # everything about event 42
traz diff 42                # the patch recorded with event 42
traz diff 42 auth.rs        # only one file or folder of it
traz stats                  # event counts by tool
```

## Context for an AI chat

```bash
traz context                      # a markdown summary of recent work
traz context --query "auth"       # only what relates to a task
traz context --dense              # shorter output for an AI to read
```

## Other commands

| Command | What it does |
|---|---|
| `traz note`, `traz notes` | Write, open and change [internal notes](./notes.md) |
| `traz prompts` | Save, list, search and delete the [prompts you gave Claude Code](./prompts.md) |
| `traz agents` | Shows what your [coding agents](./agents.md) are doing |
| `traz boot` | Shows what your AI tools are told [at the start of a chat](../MCP_INTEGRATION.md#the-start-of-a-chat): whether your files are behind the remote branch, who is at work, and where the work stopped. `--budget` changes the length |
| `traz scrub` | [Removes stored secrets](./privacy.md#removing-stored-secrets) from the database, its backups and its safety copies |
| `traz status` | Current database and event count |
| `traz checkpoint` | Mark where you are, so `traz rollback` can return to it |
| `traz rollback` | Forget one tool's events since its own last checkpoint (see [Rollbacks](../MCP_INTEGRATION.md#rollbacks)) |
| `traz rollup` | Fold a subagent's events into one summary (see [Rollups](../MCP_INTEGRATION.md#rollups)) |
| `traz doctor` | Checks the database, embedding model, git hooks, Claude Code recording and backups, and says what to fix. It also looks for stored secrets, and says which AI tools start traz and which tell it what they do. See [Troubleshooting](./troubleshooting.md) |
| `traz setup <tool>` | Connects one tool: `claude`, `codex`, `agy`, `opencode`, `grok` (Grok Build, formerly Cursor), `copilot`, `kiro` or `warp` (and `gemini` for Gemini CLI on a paid plan) |
| `traz setup shell` | Shows the line with which your shell tells traz about [agents without hooks](./agents.md#agents-without-hooks) |
| `traz completions <shell>` | Lets the Tab key [complete traz's commands](./settings.md#tab-completion) |
| `traz hook` | Run by the hooks of Claude Code and other coding agents; you don't run it yourself |
| `traz mcp` | The MCP server your AI tools start |
| `traz serve` | A local REST API on port 4000, with a token (see [The REST API](./rest-api.md)) |
| `traz tui` | Opens [the terminal UI](./terminal-ui.md) |
| `traz cuby play` | Opens [Cuby's room](./cuby.md#cubys-room), which shows what your project did |
