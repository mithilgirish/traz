# Architecture

How traz v0.1.1 is put together, for contributors and anyone curious.

## Overview

traz runs entirely on your machine. There is no account or cloud service, and nothing leaves your computer.

```text
 AI tools (Claude Code, Codex, …)               git hooks, you
          │ MCP over stdio                          │ CLI
          ▼                                         ▼
   ┌─────────────┐   ┌─────────────┐        ┌─────────────┐
   │  traz-mcp   │   │  traz-api   │        │  traz (CLI) │
   └──────┬──────┘   └──────┬──────┘        └──────┬──────┘
          └─────────────────┼──────────────────────┘
                            ▼
                     ┌─────────────┐      ┌─────────────────┐
                     │   traz-db   │ ───▶ │ traz-embeddings │
                     │   SQLite    │      │  (optional)     │
                     └─────────────┘      └─────────────────┘
```

## Crates

| Crate | What it does |
|---|---|
| `traz` (`crates/traz-cli`) | The `traz` command: argument parsing, output, `init`, `setup`, `doctor`, `hook`, Cuby |
| `traz-core` | The `Event` model, configuration, the dense output format, and what a terminal can show |
| `traz-db` | SQLite storage (`libsql`, async): schema and migrations, writes, search, branches and ownership, backups |
| `traz-embeddings` | Optional local embeddings: `all-MiniLM-L6-v2` through `fastembed`, run on your CPU |
| `traz-mcp` | The MCP server behind `traz mcp` |
| `traz-api` | The REST API behind `traz serve` (Axum) |
| `traz-integrations` | Git capture and hooks, Claude Code turn recording, and setup for each AI tool |
| `traz-tui` | The terminal UI behind `traz tui` (`ratatui`) |

## Ways in

**Command line.** `traz log`, `traz search`, `traz recent` and the rest read and write the database directly.

**Git hooks.** `traz init` installs `post-commit`, `post-merge`, `post-checkout` and `pre-push`. They call traz by its full path: `traz capture` after a commit, `traz capture --range ORIG_HEAD..HEAD` in the background after a merge or merging pull, and `traz add` for branch switches and pushes. Each block sits between `# >>> traz` markers, keeps the hook's own exit status and other content, and logs failures to `.git/traz-hooks.log` instead of stopping git. It comes after the hook's own commands, or before them if anything in it hints that the hook can end early (`exit`, `exec`, `set -e`, a file that it reads). A block that somebody put elsewhere stays there. In `pre-push` it always comes after them, because only a push that they allow is recorded, and so it does in a hook that amends the commit, sets `TRAZ_DB` or reads a `.env` file, which can set it. A hook that is not a shell script is left alone.

**Claude Code hooks.** `traz init` adds hooks to `.claude/settings.local.json` that run `traz hook claude …`. At the start of a session they give Claude recent context; at the end of a turn that edited files they record one `task` event with the prompt, the reply, the files and their diff. From v0.1.2, if the user turned on `save_prompts`, they also save each prompt when it is given and add what came of it when Claude stops: the start of the reply, the files edited since, and the event. No hook runs when the user stops Claude in the middle, so the hook of the next prompt looks for a note of that at the end of Claude Code's transcript.

**Live hooks.** From v0.1.2, `traz init` also adds hooks to Claude Code, Codex, Grok Build, GitHub Copilot, Kiro (not on Windows), Antigravity and OpenCode that run `traz hook <tool> <event>` when a task starts, waits for the user or ends. Agents wait for their hooks, so the ones that are only for this open no project memory: they write a row in a small database, `live.db`, and are done in a fraction of a second. If anything goes wrong, the agent goes on. `traz-integrations` finds the agent among the programs that the hook was started by, and keeps its process ID with the time that it started. A row whose process is gone, or is another program with the same ID by now, is marked as stale by whoever looks at the list next. No hook says that you answered a question, and Antigravity has none for `Esc`. So whoever looks also reads what the agent's own program keeps about itself: Claude Code's `sessions/<PID>.json`, Antigravity's `conversation_summaries.db` (opened read-only), and the chat of Codex. If such a file is missing, or looks different in another version, the hooks alone count.

**Shell hook.** Agents without hooks are seen by the shell, with the functions that it calls before and after a command (`preexec` and `precmd` in zsh, their counterparts in bash, fish and PowerShell). `traz shell-hook <shell>` prints them. They look at the name of the program only, and start `traz hook shell start` and `end` in the background for the ones that are agents.

**MCP.** Each AI tool starts its own `traz mcp` process and talks to it over stdin and stdout. The tool calls `traz_recent` to catch up (from v0.1.2, `traz_boot` first) and `traz_add` to record work.

**REST API.** `traz serve` listens on `127.0.0.1` (port 4000, unless you choose another) for tools that don't speak MCP. It accepts only loopback `Host` and `Origin` headers, and every route except `/health` needs the bearer token from `api-token` next to the database, compared in constant time.

**Terminal UI.** `traz tui` shows the timeline with each event's details and diff, and from v0.1.2 the internal notes, with an editor (`traz notes` opens them directly). Once a minute, apart from the screen, it checks that what was recorded before still is: that the `post-commit` hook runs traz or the last commit is in the memory, and that traz's Claude Code hooks are complete. If not, Cuby in the header turns red and says which command helps. The page of the coding agents (from v0.1.2, `traz agents` opens it directly) reads `live.db` and looks for the processes once a second. The last page (from v0.1.2, `traz cuby play` opens it directly) is Cuby's room, a picture made of half blocks (`▀`), so that each character shows two pixels. It counts the events by their type and the commits by their message. While it is open, it reads the files in `sessions/` once a second, in which the Claude Code hooks keep what Claude did in the current turn, to show which files it has edited so far.

## Storage

The database is `.traz/traz.db` in your project, or a shared one in your system's data folder (see the [User Guide](./USER_GUIDE.md#where-your-timeline-lives)). It runs in WAL mode with a busy timeout so the CLI, hooks and MCP servers can use it at the same time, and writes on a shared connection are serialised.

- `events` holds the timeline, including each event's files and diff.
- `events_fts` is an FTS5 index over titles, summaries, tools, types and files (`porter unicode61` tokenizer), kept in step by triggers.
- `event_embeddings` holds a 384-dimension vector per event when embeddings are on.
- `notes` (from v0.1.2) holds the [internal notes](./USER_GUIDE.md#internal-notes): title, text, who wrote each and who changed it last. Notes and events don't refer to each other, so nothing that deletes events touches a note. Each change to a note's text raises its `revision`; a writer that read an older one is refused instead of overwriting the change.
- `prompts` (from v0.1.2) holds the [saved prompts](./USER_GUIDE.md#saved-prompts): the text, the start of the reply, the branch, commit and chat, the edited files, and the UUIDs of the events with the changes: after a restore, the ID of an event can belong to another one. No search index covers them, so none turns up in a search of the timeline or in an agent's context.

What the coding agents are doing is not in this database, but in `live.db` in your system's data folder, for all projects together (from v0.1.2). Nothing in it is worth a backup: it is a list of the chats of the last week, it is made anew if it is damaged, and deleted text is overwritten (`secure_delete`).

Each event also records its git branch, its parent event, and which tool and subagent wrote it, which is what rollbacks, rollups and rewinds scope by. Opening a v0.1.0 database adds the new columns and index in place.

Anything that deletes events first copies the database to `.traz/backups/` (the newest 5 automatic backups are kept). A restore replaces the events and merges the notes and the saved prompts: it adds missing ones and keeps the later version of each. From v0.1.2, a [safety copy](./USER_GUIDE.md#safety-copies) of each project's memory also goes to the user data folder every day, written with the same `VACUUM INTO` as the backups.

Every event, note and prompt passes through `traz_core::redact` when it is written and when it is read: recognisable secrets are replaced with `[REDACTED]`, diffs of secrets files are dropped, and terminal control characters are removed. Doing it on write covers every source (CLI, MCP, hooks, git capture, REST, import); doing it on read covers events stored before it existed.

`traz scrub` (from v0.1.2) stores those the way they are shown. SQLite only marks replaced text as free, and the search index keeps words of deleted events for a while, so changing the rows is not enough. After that, in the same transaction, the index is rebuilt; then the whole file is written anew (`VACUUM`) and the `-wal` file beside it is emptied. Each backup and safety copy is cleaned in a copy of its own, which is checked before it takes the place of the old file, so an error or a power cut leaves the old one as it was.

## Search

`traz search` and `traz_search` combine two lists:

1. A full-text match from the FTS5 index, ranked by relevance.
2. When embeddings are on, the events whose vectors are closest to the query's, by cosine similarity computed in memory.

The two rankings are merged with reciprocal rank fusion, so an event that ranks well in both comes first. `traz_search` then cuts the list to a token budget, best matches first.

## Dense format

`--dense` on the CLI, and `format: "dense"` in MCP, print one compact line per event instead of markdown: short type codes, no labels, and long diffs summarised. Agents that read history on every session use far fewer tokens this way.

## Blocking work

Database calls are async through `libsql`. Computing an embedding is CPU work, so it runs on `tokio::task::spawn_blocking` and doesn't hold up the threads serving MCP or REST requests.

From v0.1.2, nothing that saves an event computes its embedding: a git hook or an agent would wait for the model to load. `traz mcp` and `traz serve` look for events without one every 30 to 60 seconds. One that has not loaded the model leaves new events to the others for one look, so that not every server on the computer keeps the model in memory. So an event gets its embedding within about two minutes. `traz search`, `traz_search` and REST add the embeddings of the newest 16 before they look, and a prompt in Claude Code those of 4, but not if somebody else is writing to the database. `traz tui` adds them in the background once a search has loaded the model, so typing does not wait. A text that the model fails on is left out, and costs the others nothing. The model reads 4 texts at a time, sorted by length because it fills them up to the longest, on half of the processor's threads. An embedding is stored only if the event still has the text that it was made from, so a secret that `traz scrub` removes meanwhile does not stay in one.
