# MCP Integration

traz gives AI tools its timeline through the Model Context Protocol (MCP). This page covers traz v0.1.1.

## The server

```bash
traz mcp
```

Your AI tool starts this itself once it's configured; you don't run it by hand. It talks over stdin and stdout and uses the project's `.traz/traz.db` when the tool starts it in your project folder.

When a tool connects, traz sends it short instructions: read the latest events at the start of a session (from v0.1.2, call `traz_boot`), log decisions and fixes with `traz_add`, and save a checkpoint when the chat gets long. Tools that support server instructions follow them without extra setup. `traz init` also adds the same rules to each tool's rules file (`CLAUDE.md`, `AGENTS.md` or `GEMINI.md`, and up to v0.1.1 `.cursorrules`).

### Protocol versions

traz v0.1.1 speaks version 2024-11-05 of MCP. From v0.1.2 it also speaks 2025-03-26, 2025-06-18 and 2025-11-25, and uses the one that your tool asks for. If traz doesn't know that one, it offers the latest of these. The versions from 2026-07-28 on work in another way, and tools that support them can still talk to servers like this one.

## Tools

| Tool | What it does |
|---|---|
| `traz_boot` | From v0.1.2: what to know [at the start of a chat](#the-start-of-a-chat). Start a session with this. |
| `traz_recent` | The latest events. Before v0.1.2, start a session with this. |
| `traz_recap` | What happened in the last N hours |
| `traz_context` | A summary of recent work, or only what relates to a `query` |
| `traz_search` | Events matching words, and by meaning when embeddings are on |
| `traz_show` | Everything about one event, except a long patch |
| `traz_diff` | The patch recorded with one event, or its part for one file |
| `traz_stats` | Event counts by tool, and from v0.1.2 which memory (database file) is in use |
| `traz_add` | Record a fix, decision or refactor |
| `traz_checkpoint` | Save where a session got to, so a new chat can pick it up |
| `traz_rollback` | Forget what this client (or one of its subagents) wrote since its own last checkpoint |
| `traz_rollup` | Fold a subagent's events into one summary |
| `traz_notes` | From v0.1.2: list the [internal notes](#internal-notes), or read one |
| `traz_save_note` | From v0.1.2: write an internal note, or change one, when you ask for it |
| `traz_prompts` | From v0.1.2, if you turn it on: list the [prompts you gave Claude Code](#saved-prompts), or read one |
| `traz_active` | From v0.1.2: which [coding agents are at work](#agents-at-work) in this project |

Three more are off by default because they may change: `traz_timeline`, `traz_delete` and `traz_compress`. Set `TRAZ_EXPERIMENTAL=1` in the server's environment to turn them on.

From v0.1.2, each tool says what a call can do (its `annotations`), so that your AI tool only has to ask you where it matters:

| Tools | Marked as |
|---|---|
| Those that only read | `readOnlyHint: true` |
| `traz_add` and `traz_checkpoint`, which add something and never change what is there | `destructiveHint: false` |
| `traz_save_note`, `traz_rollback`, `traz_rollup`, `traz_delete` and `traz_compress`, which can replace or delete something | `destructiveHint: true` |

None of them reaches anything but traz's own memory (`openWorldHint: false`). Codex, for example, asks you only before it calls one of the last group, and `codex exec`, which can't ask, doesn't call these.

Claude Code hides the tools of most servers until it looks for one. From v0.1.2, `traz_boot` is there from the start, because a chat begins with it.

### The start of a chat

From v0.1.2, `traz_boot` tells an agent in one call whether it is safe to start, and where the work stopped:

```text
traz · branch main

CHECK FIRST
- Your files are 14 commits behind origin/main (last fetch 2h ago). Work listed below may be missing from them: pull, or ask the user, before you change code.
- At work in this project, on tasks that are not yours:
  - Codex: running for 4m 12s, "Improve traz doctor", branch feat/doctor, PID 4711, changed src/doctor.rs

WHERE IT STOPPED
- #157 checkpoint, 3d ago, claude-code, 38 newer events: Login works, logout does not.

LATEST WORK
- 2 newer commits (git log)
- #192 bug_fix, 1d ago, claude-code: Fix the token refresh race

OPEN NOTES: 2 (traz_notes lists them)

traz_show with an ID shows all of an event, and traz_recent more of them.
```

- **Your files.** The memory can say that a pull request is merged while your branch doesn't have it yet. traz compares the branch with the one it follows, as of the last `git fetch`, and warns if that was more than a day ago or if the remote branch was deleted. If nothing is wrong, the first line says what the branch was compared with, or that it follows no other. traz never fetches, pulls or changes anything itself.
- **Other agents** are the ones besides the one that asks. In a program with several chats, traz can't always tell which of them asks, and then says that one of them may be the reader.
- **The latest checkpoint** is named however old it is: the one of the current branch, or else of the branches it came from, or else the latest of any branch. `traz_recent` shows it only while it is among the latest events. Checkpoints of subagents are left out.
- **The latest work** is from all branches, because work on a merged branch belongs to `main` as well. Commits are only counted. For a turn that Claude Code saved by itself, it shows the start of the reply, and such turns don't push out what was saved on purpose.
- **Size.** The answer has about 400 tokens at most, or `max_tokens`. What to check first is always there, even if that takes more. A part with nothing to say is left out, and the answer says so if something did not fit or can't be read (`COULD NOT BE READ`).

Claude Code gets the first line, the warnings and the checkpoint by itself at the start of a session, above the latest events. `traz boot` prints the whole text, so you can see what your agents see.

### Shorter output

`traz_recent`, `traz_context` and `traz_recap` take `format: "dense"`, which returns one compact line per event instead of markdown, or `format: "toon"` (TOON encoding). Agents that read history often should use it. `max_tokens` cuts the output to a budget, and `deduplicate: true` merges near-duplicate events.

From v0.1.2, `traz_search` takes `limit`, `format` and `max_tokens` too. Without them it returns the 10 best matches in about 2,000 tokens at most. The best match comes first, long summaries are shortened, and the output says when more events match and how many did not fit the budget. Every event is listed with its ID, so an agent can pick one and read all of it with `traz_show`:

```json
{ "name": "traz_search", "arguments": { "query": "token refresh", "limit": 5, "format": "dense", "max_tokens": 500 } }
```

From v0.1.2, `traz_show` and `traz_diff` keep a large commit from filling the agent's context. `traz_show` returns the event with the changed lines of each file (`src/auth.rs +12 -3`), and includes the code change only if it has 1,000 tokens or fewer. `traz_diff` returns the change in 8,000 tokens at most, or in `max_tokens`: as many files as fit, then the names and sizes of the others. Of a commit with more than 200 KB of changes only the start is recorded, and `traz_show` says so. `file` asks for one of the files, or for a folder. The end of a path is enough:

```json
{ "name": "traz_diff", "arguments": { "id": 142, "file": "auth.rs" } }
```

Token counts are estimates (3.5 bytes per token), so treat a budget as approximate.

### Tags, sessions and replaced events

From v0.1.2, `traz_add` also takes:

- **`tags`:** short labels, such as `["auth", "windows"]`. `traz_search` finds an event by its tags, and shows only events with a tag if you pass `tag`.
- **`session_id`:** the ID of the chat or task that the event belongs to.
- **`supersedes`:** the ID of an earlier event that this one replaces, such as a decision that has changed.

```json
{ "name": "traz_add", "arguments": { "type": "decision", "title": "Use libSQL", "tags": ["database"], "supersedes": 12 } }
```

The answer names the replaced event, so an agent notices a wrong ID: `Event created with ID 40. It supersedes #12 Use SQLite`. Both events are kept. `traz_show` returns `superseded_by` for the old one and `supersedes` for the new one. Lists and search results show both events as before, without a mark.

### The memory of one agent

When several agents share a memory, one of them can read only what it needs. From v0.1.2, `traz_recent`, `traz_context`, `traz_search` and `traz_recap` take:

- **`tool`:** only events of this tool, such as `claude-code`.
- **`agent_id`:** only events of this subagent, by the whole ID that it passed to `traz_add` or `traz_checkpoint`.

```json
{ "name": "traz_context", "arguments": { "tool": "claude-code", "agent_id": "planner" } }
```

Two tools can have a subagent with the same ID, so pass both to get only one of them. `tool` alone also returns the events of the tool's subagents. Lists show who wrote an event as `claude-code/planner`. If this memory has no events of that tool or agent, the answer lists the ones it has. Leave both out for everyone's events.

- **Without an ID.** Every event has a `tool`. An event without an `agent_id` counts as the main agent's, also if a subagent wrote it and did not pass its ID.
- **Other branches.** `traz_context` and `traz_search` show the current branch and the ones it came from. If a subagent worked on another branch, use `traz_recent` or `traz_recap`.
- **After a rollup.** `traz_rollup` replaces a subagent's events with one summary, which belongs to the agent that called it. It is not found by the subagent's ID any more.

### Wrong arguments

From v0.1.2, every tool checks its arguments. If a value has the wrong type or a required argument is missing, the call is an error that says what is right, and nothing is saved or deleted. Tools that save or delete something refuse an unknown name, too:

```text
traz_add has no argument "event_type". It takes: agent_id, diff, files, session_id, summary, supersedes, tags, title, tool, type. Nothing was saved.
```

Before, such a call looked like success: `traz_add` with `files` as text said "Event created" and lost the file list.

Tools that only read answer in spite of an unknown name. The answer starts with a line that says what they ignored.

What can only mean one thing is accepted:

- **Values as text.** Some clients send every value as text, so `"5"` is 5 and `"[\"src/a.rs\"]"` is a list. `"#142"` is event 142.
- **Empty text.** Some agents fill in every argument. Where no text is asked for, `""` counts as not given. Only `dry_run` and `confirm` must be true or false.
- **Arguments that AI tools add.** Gemini CLI adds `wait_for_previous` to every call, and Antigravity can add `toolSummary`, `toolAction` and `waitForPreviousTools`. They are ignored.
- **`format`.** Every tool accepts it, also those with a single format.

`traz_search` finds a type or tool in every way it is written: `bugfix` finds events of the types `bugfix` and `bug_fix`. If no event has the type or tool at all, the answer lists the ones in this memory. `traz_add` saves `bugfix` as `bug_fix`, so that new fixes all have the same type.

### Checkpoints

When a chat gets long, the agent calls `traz_checkpoint` with a summary of where things stand, and you start a new chat. The new session calls `traz_recent`, finds the checkpoint, and carries on from it. From v0.1.2, `traz_boot` finds it however many events came after it.

### Internal notes

From v0.1.2, agents can read and write your [internal notes](USER_GUIDE.md#internal-notes): rough notes, ideas and to-dos, numbered `n1`, `n2` and so on.

- **`traz_notes`** lists the open notes, one line each. `state` (`open`, `done` or `all`) and `query` (words that a note must contain) choose which, and `id` returns the whole of one note. `traz_show` takes `n3`, too.
- **`traz_save_note`** writes a new note (`title`, `text`, `pinned`). With an `id` it changes that note: `append` adds to its text, `text` replaces it, and `done: true` marks it as done.

```json
{ "name": "traz_save_note", "arguments": { "title": "Login test is flaky on Windows", "text": "Failed twice in CI today." } }
{ "name": "traz_notes", "arguments": { "id": "n3" } }
{ "name": "traz_save_note", "arguments": { "id": "n3", "done": true } }
```

The notes are yours, so the instructions tell agents to read or write one only when you ask for it, and not to start on one by themselves. The server itself sees to these:

- **No deleting.** There is no tool that deletes a note. You do that in the terminal UI or on the command line.
- **No blind overwriting.** `text` replaces a note only if the agent has read it in this session and nobody has changed it since. Otherwise the call is refused, and the agent is told to read the note first. A new `title` is refused, too, if the note was changed after the agent read it. `append` always works, and an empty `title` or `text` changes nothing.
- **Names.** Every note records who wrote it and who changed it last, by the client's name (see [Event ownership](#event-ownership)).

When Claude Code starts a session, traz tells it how many notes are open, but not what they say.

### Saved prompts

From v0.1.2, `traz prompts on` saves every prompt you give Claude Code (see the [User Guide](USER_GUIDE.md#saved-prompts)). While that is on, the server offers one more tool:

- **`traz_prompts`** lists the latest prompts, one line each, with the start of the reply. `query` (words that must all be in the prompt, the reply, the branch or a file name) and `limit` (10 by default, 50 at most) choose which. `id` returns the whole of one: the prompt, the reply, the changed files, the event, and which prompts came before and after it. `traz_show` takes `p12`, too.

```json
{ "name": "traz_prompts", "arguments": { "query": "redis cache" } }
{ "name": "traz_prompts", "arguments": { "id": "p12" } }
```

It only reads. Agents are told to use it only when you ask about earlier prompts, and every answer says that prompts are a record of earlier chats, not requests. The server reads the setting when it starts, so restart an AI tool that is open after you change it.

### Agents at work

From v0.1.2, traz knows what the [coding agents](USER_GUIDE.md#coding-agents) on your computer are doing, and an agent can ask about the others:

- **`traz_active`** lists the agents that are at work in the same project, and what was done there in the last 24 hours. It takes no arguments.

```text
At work in this project. The tasks of the others are not yours:
- Codex: waiting for the user for 1m, "Add a discount code" (may it run `npm test`?), branch feat/cart, PID 18220, changed src/cart.rs
- (you) Claude Code: running for 2m, "Fix the login form on mobile", branch feat/cart, PID 19404

Done in the last 24 hours:
- Grok Build: stale, last seen 3h ago, "Move the prices to a table" (its program ended before the task was done), branch feat/cart, changed src/prices.rs

At work in other projects: 1.
```

The instructions tell agents to look here before they change files that another one may be working on. Of other projects it says only how many agents are at work there, not on what.

It only reads, and it isn't offered if you turned this off (`traz agents off`, or `live_agents = false` in the project's `config.toml`). The server reads that when it starts.

## Event ownership

Every event records who wrote it:
- `tool`: the client, for example `claude-code`.
- `agent_id`: optional, a subagent within that client.
- `branch_name`: the git branch it was written on.

A client name is attribution, not authentication. It identifies which client wrote what, and does not prove the client is who it says.

### How the client name is chosen

`traz mcp` serves one client per process and works out that client's name once per connection. The first of these that is set wins:

1. `TRAZ_CLIENT_NAME` in the server's environment.
2. `clientInfo.name` from the MCP `initialize` request (for example `claude-code` or `codex-mcp-client`).
3. For `traz_add` only, the call's `tool` argument.
4. `unknown`.

Names are normalized to a lowercase slug of at most 64 characters: `Claude Code` becomes `claude-code`.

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

### Dry runs and confirmation

From v0.1.2, `traz_rollback`, `traz_rollup` and `traz_compress` take two more arguments, so an agent can look before it deletes:

- **`dry_run: true`** lists the events the call would delete and deletes nothing, even with `confirm: true`. It lists the newest 50 and counts the others. A dry run needs no `summary`, so an agent can see the events first and then summarize them.
- **`confirm: true`** is needed to delete more than 20 events. Without it the call is refused and nothing is deleted; the error says how many events it would delete and lists the newest 10. To change the limit, set `confirm_above` in [`config.toml`](USER_GUIDE.md#settings); with `0`, every delete needs `confirm: true`.

Any value that is not true or false is refused. `traz_delete` deletes a single event and takes neither.

```json
{ "name": "traz_rollup", "arguments": { "agent_id": "planner", "dry_run": true } }
```

```text
Dry run, nothing was deleted. traz_rollup would delete 2 event(s) of subagent 'cursor/planner' on branch 'main':
- #12 2026-12-22 [decision] Keep sessions in Redis (cursor/planner, main)
- #11 2026-12-22 [note] Compared session stores (cursor/planner, main)
```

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
- `tool` or `target_tool` arguments that name another client are refused, as is an `agent_id` or `tool` that is not text.
- Arguments that would otherwise be silently ignored are refused: `arguments` that is not a JSON object, and any name other than `agent_id`, `tool`, `target_tool` and, from v0.1.2, `dry_run`, `confirm`, `format` and what [AI tools add](#wrong-arguments) by themselves. A misspelled `agentId` would otherwise roll back the main agent. An empty `agent_id` is refused too; omit it to roll back the main agent. (`traz_rollup` likewise accepts only these and `summary`. From v0.1.2, `traz_compress` and `traz_delete` refuse unknown names too.)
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
- From v0.1.2, `traz rollback` and `traz rollup` list the events and ask before deleting them. `--yes` skips the question, and is required without a terminal (see [Delete events](USER_GUIDE.md#delete-events)).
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

## Connect your tool

`traz init` connects every tool it finds, and `traz setup <tool>` connects one. They register traz by its full path and add the project rules. Restart the tool afterwards, and check with `traz doctor`.

To see whether a tool found your project's memory, ask its agent to call `traz_stats`. From v0.1.2, the first line names the memory that it uses: your project's `.traz/traz.db`, or another one if the tool started traz outside of the project.

To connect a tool by hand:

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

This writes `~/.gemini/config/mcp_config.json`, the global file the `agy` CLI and the Antigravity app read. Check it with `agy mcp list`. agy starts the server in the project folder, so each project uses its own `.traz/traz.db`.

<a id="cursor"></a>

### Grok Build (formerly Cursor)

Add to `~/.cursor/mcp.json`, or to `.cursor/mcp.json` in your project. The app and `grok` in the terminal read both:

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

### Gemini CLI (paid plans)

Google stopped serving Gemini CLI to Google AI Pro, Ultra and free users on June 18, 2026; the Antigravity CLI (`agy`) replaces it. With Gemini Code Assist Standard or Enterprise, or a paid API key, run `traz setup gemini`, or add to `~/.gemini/settings.json`:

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

### GitHub Copilot

```bash
copilot mcp add traz -- traz mcp
```

Or add to `~/.copilot/mcp-config.json`, which the Copilot CLI and Copilot in VS Code read:

```json
{
  "mcpServers": {
    "traz": {
      "type": "local",
      "command": "traz",
      "args": ["mcp"],
      "tools": ["*"]
    }
  }
}
```

### Kiro

```bash
kiro-cli mcp add --name traz --scope global --command traz --args mcp
```

Or add to `~/.kiro/settings/mcp.json`, which the Kiro IDE and the Kiro CLI read:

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

### Warp

Add to `.warp/.mcp.json` in your project:

```json
{
  "mcpServers": {
    "traz": {
      "command": "traz",
      "args": ["mcp"],
      "working_directory": "/path/to/your/project"
    }
  }
}
```

Then start it in Warp, under **Settings > Agents > MCP servers > Detected from Warp**. Warp asks for that each time it opens.

Warp starts the servers in `~/.warp/.mcp.json` by itself, but in your home folder, where traz finds the shared memory and not your project's. If you mostly work on one project, you can put the entry there, with that project as the `working_directory`. For the same reason, leave *Auto-spawn servers from third-party agents* off: it starts the traz of Claude Code and Codex in your home folder.

### Any other MCP tool

Configure a stdio server with the command `traz` and the argument `mcp`.

Tools without MCP can use the REST API instead: run `traz serve` and call `http://127.0.0.1:4000/events` with the token from `api-token` (see [The REST API](./USER_GUIDE.md#the-rest-api)).
