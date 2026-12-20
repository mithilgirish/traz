# Architecture

How traz v0.1.0 is put together, for contributors and anyone curious.

## Overview

traz runs entirely on your machine. There is no account or cloud service, and nothing leaves your computer.

```text
 AI tools (Claude Code, Codex, Cursor, …)       git hooks, you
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
| `traz` (`crates/traz-cli`) | The `traz` command: argument parsing, output, `init`, `setup`, `doctor`, Cuby |
| `traz-core` | The `Event` model, configuration, and the dense output format |
| `traz-db` | SQLite storage (`rusqlite`): schema, writes, search, statistics |
| `traz-embeddings` | Optional local embeddings: `all-MiniLM-L6-v2` through `fastembed`, run on your CPU |
| `traz-mcp` | The MCP server behind `traz mcp` |
| `traz-api` | The REST API behind `traz serve` (Axum) |
| `traz-integrations` | Git capture and hooks, and the setup text for each AI tool |
| `traz-tui` | The terminal UI behind `traz tui` (`ratatui`) |

## Ways in

**Command line.** `traz log`, `traz search`, `traz recent` and the rest read and write the database directly. The git hooks from `traz init --hook` call `traz capture` after each commit, and `traz add` on branch switches and pushes.

**MCP.** Each AI tool starts its own `traz mcp` process and talks to it over stdin and stdout. The tool calls `traz_recent` to catch up and `traz_add` to record work.

**REST API.** `traz serve` listens on `localhost:4000` for tools that don't speak MCP.

**Terminal UI.** `traz tui` shows the timeline with each event's details and diff.

## Storage

The database is `.traz/traz.db` in your project, or a shared one in your system's data folder (see the [User Guide](./USER_GUIDE.md#where-your-timeline-lives)). It runs in WAL mode so the CLI, hooks and MCP servers can use it at the same time.

- `events` holds the timeline, including each event's files and diff.
- `event_embeddings` holds a 384-dimension vector per event when embeddings are on.

## Search

`traz search` and `traz_search` combine two lists:

1. A keyword match on titles, summaries, tools, types and file names.
2. When embeddings are on, the events whose vectors are closest to the query's, by cosine similarity computed in memory.

The two rankings are merged with reciprocal rank fusion, so an event that ranks well in both comes first.

## Dense format

`--dense` on the CLI, and `format: "dense"` in MCP, print one compact line per event instead of markdown: short type codes, no labels, and long diffs summarised. Agents that read history on every session use far fewer tokens this way.

## Blocking work

SQLite calls and embedding math block. In `traz-mcp` and `traz-api` they run on `tokio::task::spawn_blocking`, so a slow query or a model load doesn't hold up the threads handling requests.
