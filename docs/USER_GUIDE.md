# Traz User Guide

Welcome to the `traz` user guide! This manual covers everything you need to know to use `traz` effectively on the command line, from basic usage to advanced configurations.

---

## Core Concepts

`traz` acts as a local timeline for your development workflow. It stores **Events**, which represent individual actions, bug fixes, or thoughts.

Every event contains:
- **`tool`**: Which tool created it (e.g., `claude-code`, `cursor`, `aider`, `traz-cli`)
- **`type`**: The category of the event (e.g., `commit`, `bug_fix`, `refactor`, `decision`)
- **`title`**: A short summary of what happened.
- **`summary`**: (Optional) Extended context or reasoning.
- **`files`**: (Optional) A list of files that were modified.
- **`diff`**: (Optional) The raw git diff or patch string of the change.
- **`timestamp`**: Exactly when the event occurred.

---

## What Gets Recorded

After `traz init`, these are recorded without you doing anything:

| Source | Recorded as | What it holds |
|---|---|---|
| A commit (`git commit`) | `commit` by `git` | The commit message, author, branch, changed files and diff, at the commit's time |
| A merge, or a `git pull` that merges | One `commit` per new commit | The same, for every commit it brought in, recorded in the background so the pull is not held up: PRs merged on GitHub appear after your next pull. A commit already recorded is skipped |
| A Claude Code turn that edits files | `task` by `claude-code` | Your prompt as the title, Claude's final reply as the summary, the edited files and their diff. Turns that only answer questions are not recorded |
| An agent calling `traz_add` | What the agent chose | The title, summary and files it passed (the project rules ask for all three) |
| Branch switches and pushes | `branch_switch`, `pre_push` | Where you switched from and to; what was pushed |

The git hooks never stop git, and keep your own hooks' results: if traz fails, the error goes to `.git/traz-hooks.log` and `traz doctor` shows the last one. Recording a commit takes a fraction of a second; a pull's commits are recorded in the background.

Some changes run no hook that sees the new commits: `git pull --rebase` (or `pull.rebase = true`), the first pull into an empty clone, and `git clone` itself. PRs that GitHub rebases or squashes get new commit hashes, so they are recorded as new commits. If git is set to use a shared hooks folder (`core.hooksPath`, as with husky), traz does not install its hooks there; it tells you what to add instead.

To record commits the hooks did not see (say, everything merged this week), run:

```bash
traz capture --range main~30..main   # commits already recorded are skipped
traz capture --commit a1b2c3d        # one commit
```

---

## Configuration & Timelines

By default, `traz` stores your global engineering timeline at `~/.local/share/traz/traz.db`.

### Project-Local Timelines
You can have isolated `traz` timelines for specific projects! If `traz` detects a `.traz/traz.db` file in your current working directory (or any parent directory), it will automatically use that localized database instead of your global one.

### Environment Variables
You can override default behaviors using environment variables:
- `TRAZ_DB=/path/to/custom/traz.db`: Explicitly sets the database path.
- `TRAZ_PORT=7474`: Overrides the default port (`4000`) used by the MCP and API server.
- `TRAZ_CLIENT_NAME=claude`: Sets the name `traz mcp` records as the author of every event it writes, instead of the name the MCP client reports. `traz_rollback` and `traz_rollup` require a client name: set this for clients that send none. See [Event ownership](MCP_INTEGRATION.md#event-ownership).

### The `config.toml` File
When `traz` creates a database, it also creates a `config.toml` next to it (e.g., `~/.local/share/traz/config.toml`). 
```toml
api_port = 4000
embeddings_enabled = true
backup_keep = 5   # automatic backups to keep; 0 turns them off
```

---

## The Command Line Interface (CLI)

### Viewing Recent Activity
To see what happened recently across all your tools:
```bash
traz recent
```
*Optional Flags:*
- `--tool <TOOL_NAME>`: Filter events by a specific tool (e.g., `traz recent --tool cursor`).
- `--type <EVENT_TYPE>`: Filter by event type (e.g., `traz recent --type bug_fix`).
- `--limit <NUMBER>`: Show more or fewer events (default is 10).

### Searching Your History
To find that specific JWT bug you fixed three months ago:
```bash
traz search "JWT token refresh"
```
You can combine search with filters:
```bash
traz search "auth middleware" --tool claude-code --tag security
```

### Semantic Search (Vector Embeddings)
`traz` uses local ONNX embedding models (`all-MiniLM-L6-v2`) to perform semantic searches. If you search for "database connection limits", it will find events labeled "pg_bouncer configured" even if the keywords don't match!

**Note:** If you import an old database, you may need to generate vectors for past events:
```bash
traz backfill-embeddings
```

### Logging Context Manually
While AI tools log events automatically via the MCP integration, you can also leave breadcrumbs for your future self (or your AI):
```bash
traz log "Use Redis for the cache" \
  --summary "Memcached loses data on restart; we need persistence for sessions." \
  --files src/cache.rs,config/redis.toml
```
`--diff` attaches your uncommitted changes (and, without `--files`, lists the changed files).

### Rewinding a Branch
To throw away everything recorded after an event on the branch you are on:
```bash
traz rewind 42
```
This deletes every later event on the current git branch, from every tool and agent, checkpoints included. Event `#42` is kept, and so is everything on other branches. Event `#42` must be on the current branch; otherwise nothing is deleted. Outside a git repository, only events recorded outside git are affected. If git cannot tell which branch is checked out, the rewind refuses and deletes nothing.

To delete later events on **every** branch (the behaviour before 0.1.1), say so explicitly:
```bash
traz rewind 42 --all-branches
```

A backup is taken before the rewind deletes anything, so it can be undone with `traz restore` (see [Backups and Restoring](#backups-and-restoring)). To undo only one tool's work since its own checkpoint, use `traz rollback` instead (see [Rollbacks](MCP_INTEGRATION.md#rollbacks)).

### Compressing Old History
To keep the timeline short, replace old events with one summary ("epoch") event:
```bash
traz compress --days 30 --summary "Auth rewrite: moved sessions to Redis, fixed token refresh"
```
This removes every event older than 30 days (default 14), **on every branch and from every tool**, except earlier epochs. The epoch's summary is your text followed by a list of the events it replaced (UTC date, type, title, tool and branch; very long lists end with "… and N more"), so their gist stays searchable. `--summary` must not be empty and is limited to 5000 bytes, which leaves room for that list. A backup is taken first. `traz restore` of that backup brings the full events back, but note that a restore replaces the whole database, so anything recorded after the compress is then only in the backup the restore itself takes first.

### Backups and Restoring
traz backs up the database automatically before anything deletes events: `traz rollback`, `rewind`, `compress`, `delete` and `undo`; the MCP tools `traz_rollback`, `traz_rollup`, `traz_delete` and `traz_compress`; the REST `DELETE /events/:id`; the TUI's undo, rewind and compress; and `traz restore` itself. An operation that deletes nothing takes no backup. If the backup cannot be written (for example, the disk is full), the operation is refused and nothing is deleted.

Backups are complete copies of the database, including embeddings, written to a `backups` folder next to it: `.traz/backups/` in a project (already ignored by git, like the rest of `.traz/`), or `backups/` beside the global database. traz keeps the newest 5 automatic backups. Change this with `backup_keep` in `config.toml`, where `0` turns automatic backups off.

```bash
traz backup            # take a manual backup now (never removed automatically)
traz backup --list     # list backups, newest first, with what triggered each one
traz restore auto-20261220T101530123Z-rollback.db   # a name from the list, or a path
```

`traz restore` shows how many events the backup holds and how many it will replace, then asks for confirmation (`--yes` skips the question; without a terminal, `--yes` is required). The current memory is backed up first, so a restore can itself be undone: the command prints the name to restore. The backup you restore from is never removed by that restore, and a restore that fails changes nothing and removes no backup. Old backups are only cleaned up after an operation succeeds. A restore replaces all memory on every branch, and it is safe while other traz processes, such as `traz mcp`, have the database open: they see the restored memory straight away. Backups written by older traz versions can be restored; the columns they lack are left empty. You can also restore another traz database file, but it should not be in use while you do: copy it from a project where no traz process is running. Backing up and restoring hold the database's write lock while they copy, so on a very large database other traz processes may briefly wait or report it busy.

`traz doctor` shows the backup folder, how many backups there are, and the latest one.

### Context Summaries
To quickly generate a markdown summary of the project state to paste into ChatGPT or Claude:
```bash
traz context
```

---

## The Interactive TUI

For a rich, visual timeline experience, use the Terminal UI:
```bash
traz tui
```

### Reading the Timeline
Events are grouped under day headings ("Today", "Yesterday", "Mon, Dec 14") with how many events each day has. Each row shows:

```
 Today  3 events
▍#142 ├● fix        Fix token refresh race     claude-code  main      4m ago
 #141 ├● feat       Add SSO login page         cursor       feat/sso  14:05
 #140 └◆ checkpoint Before auth rewrite        claude-code  main      11:30
```

- **`#142`**: the event ID, the one `traz show`, `traz diff` and `traz rewind` take.
- **The node**: `●` an event, `◆` a checkpoint, `■` a compressed summary. Its colour is the agent that wrote it; each agent keeps its colour, and events you wrote yourself (`cli`, `git`) are plain.
- **The type**, shortened: `fix`, `feat`, `refactor`, `decision`, `test` and so on. `revert` and `build fail` are red; `checkpoint` and `summary` are yellow.
- **The title, the agent, the branch and the time**: minutes ago within the last hour, otherwise the time of day. Narrow terminals drop the branch, then the agent, then the type, so the title always has room.

The newest 100 events are loaded first; the header says how many of the total are loaded, and moving past the last one loads the next 100. **New events appear while traz is open**: events agents, hooks or the CLI record show up within a couple of seconds, their IDs highlighted green for a few seconds and the header noting "+N new". The selected event stays selected.

### Navigation
- **`?`**: Show every key. Press `?` or `Esc` to close it.
- **`k` / `Up Arrow`**: Move up the timeline.
- **`j` / `Down Arrow`**: Move down the timeline.
- **`g` / `G`** (or `Home` / `End`): Jump to the newest or the last loaded event.
- **`PgUp` / `PgDn`**: Move ten events at a time.
- **`q` / `Esc`**: Quit the TUI.

### Actions
- **`Enter`**: Open the Detail View to see the full reasoning, summary, and affected files for an event.
- **`d`**: View the full source code `diff` (if the AI tool attached one).
- **`/`**: Search by meaning and keywords. Results update as you type; `Enter` keeps them and `Esc` clears the search.
- **`s`** (or `,`): Settings: theme, the timeline line and event IDs.
- **`c`**: Compress old events into one summary event. The dialog says how many events from which dates will be replaced, on every branch. **`←`/`→`** change the age (1, 3, 7, 14, 30, 60, 90, 180 or 365 days; 14 to start) and **`e`** lets you write your own summary (up to 500 characters), which goes above the generated list of the compressed events; without one, the list alone is the summary. While you type, every key is text: press **`Esc`** to finish (Enter and pasted line breaks become spaces, so a pasted "yes" cannot confirm the dialog). Confirming compresses exactly the events the dialog showed. If that changes while it is open, nothing is compressed and the dialog shows the new count to confirm again. A backup is taken first.
- **`u`**: Delete the selected event, after confirming. A backup is taken first (see [Backups and Restoring](#backups-and-restoring)).
- **`r`**: Rewind the current git branch to the selected event, after confirming. The dialog names the branch and how many later events it will delete, and confirming deletes exactly those events. If anything on the branch changes while the dialog is open (for example an AI tool records a new event), nothing is deleted and the dialog shows the updated list to confirm again. Other branches are kept. The selected event must be on the current branch, and the rewind is refused if git cannot tell which branch that is. The TUI has no all-branches rewind; use `traz rewind <id> --all-branches`.

---

## Meet Cuby! (The Context Pet)

`traz` isn't just a database—it comes with a built-in virtual context pet named **Cuby**! Because context management shouldn't be boring, you can interact with Cuby directly from the terminal. Cuby will change moods based on your interactions and can even recall your development history.

To interact with Cuby, use the `traz cuby` subcommand:

### Checking Status
```bash
traz cuby status
```
*Checks Cuby's current mood and memory status. If you haven't fed Cuby context recently, he might be asleep or dizzy!*

### Asking for Help
```bash
traz cuby ask "memory leak"
```
*Cuby will search his internal semantic memory bank for the query you provide and respond with the context.*

### Feeding Context
```bash
traz cuby feed "Fixed login database bug"
```
*Manually feed Cuby a memory. He gets very happy when you feed him context, and it is permanently stored in the `traz` database!*

### Fun Commands
Take a break from coding and play with your pet:
- **`traz cuby pet`**: Give Cuby a head pat.
- **`traz cuby sing`**: Let Cuby sing you a developer song.
- **`traz cuby dance`**: Watch Cuby perform a cute terminal dance!
- **`traz cuby play`**: Open the interactive Tamagotchi pet game.
