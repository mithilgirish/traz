# All commands

Every command of traz with all of its options, made from the program itself. `traz help <command>` shows the same in your terminal. For what to use when, see [Commands](./commands.md).

## Set up

### traz init

Set up traz for this project, and connect your AI tools to it

Creates the project's `.traz/` folder; in a git repository, installs hooks that record every commit, the commits a merging pull brings in (such as PRs merged on GitHub), branch switches and pushes; and connects the AI coding tools it finds (Claude Code, Codex, Antigravity, OpenCode, GitHub Copilot, Kiro, Warp, and Grok Build, which was called Cursor) to traz, asking first. Safe to run again: it repairs what is missing and leaves the rest.

In a folder of a git repository, it sets up the whole repository, whose memory the git hooks use. Without a terminal (a script or an AI agent), it asks nothing, and connects no AI tools unless --yes is given.

| Option | What it does |
|---|---|
| `--no-hooks` | Do not install git hooks |
| `--tools <LIST>` | Set up only these AI tools (comma-separated: claude, codex, grok, agy, opencode, copilot, kiro, warp, or gemini for Gemini CLI on a paid plan) instead of the ones found |
| `--no-tools` | Do not set up any AI tools |
| `-y`, `--yes` | Set up the AI tools, and bring back a lost memory, without asking |
| `--with-embeddings` | Initialize with semantic search embeddings (fastembed model) |
| `--here` | Give this folder a memory of its own, though it is part of a repository. The git hooks go on to use the memory of the whole repository |

### traz setup

Connect one AI tool to traz, or show how where traz cannot do it

| Option | What it does |
|---|---|
| `<TOOL>` | The tool. An older name works, too, such as cursor for grok. For git and shell, traz only shows how: `claude`, `codex`, `grok`, `agy`, `gemini`, `opencode`, `copilot`, `kiro`, `warp`, `aider`, `git`, `shell` |

### traz doctor

Troubleshoot current traz installation (SQLite FTS5, embedding model files, data path)

### traz status

Show current traz status and database stats

### traz completions

Let the Tab key complete traz's commands and options in your shell

Prints the code for that. Without a shell, it shows the line to add to the file that each shell reads when it starts.

| Option | What it does |
|---|---|
| `[SHELL]` | The shell that you use: `zsh`, `bash`, `fish`, `powershell` |

## See what happened

### traz recent

Show recent engineering events (newest first)

| Option | What it does |
|---|---|
| `-l`, `--limit <LIMIT>` | Maximum number of events to display. Default: `10` |
| `--tool <TOOL>` | Filter by tool |
| `--agent-id <AGENT_ID>` | Filter by subagent |
| `--type <EVENT_TYPE>` | Filter by event type |
| `--json` | Output as raw JSON |
| `--dense` | Use dense AI-optimized format (~50-70% fewer tokens) |
| `--budget <BUDGET>` | Maximum token budget (truncates output to fit) |
| `--deduplicate` | Merge near-duplicate events |

### traz timeline

Show the full chronological timeline (oldest first)

| Option | What it does |
|---|---|
| `-l`, `--limit <LIMIT>` | Maximum number of events. Default: `200` |
| `--json` | Output as raw JSON |

### traz recap

Summarize recent events from a given timeframe (morning recap)

| Option | What it does |
|---|---|
| `--hours <HOURS>` | Hours to recap. Default: `24` |
| `--tool <TOOL>` | Filter by tool |
| `--agent-id <AGENT_ID>` | Filter by subagent |

### traz show

Show full details of a specific event, an internal note or a saved prompt

| Option | What it does |
|---|---|
| `<ID>` | Event ID, such as 42, an internal note's, such as n3, or a prompt's, such as p12 |
| `--json` | Output as raw JSON |

### traz diff

Show the full code diff for a specific event

| Option | What it does |
|---|---|
| `<ID>` | Event ID to view the diff for |
| `[FILE]` | Only this file or folder. The end of a path is enough: main.rs |

### traz stats

Show database statistics and storage info

| Option | What it does |
|---|---|
| `--json` | Output as raw JSON |

### traz tui

Start the interactive terminal timeline explorer (TUI dashboard)

### traz cuby

Interact with Cuby, the context pet

| Option | What it does |
|---|---|
| `[SUBCOMMAND]` | Subcommand for Cuby: play (opens its room), status, ask, feed, talk, mood, pet, sing, dance. Default: `status` |
| `[ARGS]...` | Additional arguments for the Cuby subcommand |

## Search

### traz search

Search events by keyword across titles, summaries, tools, and files

| Option | What it does |
|---|---|
| `<QUERY>` | Search query |
| `-l`, `--limit <LIMIT>` | Maximum results. Default: `10` |
| `--tool <TOOL>` | Filter by tool |
| `--agent-id <AGENT_ID>` | Filter by subagent |
| `--type <EVENT_TYPE>` | Filter by event type |
| `--tag <TAG>` | Filter by tag |
| `--since <SINCE>` | Filter since a specific duration string (e.g. "1w" for one week ago, "3d" for 3 days ago) |
| `--json` | Output as raw JSON |

### traz backfill-embeddings

Generate embeddings for events that are missing them (e.g., from before semantic search was enabled)

## Record

### traz log

Quickly log a manual event shorthand

| Option | What it does |
|---|---|
| `<MESSAGE>` | Short descriptive title or message |
| `-s`, `--summary <SUMMARY>` | What was done and why (shown as the event's summary) |
| `--files <FILES>` | Comma-separated files the event is about (with --diff, the changed files are used when this is not given) |
| `--type <EVENT_TYPE>` | Event category (defaults to decision). Default: `decision` |
| `--tool <TOOL>` | Source tool (defaults to cli). Default: `cli` |
| `--diff` | Capture uncommitted git diff automatically |

### traz add

Add a new engineering event to the timeline

| Option | What it does |
|---|---|
| `--tool <TOOL>` | Source tool name (e.g. cursor, aider, claude, gemini) |
| `--event-type <EVENT_TYPE>` | Event category (e.g. bug_fix, refactor, feature, decision) |
| `--title <TITLE>` | Short descriptive title |
| `--summary <SUMMARY>` | Longer summary explaining context and reasoning |
| `--files <FILES>` | Comma-separated list of affected files |
| `--tags <TAGS>` | Comma-separated tags |
| `--session <SESSION>` | Session identifier to group related events |
| `--agent-id <AGENT_ID>` | Subagent of the tool that did the work |
| `--supersedes <ID>` | ID of the earlier event that this one replaces |
| `--diff` | Capture uncommitted git diff automatically |
| `--metadata <METADATA>` | Custom JSON metadata string to associate with the event |

### traz capture

Record git commits as traz events

Without options, records the latest commit (what the post-commit hook runs). Commits already recorded are skipped, so running it again is harmless.

| Option | What it does |
|---|---|
| `--commit <COMMIT>` | Record this commit (a hash, branch or tag) instead of HEAD |
| `--range <RANGE>` | Record every commit in this range, such as `ORIG_HEAD..HEAD` or `main~20..main` (merge commits excepted; at most 200) |

### traz checkpoint

Mark the current state as a memory checkpoint

| Option | What it does |
|---|---|
| `-m`, `--message <MESSAGE>` | Optional message for the checkpoint |
| `--tool <TOOL>` | Tool recorded as the checkpoint's owner (defaults to cli). Default: `cli` |
| `--agent-id <AGENT_ID>` | Subagent recorded as the checkpoint's owner |

## Notes, prompts and agents

### traz note

Write an internal note: an idea, a to-do, something to remember

Internal notes are kept apart from the timeline, and you and your AI agents can both read them. The first line is the note's title.

Without any text, it opens an editor, or reads the note from a pipe: `git diff --stat | traz note`.

| Option | What it does |
|---|---|
| `[TEXT]...` | The note |
| `--text <TEXT>` | Text below the title (`-` reads it from a pipe) |
| `--pin` | Keep the note at the top of the list |
| `--tool <TOOL>` | The AI agent that writes the note (it is yours without this) |

### traz notes

Open the internal notes, or list, search and change them

Without a command, it opens the notes page of the terminal UI. Where the output is not a terminal, it lists the open notes instead.

#### traz notes list

List the open notes

| Option | What it does |
|---|---|
| `--done` | List the notes that are done instead |
| `--deleted` | List the recently deleted notes instead |
| `--all` | List the open, done and recently deleted notes |
| `--json` | Output as raw JSON |

#### traz notes search

Find the open and done notes that contain all of the given words

| Option | What it does |
|---|---|
| `<WORDS>...` | The words, in any order |
| `--json` | Output as raw JSON |

#### traz notes show

Show a whole note

| Option | What it does |
|---|---|
| `<NOTE>` | The note, such as n3 |
| `--json` | Output as raw JSON |

#### traz notes edit

Change a note

Without an option, it opens the note in an editor.

| Option | What it does |
|---|---|
| `<NOTE>` | The note, such as n3 |
| `--title <TITLE>` | Replace the title |
| `--text <TEXT>` | Replace the text below the title (`-` reads it from a pipe) |
| `--append <APPEND>` | Add this below the text (`-` reads it from a pipe) |
| `--tool <TOOL>` | The AI agent that changes the note (it is you without this) |

#### traz notes done

Mark notes as done

| Option | What it does |
|---|---|
| `<NOTE>...` | The notes, such as n3 n5 |

#### traz notes open

Mark notes that are done as open again

| Option | What it does |
|---|---|
| `<NOTE>...` | The notes, such as n3 n5 |

#### traz notes pin

Keep notes at the top of the list

| Option | What it does |
|---|---|
| `<NOTE>...` | The notes, such as n3 n5 |

#### traz notes unpin

Stop keeping notes at the top of the list

| Option | What it does |
|---|---|
| `<NOTE>...` | The notes, such as n3 n5 |

#### traz notes delete

Delete notes; `traz notes restore` can bring them back for 30 days

| Option | What it does |
|---|---|
| `<NOTE>...` | The notes, such as n3 n5 |
| `--forever` | Delete them for good, after asking |
| `-y`, `--yes` | With --forever, delete without asking for confirmation |

#### traz notes restore

Bring deleted notes back

| Option | What it does |
|---|---|
| `<NOTE>...` | The notes, such as n3 n5 |

### traz prompts

List the prompts you gave Claude Code, or search and delete them

traz saves them only after `traz prompts on`: each with the start of the reply, the branch, and the files that Claude Code changed. They are kept apart from the timeline.

#### traz prompts list

List the latest prompts

| Option | What it does |
|---|---|
| `-n`, `--limit <LIMIT>` | How many to list. Default: `20` |
| `--json` | Output as raw JSON |

#### traz prompts search

Find the prompts that contain all of the given words

Looks at the prompt, the reply, the branch and the names of the files.

| Option | What it does |
|---|---|
| `<WORDS>...` | The words, in any order |
| `-n`, `--limit <LIMIT>` | How many to list. Default: `20` |
| `--json` | Output as raw JSON |

#### traz prompts show

Show a whole prompt, and what came of it

| Option | What it does |
|---|---|
| `<PROMPT>` | The prompt, such as p12 |
| `--json` | Output as raw JSON |

#### traz prompts on

Save every prompt you give Claude Code from now on

#### traz prompts off

Do not save prompts any more. The saved ones stay

#### traz prompts delete

Delete prompts for good, after asking

| Option | What it does |
|---|---|
| `[PROMPT]...` | The prompts, such as p12 p13 |
| `--all` | Delete all of them |
| `-y`, `--yes` | Delete without asking for confirmation |

### traz agents

See what the coding agents on this computer are doing

Shows every chat with Claude Code, Codex, Grok Build and others: whether it is running, waiting for you, completed, failed or stale, and its task, folder and process. `traz setup` adds the hooks for this.

Without a command, it opens the agents page of the terminal UI. Where the output is not a terminal, it lists them instead.

#### traz agents list

List the open chats, and those that were closed in the last 24 hours

| Option | What it does |
|---|---|
| `--all` | Those that were closed earlier, too (traz keeps them for a week) |
| `--json` | Output as raw JSON |

#### traz agents clear

Remove the agents whose task is over: completed, failed, stopped or stale

One whose chat is still open comes back with its next task.

#### traz agents on

Keep what the coding agents are doing (this is on from the start)

#### traz agents off

Do not keep it any more, in any project, and forget what is there

## Delete events

### traz delete

Delete an event by its ID

Shows the event and asks before deleting it, unless --yes is given. Without a terminal (a script or an AI agent), --yes is required.

| Option | What it does |
|---|---|
| `<ID>` | Event ID to delete |
| `-y`, `--yes` | Delete without asking for confirmation |

### traz undo

Undo the last event (deletes the most recent entry)

Shows the event and asks before deleting it, unless --yes is given. Without a terminal (a script or an AI agent), --yes is required.

| Option | What it does |
|---|---|
| `-y`, `--yes` | Delete without asking for confirmation |

### traz rewind

Rewind the current branch to an event (deletes later events on this branch)

Deletes every event recorded after &lt;ID> on the current git branch, from every tool and agent, checkpoints included. Events on other branches are kept. &lt;ID> must be on the current branch. Outside a git repository only events recorded outside git are affected. Refuses, deleting nothing, if git cannot tell which branch is checked out.

Shows the events and asks before deleting them, unless --yes is given. Without a terminal (a script or an AI agent), --yes is required.

| Option | What it does |
|---|---|
| `<ID>` | The event to rewind to (this event is kept) |
| `--all-branches` | Delete later events on every branch, not just the current one |
| `-y`, `--yes` | Delete without asking for confirmation |

### traz rollback

Roll back one owner's memory to its last checkpoint on the current branch

Deletes only the events the owner (`--tool`, plus `--agent-id` for a subagent) wrote after its own latest checkpoint on the current branch (or, outside git, among events with no branch). Other tools' and agents' events, other branches and all checkpoints are kept. Use the same `--tool` and `--agent-id` as the `traz checkpoint` you are returning to.

Shows the events and asks before deleting them, unless --yes is given. Without a terminal (a script or an AI agent), --yes is required.

| Option | What it does |
|---|---|
| `--tool <TOOL>` | Tool whose memory to roll back (defaults to cli). Default: `cli` |
| `--agent-id <AGENT_ID>` | Subagent whose memory to roll back; omit for the tool's main agent |
| `-y`, `--yes` | Delete without asking for confirmation |

### traz rollup

Rollup subagent memory into a single summary event and delete the subagent's episodic memory

Only the subagent's events on the current branch (or, outside git, events with no branch) are deleted. Checkpoints are always kept. The summary event is recorded as written by `cli`.

Shows the events and asks before deleting them, unless --yes is given. Without a terminal (a script or an AI agent), --yes is required.

| Option | What it does |
|---|---|
| `-a`, `--agent-id <AGENT_ID>` | The agent ID to rollup |
| `-s`, `--summary <SUMMARY>` | The summary text for the rollup event |
| `--target-tool <TARGET_TOOL>` | Tool whose subagent to roll up (e.g. cursor, claude-code). Needed when more than one tool has events for this agent ID; otherwise inferred |
| `-y`, `--yes` | Delete without asking for confirmation |

### traz compress

Compress older events into a single summary epoch to save context size

Replaces every event older than --days, on every branch and from every tool (earlier epochs excepted), with one epoch event. Its summary is --summary followed by a list of the events it replaced. A backup is taken first; restoring it with `traz restore` brings the events back (a restore replaces the whole database).

Shows the events and asks before deleting them, unless --yes is given. Without a terminal (a script or an AI agent), --yes is required.

| Option | What it does |
|---|---|
| `-d`, `--days <DAYS>` | Number of days old an event must be to be compressed (at most 36500). Default: `14` |
| `-s`, `--summary <SUMMARY>` | What the compressed work was (not empty, at most 5000 bytes) |
| `-y`, `--yes` | Delete without asking for confirmation |

## Keep the memory safe

### traz backup

Back up the memory database, or list its backups

traz also backs up automatically before anything deletes events (rollback, rewind, compress, rollup, delete, undo and restore) and keeps the newest `backup_keep` automatic backups (default 5; set it in config.toml, 0 turns them off). Manual backups are kept until you delete them. Backups are stored in a `backups` folder next to the database.

Every day, a safety copy of a project's memory also goes to your user data folder, for when the project's `.traz` folder gets deleted. --list shows those too, and `traz init` brings the latest one back.

| Option | What it does |
|---|---|
| `--list` | List the backups, newest first, instead of taking one |

### traz restore

Replace all memory with the contents of a backup

&lt;BACKUP> is a file name from `traz backup --list`, or a path. The current memory is backed up first, so a restore can itself be undone. Asks for confirmation unless --yes is given.

| Option | What it does |
|---|---|
| `<BACKUP>` | Backup file name or path |
| `-y`, `--yes` | Restore without asking for confirmation |

### traz scrub

Remove secrets that are still in the files of the memory

traz hides secrets (keys, tokens, passwords) before it stores anything. What was stored before traz knew a kind of secret is only hidden when it is shown. This removes it from the database, its backups and its safety copies. Nothing else changes.

Shows what holds secrets and asks before removing them, unless --yes is given. Without a terminal (a script or an AI agent), --yes is required. It cannot be undone, and no backup is taken, because a backup would hold the secrets again. Change them where they are used, too: AI tools may have read them.

| Option | What it does |
|---|---|
| `--secret` | Remove a text of your own, too: traz asks for it, and does not show it. For a password or a name that nothing marks as a secret. It is replaced everywhere, exactly as you type it. A script can pipe in one or more, each on a line of its own |
| `--dry-run` | Show what holds secrets, and change nothing |
| `-y`, `--yes` | Remove them without asking for confirmation |

### traz export

Export all events as a JSON array to stdout

### traz import

Import events from JSON on stdin

## For AI tools and programs

### traz boot

Show what an AI agent should know before it starts

Whether your files are behind the remote branch, which coding agents are at work in this project, where the work stopped, what was done last, and how many internal notes are open. AI tools get the same from `traz_boot`. It only reads: it never fetches or pulls.

| Option | What it does |
|---|---|
| `--budget <BUDGET>` | Maximum token budget (what to check first is always shown). Default: `400` |

### traz context

Generate a context summary for AI agents (markdown)

| Option | What it does |
|---|---|
| `-q`, `--query <QUERY>` | Optional semantic query to fetch only context relevant to your current task |
| `-l`, `--limit <LIMIT>` | Number of recent events to include. Default: `10` |
| `--tool <TOOL>` | Filter by tool |
| `--agent-id <AGENT_ID>` | Filter by subagent |
| `--json` | Output as raw JSON instead of markdown |
| `--dense` | Use dense AI-optimized format (~50-70% fewer tokens) |
| `--budget <BUDGET>` | Maximum token budget (truncates output to fit) |
| `--deduplicate` | Merge near-duplicate events |

### traz mcp

Start the MCP (Model Context Protocol) stdio server

### traz serve

Start the local REST API server for tool integrations

| Option | What it does |
|---|---|
| `-p`, `--port <PORT>` | Port to listen on, instead of `api_port` in config.toml or `$TRAZ_PORT` (4000 if nothing is set) |

### traz hook

Handle agent lifecycle hooks for automated context injection and observation capture

| Option | What it does |
|---|---|
| `<PLATFORM>` | Agent platform name (e.g., claude, cursor, gemini) |
| `<EVENT>` | Lifecycle hook event type (e.g., session-init, context, observation, file-edit, summarize) |

### traz shell-hook

Print the code with which a shell tells traz about coding agents

It is for the file that the shell reads when it starts: `traz setup shell` shows the line for each shell.

| Option | What it does |
|---|---|
| `<SHELL>` | The shell that you use: `zsh`, `bash`, `fish`, `powershell` |
