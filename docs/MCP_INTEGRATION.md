# MCP Integration Guide

`traz` utilizes the Model Context Protocol (MCP) to seamlessly integrate with your favorite AI coding assistants.

## Starting the Server

To expose your local `traz` timeline to AI agents, start the MCP stdio listener or TCP server:
```bash
traz mcp
```
*(By default, this listens on stdio for direct child-process execution. You can wrap it in `socat` for TCP if required).*

## Available MCP Tools

Once connected, your AI agent has access to the following capabilities:

- **`traz_recent`**: Fetch the most recent engineering events to establish context at the start of a session.
- **`traz_search`**: Search the timeline for specific keywords or concepts (e.g., "how does auth work?").
- **`traz_add`**: Push a new event to the timeline. AI tools use this to document their own refactors or bug fixes.
- **`traz_context`**: Generate a structured, token-optimized markdown summary of the current project state. Includes dense RAG formatting to minimize context consumption.
- **`traz_stats`**: View analytics on which tools are contributing the most events.
- **`traz_checkpoint`**: Snapshot the current conversational state. Used by AI agents to securely save their progress when the context window becomes too bloated, enabling a safe "fresh chat" reset.
- **`traz_rollback`**: Forget what this client (or one of its subagents) wrote since its own last checkpoint, keeping everyone else's memory. See [Rollbacks](#rollbacks).
- **`traz_show`**: Retrieve the full detail of a specific event by its ID, including the complete diff and metadata.
- **`traz_diff`**: Compare two events or time ranges to understand what changed between two points in your engineering timeline.

## Event ownership

Every event records who wrote it:
- `tool`: the client, for example `claude-code`.
- `agent_id`: optional, a subagent within that client.
- `branch_name`: the git branch it was written on.

A client name is attribution, not authentication. It identifies which client wrote what, and does not prove the client is who it says.

### How the client name is chosen

`traz mcp` serves one client per process and works out that client's name once per connection. The first of these that is set wins:

1. `TRAZ_CLIENT_NAME` in the server's environment.
2. `clientInfo.name` from the MCP `initialize` request (for example `claude-code` or `cursor-vscode`).
3. For `traz_add` only, the call's `tool` argument.
4. `unknown`.

Names are normalized to a lowercase slug of at most 64 characters: `Cursor VSCode` becomes `cursor-vscode`.

Pin the name with `TRAZ_CLIENT_NAME`, for example behind an MCP proxy or to match the platform name you use with `traz hook`:

```json
{ "mcpServers": { "traz": { "command": "traz", "args": ["mcp"], "env": { "TRAZ_CLIENT_NAME": "claude" } } } }
```

### What each tool records

- **`traz_add`:** recorded under the client's name.
  - The `tool` argument is optional and limited to 500 bytes. Longer values are rejected with an error and nothing is stored.
  - If it names a different tool than the client, it is kept as `metadata.reported_tool`. A spelling of the same name (`Claude-Code` from `claude-code`) is not stored.
  - If the client sent no name, the argument is used as the tool, as before.
- **`traz_checkpoint`:** recorded under the client's name. It accepts an optional `agent_id` to mark the checkpoint as a subagent's.
- **`traz_rollback`** and **`traz_rollup`:** see below.

Every tool that deletes memory (`traz_rollback`, `traz_rollup`, `traz_delete` and `traz_compress`) first takes an automatic backup of the database, so a mistaken delete by an agent can be undone with `traz restore`. See [Backups and Restoring](USER_GUIDE.md#backups-and-restoring).

`traz_compress` (experimental) replaces every event older than `days` (a whole number from 0 to 36500), on every branch and from every tool, with one epoch event. Its summary is the `summary` argument (required, not blank, at most 5000 bytes) followed by a list of the events it replaced. Its reply says whether a backup was taken.

### Rollbacks

`traz_rollback` returns one owner's memory to its own latest checkpoint. The owner is the **calling client**, plus `agent_id` if given. Without `agent_id` it is the client's main agent, not every agent of the client.

**What is deleted.** Only events matching all of these:
- written by that owner (same `tool`, same `agent_id`, or no `agent_id` for the main agent);
- on the **current branch**, exactly. Outside a git repository, that means events with no branch;
- newer than the owner's latest checkpoint on that branch.

**What is never deleted:**
- any checkpoint, including the owner's earlier ones and other owners' later ones;
- other clients' events, including git commits captured by `traz capture`;
- the client's other agents' events: rolling back the main agent leaves its subagents alone, and the reverse;
- events on other branches.

**Other behaviour:**
- The checkpoint must be the owner's own. A subagent with no checkpoint of its own is refused rather than rolled back to the main agent's checkpoint. So are checkpoints written before client names were recorded (traz 0.1.0), which belong to `traz`. The error says how many other checkpoints the branch has. Nothing is deleted.
- If the owner wrote nothing since its checkpoint, the call succeeds and deletes nothing.
- Events whose parent was deleted are re-linked to their nearest surviving ancestor.
- `tool` or `target_tool` arguments that name another client are refused, as are a non-string `agent_id` or `tool`.
- Arguments that would otherwise be silently ignored are refused: `arguments` that is not a JSON object, and any name other than `agent_id`, `tool` and `target_tool`. A misspelled `agentId` would otherwise roll back the main agent. An empty `agent_id` is refused too; omit it to roll back the main agent. (`traz_rollup` likewise accepts only `agent_id`, `summary`, `tool` and `target_tool`.)
- If the current git branch cannot be determined (see [Branches](#branches)), the call is refused.
- The client must have a name, as for rollups.
- Everything happens in one transaction. That covers finding the checkpoint, re-linking, and deleting the events, their embeddings and their search-index entries. On any failure, nothing changes.

```json
{ "name": "traz_rollback", "arguments": {} }
{ "name": "traz_rollback", "arguments": { "agent_id": "planner" } }
```

### Rollups

`traz_rollup` deletes a subagent's detailed events and replaces them with one summary event. Because it deletes memory, its scope is strict.

**What is deleted.** Only events matching all of these:
- the **calling client's** tool;
- the given `agent_id`;
- the **current branch**, exactly. Outside a git repository, that means events with no branch, never "all branches".

**What is never deleted:**
- checkpoints, including the subagent's own;
- other clients' events, even when they use the same `agent_id`;
- other agents' events;
- events on other branches.

**Other behaviour:**
- Events whose parent was deleted are re-linked to their nearest surviving ancestor.
- If a `tool` or `target_tool` argument names another client, the call is refused. One client cannot roll up another client's subagent over MCP.
- If the client has no name (no `clientInfo.name`, no `TRAZ_CLIENT_NAME`, or the reserved name `unknown`), the call is refused with instructions to set `TRAZ_CLIENT_NAME`.
- If the subagent has nothing to roll up, including when it has only checkpoints, nothing changes and the call returns an error saying so.
- Everything happens in one transaction: on any failure, nothing changes.

**The summary event:**
- It belongs to the **caller**, not to the subagent: `tool` is the calling client and `agent_id` is empty. A second rollup of the same subagent therefore never deletes it.
- Its metadata records `rolled_up_tool`, `rolled_up_agent_id` and `rolled_up_events`, the number of events deleted.

```json
{ "name": "traz_rollup", "arguments": { "agent_id": "planner", "summary": "Planned the auth refactor: ..." } }
```

Events written before client names were recorded (traz 0.1.0) carry whatever `tool` the model passed, such as `claude`. An MCP rollup does not match them. Roll them up from the CLI with `--target-tool claude`.

### From the CLI

- `traz checkpoint` is recorded as `cli`, unless you pass `--tool <name>` and, optionally, `--agent-id <id>`.
- `traz rollback` takes the same `--tool` (default `cli`) and `--agent-id`, and rolls back that owner as described in [Rollbacks](#rollbacks). To return to a checkpoint made with `traz checkpoint --tool cursor`, run `traz rollback --tool cursor`.
- `traz rollup` can roll up any client's subagent. The summary is recorded as `cli`, and `rolled_up_tool` records whose memory it was.
- If only one tool has events for that agent ID on the branch, that tool is used. If several do, nothing is deleted and traz asks you to choose:

```console
$ traz rollup --agent-id planner --summary "Planned the auth refactor"
Error: Pass --target-tool <tool> to choose which tool's subagent to roll up

Caused by:
    Agent 'planner' has events from more than one tool on this branch (claude-code, cursor); choose the target tool explicitly. Nothing was deleted.

$ traz rollup --agent-id planner --target-tool cursor --summary "Planned the auth refactor"
  ✓ Rolled up 2 events of 'cursor/planner' into summary event #11 (checkpoints kept).
```

Lifecycle hooks (`traz hook <platform> ...`) record the platform name.

### Branches

Every tool (`traz_add`, `traz_checkpoint`, `traz_rollback`, `traz_rollup`, their CLI commands, and `traz rewind` and the TUI's rewind) records and matches the branch the same way:

| Situation | Branch recorded |
|---|---|
| Inside a repository, on a branch | the branch name, including on a new branch with no commits yet |
| Detached HEAD | `(detached at <full commit ID>)`. It contains spaces, which git forbids in branch names, so it can never be mistaken for a real branch. Separate detached checkouts don't share memory. A commit made while detached starts a new scope. |
| Outside a git repository | no branch |
| Inside a repository, but git is missing or fails (for example an unreadable config file) | Writes (`traz_add`, `traz_checkpoint`, hooks) record no branch, as before. `traz_rollback`, `traz_rollup`, `traz rollback`, `traz rollup` and `traz rewind` (without `--all-branches`) **refuse** and delete nothing. Otherwise they would act on events that have no branch. |

"Outside a git repository" is decided without running git. There must be no `.git` in the current directory or any parent, and `GIT_DIR` must be unset. A missing or broken git therefore can't make a repository look like no repository.

Before this release, a detached HEAD and a repository with no commits were both recorded as `HEAD`. Outside git, checkpoints and rollbacks used `main`. A checkpoint recorded that way is not found by a rollback in the same place now. Make a new checkpoint.

The global database (used when there is no `.traz/` directory) is shared by every repository, so branch names like `main` from different repositories share one scope. Use `traz init` in each repository to keep their memory apart.

## Dealing With Context Bloat

When AI chats go on for too long, context windows fill up, causing AI performance to drop (the "Lost in the Middle" problem). `traz` solves this natively through two mechanisms:

1. **Token Optimization (`dense` format)**: By passing `{"format": "dense"}` to MCP tools like `traz_recent`, agents receive a highly compressed string (e.g., `[7m]|ai-agent|cp|Session Checkpoint|...`). 
   - **Massive Savings**: This strips UUIDs, JSON punctuation, and whitespace, reducing the token payload by **60% to 75%**. 
   - **Compounding Benefits**: For loop-based agents (Claude Code, Antigravity, Cursor) that re-read context on every turn, saving 3,000 tokens on a history fetch means saving those tokens *on every single turn*. This preserves the context window for actual code and slashes API costs.
2. **Session Checkpointing**: When an agent detects context bloat, it can call `traz_checkpoint` to summarize its current state, then instruct the user to start a new chat. The new chat reads the checkpoint and resumes instantly.

## Client Setup

### Antigravity (agy)
Run `traz setup agy`, or add `traz` to the global config file the `agy` CLI and the app read (`~/.gemini/config/mcp_config.json`; `agy mcp add traz <path to traz> mcp` does the same):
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
agy starts the server in the project folder, so each project uses its own `.traz/traz.db`. `agy mcp list` shows whether it is registered.

### Claude Code
Claude Code natively supports MCP via the `mcp add` command:
```bash
claude mcp add traz -- traz mcp
```

### Cursor
In Cursor Settings > Features > MCP Servers:
1. Click **Add New MCP Server**.
2. Name: `traz`
3. Type: `command`
4. Command: `traz mcp`

### OpenCode
Add this to your global configuration file (`~/.config/opencode/opencode.jsonc`) or local project config file (`opencode.jsonc`):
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

### Aider
Start Aider with the MCP server attached:
```bash
aider --mcp "traz mcp"
```
