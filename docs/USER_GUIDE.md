# User Guide

Everything traz v0.1.0 can do from the command line and the terminal UI.

---

## Events

traz keeps a timeline of **events**. Each event has:

- **tool**: what recorded it, such as `git`, `claude-code`, `cursor` or `cli`
- **type**: what kind of event it is, such as `commit`, `bug_fix`, `refactor` or `decision`
- **title**: one line saying what happened
- **summary** (optional): the reasoning or detail
- **files** (optional): the files it touched
- **diff** (optional): the patch
- **timestamp**: when it happened

---

## Where your timeline lives

`traz init` creates `.traz/traz.db` in your project. traz uses the nearest `.traz/traz.db` in the current folder or any parent folder, so each project keeps its own timeline.

Outside a project, traz uses a shared database in your system's data folder:

| System | Path |
|---|---|
| Linux | `~/.local/share/traz/traz.db` |
| macOS | `~/Library/Application Support/traz/traz.db` |
| Windows | `%APPDATA%\traz\traz.db` |

### Settings

- `TRAZ_DB=/path/to/traz.db` uses that database instead.
- `TRAZ_PORT=7474` changes the port `traz serve` listens on (default `4000`).

A `config.toml` next to the database holds the same settings:

```toml
api_port = 4000
embeddings_enabled = false   # true after `traz init --with-embeddings`
```

---

## Commands

### See what happened

```bash
traz recent                 # the latest 10 events, newest first
traz recent --tool cursor   # only events from one tool
traz recent --type bug_fix  # only one kind of event
traz recent --limit 30

traz timeline               # the whole timeline, oldest first
traz recap                  # the last 24 hours
traz recap --hours 72
traz show 42                # everything about event 42
traz diff 42                # the patch recorded with event 42
traz stats                  # event counts by tool
```

### Search

```bash
traz search "JWT token refresh"
traz search "auth middleware" --tool claude-code --tag security
traz search "cache" --since 1w
```

Search matches words in titles, summaries, tools, types and file names.

To also find events by meaning, enable the local embedding model once:

```bash
traz init --with-embeddings
```

A search for "database connection limits" can then find an event titled "pgbouncer configured". Events recorded before you enabled it need their vectors generated:

```bash
traz backfill-embeddings
```

### Record something yourself

```bash
traz log "Chose Redis over Memcached because we need persistence"
traz log "Login loop fixed" --type bug_fix --diff   # attaches your uncommitted diff
```

`traz add` takes every field (`--tool`, `--event-type`, `--title`, `--summary`, `--files`, `--tags`, `--session`, `--metadata`, `--diff`) for scripts.

`traz capture` records the latest git commit. The git hooks from `traz init --hook` run it for you after every commit.

### Context for an AI chat

```bash
traz context                      # a markdown summary of recent work
traz context --query "auth"       # only what relates to a task
traz context --dense              # shorter output for an AI to read
```

### Clean up

```bash
traz delete 42      # delete event 42
traz undo           # delete the latest event
traz rewind 40      # delete every event after event 40
traz compress --days 14 --summary "Auth rewrite, Jan to Mar"   # fold old events into one summary
```

These delete events for good. Run `traz export > traz-backup.json` first if you might want them back; `traz import < traz-backup.json` reads them in again.

### Other commands

| Command | What it does |
|---|---|
| `traz status` | Current database and event count |
| `traz doctor` | Checks your installation and says what to fix |
| `traz setup <tool>` | Prints how to connect `claude`, `codex`, `agy`, `cursor`, `gemini`, `opencode` or `git` |
| `traz mcp` | The MCP server your AI tools start |
| `traz serve` | A local REST API on port 4000 |
| `traz tui` | The terminal UI |

---

## The terminal UI

```bash
traz tui
```

| Key | Action |
|---|---|
| `j` / `k` or arrow keys | Move through the timeline |
| `Enter` | Open the selected event |
| `d` | Show the selected event's diff |
| `/` | Filter the timeline by text |
| `u` | Delete the selected event (asks first) |
| `r` | Rewind to the selected event (asks first) |
| `c` | Compress old events (asks first) |
| `s` or `,` | Settings |
| `q` or `Esc` | Back, or quit |

---

## Cuby

traz comes with Cuby, a small terminal pet that reacts to your timeline.

```bash
traz cuby status                       # Cuby's mood and memory
traz cuby ask "memory leak"            # Cuby searches the timeline for you
traz cuby feed "Fixed login bug"       # records a note, and Cuby is happy about it
traz cuby talk                         # a line from Cuby
traz cuby pet | sing | dance | play    # just for fun
```
