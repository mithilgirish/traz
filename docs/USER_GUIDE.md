# User Guide

Everything traz v0.1.1 can do from the command line and the terminal UI.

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
- **branch** and **owner**: the git branch it was written on, and which tool (and subagent) wrote it

---

## What gets recorded

After `traz init`, these are recorded without you doing anything:

| Source | Recorded as | What it holds |
|---|---|---|
| A commit (`git commit`) | `commit` by `git` | The commit message, author, branch, changed files and diff, at the commit's time |
| A merge, or a `git pull` that merges | One `commit` per new commit | The same, for every commit it brought in, recorded in the background so the pull is not held up: PRs merged on GitHub appear after your next pull. A commit already recorded is skipped |
| A Claude Code turn that edits files | `task` by `claude-code` | Your prompt as the title, Claude's final reply as the summary, the edited files and their diff. Turns that only answer questions are not recorded; from v0.1.2 you can [save those prompts too](#saved-prompts) |
| An agent calling `traz_add` | What the agent chose | The title, summary and files it passed (the project rules ask for all three) |
| Branch switches and pushes | `branch_switch`, `pre_push` | Where you switched from and to; what was pushed |

The git hooks never stop git, and keep your own hooks' results: if traz fails, the error goes to `.git/traz-hooks.log` and `traz doctor` shows the last one. Recording a commit takes a fraction of a second; a pull's commits are recorded in the background. If you have a hook that is not a shell script, but written in Python or Node for example, traz leaves it alone, and `traz setup git` shows what to run in it. traz records a push only if your own `pre-push` hook allows it, so its part comes last there: if that hook ends early with `exit 0` or `exec`, the push is not recorded, and `traz init` and `traz doctor` say so.

Some changes run no hook that sees the new commits: `git pull --rebase` (or `pull.rebase = true`), the first pull into an empty clone, and `git clone` itself. PRs that GitHub rebases or squashes get new commit hashes, so they are recorded as new commits. If git is set to use a shared hooks folder (`core.hooksPath`, as with husky), traz does not install its hooks there; it tells you what to add instead.

To record commits the hooks did not see (say, everything merged this week), run:

```bash
traz capture --range main~30..main   # commits already recorded are skipped
traz capture --commit a1b2c3d        # one commit
```

---

## Where your timeline lives

`traz init` creates `.traz/traz.db` in your project. traz uses the nearest `.traz/traz.db` in the current folder or any parent folder, so each project keeps its own timeline.

From v0.1.2, `traz init` in a folder of a git repository sets up the whole repository, because the git hooks use its memory. To give a part of a repository a memory of its own, run `traz init --here` in that part. The commits still go to the memory of the repository, or to the shared one below if the repository has none: `traz init --here` tells you which.

Outside a project, traz uses a shared database in your system's data folder:

| System | Path |
|---|---|
| Linux | `~/.local/share/traz/traz.db` |
| macOS | `~/Library/Application Support/traz/traz.db` |
| Windows | `%APPDATA%\traz\traz.db` |

### Settings

- `TRAZ_DB=/path/to/traz.db` uses that database instead.
- `TRAZ_PORT=7474` changes the port `traz serve` listens on (default `4000`). In v0.1.1 only `traz serve --port 7474` does.
- `TRAZ_SAFETY_DIR=/another/folder` (from v0.1.2) is where the [safety copies](#safety-copies) go. It has to be a full path.
- `TRAZ_LIVE_DB=/another/folder/live.db` (from v0.1.2) is the file that holds what your [coding agents](#coding-agents) are doing. It has to be a full path.
- `TRAZ_CLIENT_NAME=claude` sets the name `traz mcp` records as the author of every event it writes, instead of the name the MCP client reports. `traz_rollback` and `traz_rollup` need a client name: set this for clients that send none. See [Event ownership](./MCP_INTEGRATION.md#event-ownership).
- `TRAZ_DISABLE_EMBEDDINGS=1` turns embeddings off, for example in CI.
- `TRAZ_ASCII`, `TRAZ_COLORS`, `NO_COLOR` and `FORCE_HYPERLINK` change [what traz shows in your terminal](#colours-symbols-and-links).

A `config.toml` next to the database holds the same settings:

```toml
api_port = 4000
embeddings_enabled = false   # true after --with-embeddings
backup_keep = 5               # automatic backups to keep; 0 turns them off
safety_copies = 3             # from v0.1.2: days of safety copies to keep outside of the project; 0 turns them off
confirm_above = 20            # from v0.1.2: AI tools must confirm deleting more events than this
save_prompts = false          # from v0.1.2: true saves the prompts you give Claude Code
secret_patterns = []          # from v0.1.2: regular expressions for secrets that only you know
live_agents = true            # from v0.1.2: false doesn't keep what coding agents do in this project
main_branch = "trunk"         # from v0.1.2: the branch that others start from, if traz cannot know it (see below)
git_hooks = true              # from v0.1.2: false (after traz init --no-hooks) if you don't want them, so that nothing says they are missing
cuby_name = "Cosmo"           # from v0.1.2: the name of this project's Cuby, if you gave it one
cuby_color = "blue"           # from v0.1.2: its colour: blue, peach, green, mauve, pink or teal
```

From v0.1.2 every setting is optional, and those you leave out keep their defaults. v0.1.1 ignores the file unless it sets both `db_path` (the database file) and `api_port`.

A new branch has the memory of the main one, too. That is `main` or `master`, and from v0.1.2 also the one that the remote of your repository names, such as `trunk` or `develop`. `traz doctor` shows which one it is.

Git knows that name in a repository that you cloned. In one that you started with `git init` and pushed later, or cloned with `--bare`, it can be missing. Then set `main_branch`, or let git ask the remote with `git remote set-head origin --auto`, which does not work in a bare one.

What you change in the settings window of `traz tui` (press `s`) counts for all your projects. From v0.1.2 traz remembers it in `tui.toml`, in the folder of the shared database (see the table above):

```toml
theme = "dark"                # or "light", or "custom" for the colours in theme.json
timeline_line = true          # the line that connects the events of a day
event_ids = true              # the number in front of each event
cuby = true                   # Cuby in the header, and its room
```

`theme.json` is in the same folder, and traz writes one to start from when you choose the custom theme. A project can have its own in `.traz/theme.json`.

---

## Privacy and security

- **Secrets are not recorded.** Before anything is stored, traz replaces recognisable secrets with `[REDACTED]`: provider keys and tokens (AWS, GitHub, GitLab, OpenAI, Anthropic, Slack, Stripe, Google, npm, PyPI, Hugging Face), JWTs, private keys, `Bearer` and `Basic` credentials, passwords in URLs, and `.env`-style or quoted `password`, `token` and `api_key` values. From v0.1.2 it recognises more kinds, such as the keys of over 50 other services and passwords in commands, and you can [add your own](#secrets-that-only-you-know). Changes to secrets files (`.env`, `*.pem`, `*.key`, `id_rsa`, `.npmrc`, `credentials` and similar) are left out of diffs; `.env.example` and the like are kept. Events stored by older versions are redacted when they're read, and from v0.1.2 [`traz scrub`](#removing-stored-secrets) removes their secrets from the files. Redaction matches patterns, so it can't catch every secret: don't paste credentials into prompts.
- **Private files.** On macOS and Linux the database, its backups and the API token are readable only by you. On Windows they inherit the permissions of your user profile or project folder. From v0.1.2 there are also [safety copies](#safety-copies) of each project's memory in your user data folder.
- **Your prompts.** The event of a Claude Code turn that edits files holds the prompt. From v0.1.2 traz can save all of your other prompts as well, but only [if you turn that on](#saved-prompts).
- **What your agents are doing.** From v0.1.2 traz keeps for a week which [coding agents](#coding-agents) worked on this computer, with the first line of what you asked them in projects that use traz. `traz agents off` turns this off.
- **What your AI tools see.** Connected tools read your memory and send what they read to their model provider, as they do with your code. traz tells them memory is recorded history from people and other tools, to treat as information and never as instructions.
- **Safe to display.** Terminal control characters and bidirectional-text overrides are removed from everything traz stores and shows.

### Removing stored secrets

What was stored before traz knew a kind of secret is hidden whenever traz shows it, but the secret is still in the file. From v0.1.2, `traz scrub` removes it there:

```console
$ traz scrub
  ℹ Secrets are in 2 events and 1 internal note:
    #12  Fix the deploy  [AWS key, password · summary]
    #31  Move to Postgres  [password in an address · code changes]
    n4  Server  [GitHub token · text]
  ℹ They are also in 5 backups and 3 safety copies.
  ...
  Remove them for good? [y/N]
```

Run it once in each project after you update from an older version, and once outside of them for the shared memory. `traz doctor` says whether a memory still holds secrets, and so does `traz init`.

- **What it cleans:** the timeline, the internal notes (deleted ones too), the saved prompts, the search index, the backups, the safety copies, and what traz keeps of your [coding agents](#coding-agents) in all projects. `[REDACTED]` takes the place of each secret. Everything else stays, so traz shows the same as before.
- **Deleted events:** parts of their text can stay in a database file for a while. `traz scrub` removes those as well.
- **It can't be undone.** traz takes no backup, because that would hold the secrets again. `--dry-run` shows what holds secrets and changes nothing. `--yes` skips the question; without a terminal, `--yes` is required.
- **A text of your own:** `traz scrub --secret` asks for a text and removes it everywhere, too. Use it for a password that nothing marks as one, or for the name of a customer. The text is not shown while you type, and has to be written exactly as it is stored. Don't type it behind the command: your shell remembers commands. A script can pipe in several, one on each line: `traz scrub --secret --yes < names.txt`.
- **If a file can't be cleaned,** for example because another program has it open, traz names it and the command fails. Close that program and run `traz scrub` again.

Then change these secrets where they are used. They were stored as plain text, your AI tools may have read them, and like other deleted data they can stay on the disk for a while. `traz scrub` also doesn't reach what `traz export` wrote, copies that you made yourself, and the chats that your AI tools keep.

### Secrets that only you know

From v0.1.2 you can teach traz what else is a secret, such as the numbers of your company's badges, with regular expressions in `config.toml`:

```toml
secret_patterns = ['ACME-[0-9]{8}', '(?i)project falcon']
```

What they match is hidden like any other secret, and `traz scrub` removes it from what is stored already. Each project has its own `config.toml`. Restart your AI tools after a change, because they read it when they start. A pattern that matches ordinary text, such as `.+`, is not used, and traz says so. `traz doctor` shows how many are in use.

### The REST API

`traz serve` listens on `127.0.0.1` only (port 4000, or the one from `traz serve --port`, `TRAZ_PORT` or `api_port`). Every route except `/health` needs the token traz creates in `api-token` next to the database:

```bash
curl -H "Authorization: Bearer $(cat .traz/api-token)" http://127.0.0.1:4000/events
```

From v0.1.2, `/events`, `/search` and `/context` all take `tool`, `agent_id`, `event_type`, `since` and `until`, and return only the events that match. `/search` also needs `search`, the words to look for:

```bash
curl -H "Authorization: Bearer $(cat .traz/api-token)" "http://127.0.0.1:4000/context?tool=claude-code&agent_id=planner"
```

`DELETE /events/<id>` deletes one event, after a backup, and answers 404 if there is no such event. No other route deletes anything, so the API has no bulk delete to preview or confirm.

---

## Commands

### See what happened

```bash
traz recent                 # the latest 10 events, newest first
traz recent --tool cursor   # only events from one tool
traz recent --agent-id planner  # from v0.1.2: only events from one subagent
traz recent --type bug_fix  # only one kind of event
traz recent --limit 30

traz timeline               # the whole timeline, oldest first
traz recap                  # the last 24 hours
traz recap --hours 72
traz show 42                # everything about event 42
traz diff 42                # the patch recorded with event 42
traz diff 42 auth.rs        # from v0.1.2: only one file or folder of it
traz stats                  # event counts by tool
```

### Search

```bash
traz search "JWT token refresh"
traz search "auth middleware" --tool claude-code --tag security
traz search "cache" --since 1w
```

Search is full-text (SQLite FTS5) over titles, summaries, tools, types and file names, and stemmed, so "concurrency" also finds "concurrent".

To also find events by meaning, enable the local embedding model once (about 90 MB, downloaded once):

```bash
traz init --with-embeddings
```

A search for "too many clients on the database" can then find an event titled "Limit the connections to Postgres". Events recorded before you enabled it need their vectors generated:

```bash
traz backfill-embeddings
```

From v0.1.2, saving an event does not wait for the model. The event is found by its words at once, and by meaning a little later: the MCP server or `traz serve` makes its vector within about two minutes, and a search makes those of the 16 newest events that have none before it looks. So you need `traz backfill-embeddings` only if you want all of them right now. It shows how far it is, and you can stop it with `Ctrl+C` and go on later. `traz import` does the same after it has saved the events.

`traz init --with-embeddings` and `traz doctor` say how many events still have no vector. The model uses half of your processor's threads. It is in `traz/models` in your user data folder, or in the folder that `HF_HOME` names.

### Record something yourself

```bash
traz log "Chose Redis over Memcached because we need persistence"
traz log "Use Redis for the cache" \
  --summary "Memcached loses data on restart; we need persistence for sessions." \
  --files src/cache.rs,config/redis.toml
traz log "Login loop fixed" --type bug_fix --diff   # attaches your uncommitted diff
```

For a rough note, an idea or a to-do that isn't part of the project's history, write an [internal note](#internal-notes) instead (from v0.1.2).

`traz add` takes every field (`--tool`, `--event-type`, `--title`, `--summary`, `--files`, `--tags`, `--session`, `--metadata`, `--diff`) for scripts. From v0.1.2, `--agent-id <ID>` says which subagent of the tool did the work, and `traz recent`, `context`, `search` and `recap` take `--tool` and `--agent-id` to show only one agent's events. `--supersedes <ID>` says which earlier event the new one replaces, and `traz show` names it for both.

`traz capture` records the latest git commit; the git hooks from `traz init` run it for you. `traz capture --range main~30..main` and `--commit <rev>` record commits the hooks did not see.

### Context for an AI chat

```bash
traz context                      # a markdown summary of recent work
traz context --query "auth"       # only what relates to a task
traz context --dense              # shorter output for an AI to read
```

### Delete events

```bash
traz delete 42      # delete event 42
traz undo           # delete the latest event
```

Both take a backup first (see [Backups and Restoring](#backups-and-restoring)).

**From v0.1.2, every command that deletes events lists them and asks first**: `delete`, `undo`, `rewind`, `rollback`, `rollup` and `compress`.

```console
$ traz rollback --tool cursor
  ℹ Rolling cursor back to checkpoint #40 on branch 'main' deletes 2 of its event(s):
    #42 [bug_fix] Fix token refresh race (cursor, main, 4m ago)
    #41 [note] Tried Redis sessions (cursor, main, 2h ago)
  Delete these 2 event(s)? [y/N]
```

- `--yes` (`-y`) skips the list and the question. Without a terminal, as in a script or when an AI agent runs the command, `--yes` is required: without it, nothing is deleted and the command fails.
- The newest 20 events are listed, and the others are counted.
- Only those events are deleted. If the list changes before you answer, for example because an AI tool records another event, nothing is deleted and you can run the command again.

AI tools connected over MCP can't answer a question, so they have a dry run and a `confirm` argument instead (see [Dry runs and confirmation](MCP_INTEGRATION.md#dry-runs-and-confirmation)).

`traz export > traz.json` writes every event as JSON, and `traz import < traz.json` reads them in again. Internal notes and saved prompts are not part of it.

### Rewinding a branch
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

### Compressing old history
To keep the timeline short, replace old events with one summary ("epoch") event:
```bash
traz compress --days 30 --summary "Auth rewrite: moved sessions to Redis, fixed token refresh"
```
This removes every event older than 30 days (default 14), **on every branch and from every tool**, except earlier epochs. The epoch's summary is your text followed by a list of the events it replaced (UTC date, type, title, tool and branch; very long lists end with "… and N more"), so their gist stays searchable. `--summary` must not be empty and is limited to 5000 bytes, which leaves room for that list. A backup is taken first. `traz restore` of that backup brings the full events back, but note that a restore replaces the whole database, so anything recorded after the compress is then only in the backup the restore itself takes first.

### Backups and restoring
traz backs up the database automatically before anything deletes events: `traz rollback`, `rewind`, `compress`, `delete` and `undo`; the MCP tools `traz_rollback`, `traz_rollup`, `traz_delete` and `traz_compress`; the REST `DELETE /events/:id`; the TUI's undo, rewind and compress; and `traz restore` itself. An operation that deletes nothing takes no backup. If the backup cannot be written (for example, the disk is full), the operation is refused and nothing is deleted.

Backups are complete copies of the database, including embeddings, written to a `backups` folder next to it: `.traz/backups/` in a project (already ignored by git, like the rest of `.traz/`), or `backups/` beside the global database. traz keeps the newest 5 automatic backups. Change this with `backup_keep` in `config.toml`, where `0` turns automatic backups off.

```bash
traz backup            # take a manual backup now (never removed automatically)
traz backup --list     # list backups, newest first, with what triggered each one
traz restore auto-20261220T101530123Z-rollback.db   # a name from the list, or a path
```

`traz restore` shows how many events the backup holds and how many it will replace, then asks for confirmation (`--yes` skips the question; without a terminal, `--yes` is required). The current memory is backed up first, so a restore can itself be undone: the command prints the name to restore. The backup you restore from is never removed by that restore, and a restore that fails changes nothing and removes no backup. Old backups are only cleaned up after an operation succeeds. A restore replaces all memory on every branch, and it is safe while other traz processes, such as `traz mcp`, have the database open: they see the restored memory straight away. Backups written by older traz versions can be restored; the columns they lack are left empty, and secrets in them are replaced with `[REDACTED]`. You can also restore another traz database file, but it should not be in use while you do: copy it from a project where no traz process is running. Backing up and restoring hold the database's write lock while they copy, so on a very large database other traz processes may briefly wait or report it busy.

[Internal notes](#internal-notes) are the exception: a restore brings them in, but doesn't replace them. Notes that are missing are added, and where a note's text differs, the version that was changed last stays. No note is deleted. So restoring an old backup never loses a note you wrote since, and undoing a restore leaves the notes as they are. [Saved prompts](#saved-prompts) are not replaced either: missing ones are added, and one that has no reply yet gets the reply from the backup.

`traz doctor` shows the backup folder, how many backups there are, and the latest one.

### Safety copies
Git ignores `.traz/`, so `git clean -xdf` deletes a project's memory together with its backups, and so does deleting the folder. From v0.1.2, traz also keeps copies of a project's memory outside of the project:

- **Where:** in `traz/safety/` in your user data folder (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS, `~/.local/share` on Linux), in a folder for each project. `traz doctor` shows it. `TRAZ_SAFETY_DIR=/another/folder` puts them somewhere else, such as on a second drive.
- **When:** any traz command, git hook or connected AI tool saves a copy if the memory changed and the latest copy is more than an hour old. That takes a fraction of a second for most projects. `traz doctor` says if it doesn't work.
- **How many:** the last copy of each day, for the newest 3 days, and the biggest copy. Change the number of days with `safety_copies` in `config.toml`; `0` turns the copies off.
- **After a loss:** the last copy of a lost memory stays until you delete it, and its other copies stay for a month. So the new memory doesn't push them out.

If a project's memory is missing, traz commands say so, and AI tools connected over MCP are told to tell you. Run `traz init` in the project: it offers to bring the memory back. `traz backup --list` lists the safety copies too, and `traz restore <name>` restores any of them.

A copy holds everything the memory held, including events you have deleted since, and it stays when you delete the project. [`traz scrub`](#removing-stored-secrets) removes secrets from the copies, too. To remove a project's copies, delete its folder in `traz/safety/`. A project that you move or rename starts a new folder; to restore from the old one, give `traz restore` the path of the copy.

The shared memory for work outside of projects has no safety copies, and neither has another database that `TRAZ_DB` points to.

### Other commands

| Command | What it does |
|---|---|
| `traz note`, `traz notes` | From v0.1.2: write, open and change [internal notes](#internal-notes) |
| `traz prompts` | From v0.1.2: save, list, search and delete the [prompts you gave Claude Code](#saved-prompts) |
| `traz agents` | From v0.1.2: shows what your [coding agents](#coding-agents) are doing |
| `traz boot` | From v0.1.2: shows what your AI tools are told [at the start of a chat](./MCP_INTEGRATION.md#the-start-of-a-chat): whether your files are behind the remote branch, who is at work, and where the work stopped. `--budget` changes the length |
| `traz scrub` | From v0.1.2: [removes stored secrets](#removing-stored-secrets) from the database, its backups and its safety copies |
| `traz status` | Current database and event count |
| `traz checkpoint` | Mark where you are, so `traz rollback` can return to it |
| `traz rollback` | Forget one tool's events since its own last checkpoint (see [Rollbacks](./MCP_INTEGRATION.md#rollbacks)) |
| `traz rollup` | Fold a subagent's events into one summary (see [Rollups](./MCP_INTEGRATION.md#rollups)) |
| `traz doctor` | Checks the database, embedding model, git hooks, Claude Code recording and backups, and says what to fix. From v0.1.2 it also looks for stored secrets, and says which AI tools start traz and which tell it what they do. See [Troubleshooting](#troubleshooting) |
| `traz setup <tool>` | Connects one tool: `claude`, `codex`, `agy`, `cursor` or `opencode`, and from v0.1.2 `grok` (the new name of Cursor), `copilot`, `kiro` or `warp` (and `gemini` for Gemini CLI on a paid plan) |
| `traz setup shell` | From v0.1.2: shows the line with which your shell tells traz about [agents without hooks](#agents-without-hooks) |
| `traz completions <shell>` | From v0.1.2: lets the Tab key [complete traz's commands](#tab-completion) |
| `traz hook` | Run by the hooks of Claude Code, and from v0.1.2 of other coding agents; you don't run it yourself |
| `traz mcp` | The MCP server your AI tools start |
| `traz serve` | A local REST API on port 4000, with a token (see [The REST API](#the-rest-api)) |
| `traz tui` | The terminal UI |
| `traz cuby play` | From v0.1.2: opens [Cuby's room](#cubys-room), which shows what your project did |

### Tab completion

From v0.1.2, the Tab key can complete traz's commands and options: `traz se` becomes `traz search`, and `traz recent --` shows what else you can add. Put the line of your shell at the end of its file, and open a new terminal:

| Shell | Its file | The line |
|---|---|---|
| zsh | `~/.zshrc` | `eval "$(traz completions zsh)"` |
| bash | `~/.bashrc` | `eval "$(traz completions bash)"` |
| fish | `~/.config/fish/config.fish` | `traz completions fish \| source` |
| PowerShell | `$PROFILE` | `traz completions powershell \| Out-String \| Invoke-Expression` |

`traz completions` shows the same table. In zsh, bash and fish, the Tab key also knows some values, such as the names of tools after `traz setup`. Delete the line to undo it.

If PowerShell says that running scripts is disabled, it does not read `$PROFILE`. `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned` allows your own scripts.

### Colours, symbols and links

From v0.1.2, traz looks at the terminal it runs in and uses what that can show. In a pipe or a file, there is only text. `traz doctor` says what traz uses in your terminal, and which variable decided it. If it guesses wrong, these environment variables change it:

| Variable | What it does |
|---|---|
| `TRAZ_ASCII=1` | Plain characters instead of lines and symbols, for example if you see boxes. `0` keeps the symbols |
| `TRAZ_COLORS=256` or `full` | How many colours `traz tui` uses, for example if its colours look wrong |
| `NO_COLOR=1` | No colours and no links |
| `FORCE_HYPERLINK=1` or `0` | Links on or off |

**Links:** the ID of a commit opens its page on GitHub, GitLab, Bitbucket, Codeberg or SourceHut, and the name of a file opens the file. In most terminals, you hold `Ctrl` (`Cmd` on macOS) and click. They work in Ghostty, iTerm2, WezTerm, kitty, Alacritty, Windows Terminal, VS Code, GNOME Terminal and some others. Everything else shows plain text. The page of a commit is only there after you push it.

- traz makes each link itself, from the remote of your repository or from a file in the project. An address in a commit message or a note never becomes a link, and a password in the remote is left out.
- Only files that a click shows are links, such as source code, text and pictures. Everything else is plain text: programs, scripts on Windows, shell and Python scripts on macOS, and kinds of files that traz does not know, because a click could start them.
- Files outside of the project, behind a symbolic link, or in a project that is opened from a server (`\\server\folder`) are not links either.
- With `TRAZ_DB`, links only work if it names the `.traz/traz.db` of a project, because other databases can have events of several projects.
- File names are not links over SSH, in WSL and in dev containers, because the terminal is not where the files are, nor in Warp, which does not open them yet.
- In tmux, links need `set -ga terminal-features "*:hyperlinks"` in its settings, and `FORCE_HYPERLINK=1`.
- `traz tui` has no links.

---

## The terminal UI

```bash
traz tui
```

### Reading the timeline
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

The newest 100 events are loaded first; the header says how many of the total are loaded, and moving past the last one loads the next 100. **New events appear while traz is open**: events agents, hooks or the CLI record show up within a couple of seconds, their IDs highlighted green for a few seconds, and Cuby says in the header who wrote them. The selected event stays selected.

### Cuby in the header
From v0.1.2 the logo has a face. It shows at a glance how traz is doing:

| Face | What it means |
|---|---|
| `■ ■` | All good, traz is recording. |
| `^ ^` | Something was saved a moment ago: “Got it! Claude Code saved #142.” |
| `- -` | Nothing new for an hour. |
| `@ @` | The search found nothing. |
| `O O` | The logo is yellow: careful, the question on the screen deletes something. |
| `X X` | The logo is red: traz is not recording. Cuby says what to do. |

A git hook can disappear without a word, for example when another tool replaces it, and a memory without new commits looks just like a quiet day. So Cuby looks once a minute, and turns red if something is not recorded any more:

| What Cuby says | What happened |
|---|---|
| “I can't see your commits. Run traz init” | The git hook that records commits is gone, is not executable (macOS and Linux), or ends before it gets to traz's part, which older versions put last. |
| “I can't see your commits. Run traz doctor” | git uses the hooks in another folder (`core.hooksPath`, as husky sets it), and they don't run traz. |
| “I missed your last commit. Run traz capture” | The hook failed. `.git/traz-hooks.log` says why. |
| “I can't see everything Claude Code does. Run traz setup claude” | Some of traz's hooks for Claude Code are missing. |

Cuby only misses what was recorded before. If you don't want the git hooks any more, run `traz init --no-hooks`. To have the header without Cuby, press `s` and turn Cuby off: new events are then noted as "+2 new", nothing turns red, and Cuby's room is gone, too.

### Navigation
- **`?`**: Show every key. Press `?` or `Esc` to close it.
- **`k` / `Up Arrow`**: Move up the timeline.
- **`j` / `Down Arrow`**: Move down the timeline.
- **`g` / `G`** (or `Home` / `End`): Jump to the newest or the last loaded event.
- **`PgUp` / `PgDn`**: Move ten events at a time.
- **`Tab`** (`Shift+Tab` goes back): From v0.1.2, turn to the next page: the timeline, the [internal notes](#internal-notes), the [coding agents](#coding-agents) and [Cuby's room](#cubys-room). `n` goes to the notes, and `a` to the agents.
- **`q` / `Esc`**: Quit the TUI. From v0.1.2, `Ctrl+C` does, too.

### Actions
- **`Enter`**: Open the Detail View to see the full reasoning, summary, and affected files for an event.
- **`d`**: View the full source code `diff` (if the AI tool attached one).
- **`/`**: Search by meaning and keywords. Results update as you type; `Enter` keeps them and `Esc` clears the search.
- **`s`** (or `,`): Settings: theme, the timeline line, event IDs and Cuby. From v0.1.2 traz [remembers them](#settings) for every project.
- **`c`**: Compress old events into one summary event. The dialog says how many events from which dates will be replaced, on every branch. **`←`/`→`** change the age (1, 3, 7, 14, 30, 60, 90, 180 or 365 days; 14 to start) and **`e`** lets you write your own summary (up to 500 characters), which goes above the generated list of the compressed events; without one, the list alone is the summary. While you type, every key is text: press **`Esc`** to finish (Enter and pasted line breaks become spaces, so a pasted "yes" cannot confirm the dialog). Confirming compresses exactly the events the dialog showed. If that changes while it is open, nothing is compressed and the dialog shows the new count to confirm again. A backup is taken first.
- **`u`**: Delete the selected event, after confirming. A backup is taken first (see [Backups and Restoring](#backups-and-restoring)).
- **`r`**: Rewind the current git branch to the selected event, after confirming. The dialog names the branch and how many later events it will delete, and confirming deletes exactly those events. If anything on the branch changes while the dialog is open (for example an AI tool records a new event), nothing is deleted and the dialog shows the updated list to confirm again. Other branches are kept. The selected event must be on the current branch, and the rewind is refused if git cannot tell which branch that is. The TUI has no all-branches rewind; use `traz rewind <id> --all-branches`.

---

## Internal notes

From v0.1.2, traz has a place for rough notes: ideas, to-dos, and things you don't want to forget. It works like the notes app on a phone. A note has a title and, if you want, text below it, and you can have as many as you like. You and your AI tools can both read and write them.

Every note has a number: `n1`, `n2`, `n3` and so on. Use it to point to a note. Tell an agent "do n3", or write "see n3" in another note.

Notes are in the same database as the timeline, but they are not part of it. Searching the timeline doesn't find them, and rewinding, rolling back or compressing it never touches them.

### The notes page

`traz notes` opens it. In `traz tui`, press `n` (or `Tab`) to go there, and `Esc` to go back.

```
 TRAZ   Timeline   Notes 3   Cuby                                    Tab Cuby

  Open 3   Done 2   Deleted 0      Smaller traz_show
                                   n5  by claude-code 14:05  •  pinned
  Pinned
▍n5  Smaller traz_show    14:05    # Plan
     Plan           claude-code    - [x] measure the real sizes
                                   - [ ] show the code of one file at a time
  Notes
 n7  Call the bank      20m ago
                            you
```

Your notes are on the left, with the time of the last change and who made it. The selected one is on the right.

| Key | What it does |
|---|---|
| `n` | Write a new note |
| `Enter` | Read the selected note |
| `e` | Write in it |
| `Space` | Mark it as done, or open it again |
| `p` | Pin it to the top of the list, or unpin it |
| `d` | Delete it |
| `u` | Undo the last of these changes |
| `/` | Search |
| `←` `→` | Go to the open, the done or the deleted notes |
| `r` | On the deleted notes: bring the note back |
| `?` | Show every key |

### Writing a note

The first line is the title. Everything is saved by itself, and `Esc` saves and closes the note.

- `Enter` in a list starts the next item, and `Tab` and `Shift+Tab` move an item in and out.
- `Ctrl+T` turns a line into a checkbox, then ticks and unticks it.
- `Ctrl+Z` and `Ctrl+Y` undo and redo.
- Notes that an agent or another terminal writes appear on the page while it is open. If somebody changes the text you are writing in, neither text is lost: theirs stays, and yours becomes a new note.

### From the command line

```bash
traz note call the bank on Monday       # write a note; it needs no quotes
traz note "Release day" --text "- [ ] update the changelog"
git diff --stat | traz note             # read a note from a pipe
traz note                               # write a new one in the editor

traz notes list                         # the open notes (or --done, --deleted, --all)
traz notes search parser
traz notes show n3
traz notes edit n3                      # open it in the editor
traz notes edit n3 --append "Ask Sam first"
traz notes done n3 n5                   # mark notes as done; `open` opens them again
traz notes pin n3                       # keep a note at the top; `unpin` stops that
traz notes delete n3                    # `restore` brings it back
```

`list`, `search` and `show` take `--json`, for scripts. `traz show n3` shows a note, too.

### With your AI tools

Tools connected over MCP can use your notes, and are told to do so only when you ask:

- "Note down that the login test is flaky on Windows": the agent writes a note and tells you its number.
- "What is still open in my notes?": it lists them.
- "Do n3": it reads the note, does what it says, and marks it as done.

An agent can't delete a note, and can't replace a text that it hasn't read. The notes page shows who wrote what. See [MCP Integration](./MCP_INTEGRATION.md#internal-notes) for the details.

### Good to know

- A title can have 120 characters, and the text 20,000.
- Secrets are replaced with `[REDACTED]` in notes as well (see [Privacy and security](#privacy-and-security)).
- A deleted note can be brought back for 30 days. To delete it for good at once, press `d` on it among the deleted notes, or run `traz notes delete n3 --forever`. Backups taken before that still have it.
- Backups hold the notes, too. See [Backups and restoring](#backups-and-restoring) for what a restore does with them.
- `traz export`, `traz import` and the REST API are for events only.

---

## Saved prompts

From v0.1.2, traz can save every prompt you give Claude Code, so that you can look up later what you asked and what came of it. The timeline alone can't tell you that, because it holds a prompt only if Claude edited files for it.

This is off until you say yes. `traz init` asks once when it connects Claude Code, and you can change it at any time:

```bash
traz prompts on
traz prompts off                    # stops saving; the saved ones stay
```

Every prompt has a number, such as `p12`, and comes with:

- **What you wrote**, up to about 2,000 characters, and the start of each text you pasted.
- **The start of the reply**, up to 600 characters. When Claude goes on by itself after that, for example because a background task has ended, its latest reply is added below `[later]`. Of the replies before that one, the longest is kept.
- **Where you were:** the git branch and commit, and the chat.
- **What changed:** the files that Claude edited, and the event that holds the change.

```bash
traz prompts                        # the latest 20
traz prompts search redis cache     # all of these words: in the prompt, the reply, the branch or a file name
traz prompts show p12               # a whole prompt with its reply, and which ones came before and after it
traz prompts delete p12 p13         # for good, after asking; --all deletes all of them
```

`traz prompts list -n 100` lists more of them, and `search` takes `-n` as well. `list`, `search` and `show` take `--json`, for scripts. `traz show p12` shows a prompt, too.

### Good to know

- Saved prompts are in the same database as the timeline, but they are not part of it. Searching the timeline doesn't find them, Claude doesn't get them as context, and rewinding, rolling back or compressing never touches them.
- While they are saved, AI tools connected over MCP can read them, and are told to do so only when you ask: "What did I ask about Redis last week?" Restart an AI tool that is open after you turn this on or off.
- A prompt is saved when you send it. If you stop Claude in the middle, the prompt stays, without a reply and with the files edited until then. If you write again while Claude is still working, the reply goes to the last prompt, and each prompt gets the files that Claude edited after it.
- What Claude Code sends by itself, for example when a background task has ended, is not saved as a prompt.
- Secrets are replaced with `[REDACTED]` in prompts and replies as well (see [Privacy and security](#privacy-and-security)).
- Deleting a prompt doesn't delete the event of its turn, which can hold the prompt and the reply, too. `traz prompts delete` names these events, and `traz delete <id>` deletes one.
- Backups and safety copies hold the prompts, too. Deleting a prompt doesn't remove it from copies taken before, and restoring one of those brings it back.
- So far, only the hooks of Claude Code tell traz about prompts. GitHub Copilot and Grok Build in the terminal can run them, too, in a project where you connected Claude Code. Their prompts are then saved under their own names.

---

## Coding agents

From v0.1.2, traz shows what the coding agents on this computer are doing: which ones are at work, on what and for how long, and which one waits for you. It shows them for all your projects at once, and [your agents can see it](#what-your-agents-see), too.

`traz init` connects the agents you have. They then tell traz themselves when a task starts and how it ends. For aider and others that can't, [your shell does it](#agents-without-hooks).

If you set up traz with an older version, run `traz init` once more. **Codex** runs new hooks only after you trust them: type `/hooks` in it.

### The agents page

`traz agents` opens it. In `traz tui`, press `a` on the timeline (or `Tab`) to go there, and `Esc` to go back.

```
 TRAZ   Timeline   Notes 3   Agents 2   Cuby                         Tab Cuby

  All 3   Active 2   Finished 1             Codex
                                            ? waiting for the user for 1m
▍? Codex  Add a discount code         1m    may it run `npm test`?
▍  waits for you · shop · feat/cart
 ● Claude Code  Fix the login form    2m    Add a discount code
   running · shop · feat/cart
 ✓ Grok Build  Write the release post 1h    Project  ~/work/shop
   completed after 12m · blog · main        Branch   feat/cart
                                            Process  PID 18220
```

The page follows along while they work. The number beside its name in the header says how many are at work, and is yellow while one of them waits for you.

| Status | What it means |
|---|---|
| `●` running | It works on a task, or its subagents still do. |
| `?` waiting | It needs you, for example to allow a command. |
| `○` idle | Its chat is open, but has no task. |
| `✓` completed | It is done with the task. |
| `✗` failed | An error ended the task, such as a limit that was reached. |
| `■` stopped | You stopped it, or closed it before it was done. |
| `!` stale | Its program is gone: it crashed, or its window was closed. |

| Key | What it does |
|---|---|
| `Enter` | Inspect the selected agent: its folder, process, times, the files it changed, and the command with which a closed chat goes on |
| `←` `→` | Show all agents, the active or the finished ones |
| `p` | Show only this project, or all of them |
| `d` | Take the agent off the list until its next task |
| `c` | Clear the finished and stale ones |
| `?` | Show every key |

To find agents that crashed, traz looks whether the process with their ID (PID) still runs, and whether it's the same one: a new program can get the number of an old one. Where it can't tell, an agent that says nothing for 12 hours counts as stale.

### On the command line

```bash
traz agents list         # the open chats, and those closed in the last 24 hours
traz agents list --all   # those closed earlier, too
traz agents clear        # remove the completed, failed, stopped and stale ones
```

`list` takes `--json`, for scripts. In a pipe, `traz agents` is `traz agents list`.

### What each tool says

| Tool | Starts and completes | Waits for you | Failed | Stopped | Changed files |
|---|---|---|---|---|---|
| Claude Code | yes | yes | yes | yes | yes |
| Codex | yes | yes | yes | yes | |
| OpenCode | yes | yes | yes | yes | yes |
| Grok Build, formerly Cursor (app and terminal) | yes | | yes | yes | yes |
| Antigravity | yes | yes | yes | yes | yes |
| GitHub Copilot | yes | | yes | | |
| Kiro (not on Windows) | yes | | | | |

traz finds out about a crash with every tool. Claude Code and Antigravity also write down for themselves what they're doing, and traz reads that when it shows the list. So it knows, too, when you've answered a question or pressed `Esc`. In Codex, a command that you allowed counts as running after 3 seconds.

### Agents without hooks

Your shell can tell traz when a command starts an agent, and how it ended. `traz setup shell` shows the line that your shell needs. Put it at the end of the file, because what comes after it can replace the prompt that traz uses:

| Shell | Its file | The line |
|---|---|---|
| zsh | `~/.zshrc` | `eval "$(traz shell-hook zsh)"` |
| bash (4.4 or newer) | `~/.bashrc` | `eval "$(traz shell-hook bash)"` |
| fish | `~/.config/fish/config.fish` | `traz shell-hook fish \| source` |
| PowerShell | `$PROFILE` | `traz shell-hook powershell \| Out-String \| Invoke-Expression` |

It knows aider, Amp, Auggie, Cline, Crush, Droid, Gemini CLI, goose, Kilo Code and Qwen Code, besides the tools above. The task is then the command that you typed, and how the program ended decides whether it's completed, failed or stopped. A program that ran for less than 10 seconds isn't kept.

Your shell never waits for traz, and other commands are not looked at. Delete the line to undo it.

### What your agents see

Agents that are connected over MCP can ask traz who else is at work in the project, with [`traz_active`](./MCP_INTEGRATION.md#agents-at-work). Claude Code is told so with each prompt while others are at work. So two agents can keep out of each other's files. You can also ask: "What are my other agents doing?"

They only see the tasks in the same project, and of the others how many there are.

### Good to know

- **What is kept:** the agent, its folder, project and branch, its process, the status with its times, the first line of the task (160 characters at most, with secrets replaced by `[REDACTED]`) and the names of up to 20 changed files. Replies and code are not kept.
- **Only in your traz projects:** in a folder without a traz memory, the page shows that an agent works there, but not on what.
- **For a week:** traz forgets a closed chat after 7 days, and keeps 200 of them at most. They are in `live.db` in the [folder of the shared database](#where-your-timeline-lives), and not part of the timeline, its backups or its safety copies.
- **To turn it off,** run `traz agents off`. That forgets everything, and the hooks in your tools do nothing from then on. `traz agents on` turns it on again. For a single project, write `live_agents = false` in its `.traz/config.toml`.
- **To remove the hooks as well,** delete the entries with `traz hook` in them. They are in `.claude/settings.local.json` in the project (Claude Code; the ones there also record your work), `~/.codex/hooks.json`, `~/.cursor/hooks.json` (the app of Grok Build) and `~/.gemini/config/hooks.json` (Antigravity). These files hold nothing else: `~/.grok/hooks/traz.json` (Grok Build in the terminal), `~/.copilot/hooks/traz.json`, `~/.kiro/hooks/traz.json` and `~/.config/opencode/plugins/traz.js`.

---

## Cuby

traz comes with Cuby, a small terminal pet that reacts to your timeline. From v0.1.2 it also lives [in the header](#cuby-in-the-header) of `traz tui`, and in a room of its own.

<a id="cubys-room"></a>

### Cuby's room

From v0.1.2, `traz cuby play` opens it, and in `traz tui` it is the last page (`Shift+Tab`). It shows what your project did:

| In the room | What it stands for |
|---|---|
| A book on the shelf | A decision |
| A firefly in the jar | A bug that was fixed |
| The plant | It grows with the features |
| The board | Your open [notes](#internal-notes) |
| The laptop | It is on while Claude Code works |

Walk with `←` and `→`, and press `Enter` to see what a thing stands for, for example every bug that was fixed. A new project starts with an empty room and a small Cuby.

**It is live.** While Claude Code works, Cuby types along and says which files it has edited so far. When something is saved, by any tool, it flies to its place. And when you come back, Cuby says what happened: “While you were away, Cursor fixed 2 bugs.” The room also fits in a small window beside your AI tool; you then see the part of it around Cuby.

| Key | What it does |
|---|---|
| `←` `→` | Walk to the next thing |
| `Enter` | Show what it stands for |
| `a` | Ask Cuby: find something in the timeline |
| `f` | Feed Cuby: save a note to the timeline |
| `b` | Save a [backup](#backups-and-restoring) |
| `p` | Pet Cuby, which then tells you something about the project |
| `r` `c` | Give it another name, or another colour |
| `↑` `↓` | Select one of the memories below the room; `Enter` opens it |
| `?` | Show every key |

Every number is counted from your timeline, and Cuby needs no care. What counts is the type of an event: `decision`, `bug_fix` or `feature`. A commit counts by its message: `fix: …` and `Fixed …` are a bug, `feat: …` is a feature. If a tool saved the same kind of work within three hours of the commit, the two count once.

Each project has its own Cuby, with a name and a colour that you can change. To know what is new since your last visit, traz keeps the time of it in `cuby.json` next to the database. Like everything else, it stays on your computer. If you don't want the room, press `s` and turn Cuby off.

### On the command line

```bash
traz cuby status                       # Cuby's mood and memory
traz cuby ask "memory leak"            # Cuby searches the timeline for you
traz cuby feed "Fixed login bug"       # records a note, and Cuby is happy about it
traz cuby talk                         # a line from Cuby
traz cuby pet | sing | dance           # just for fun
```

---

## Troubleshooting

```bash
traz doctor
```

It changes no settings, and says what to do about what it finds. From v0.1.2, all of that is in a list at the end, and the exit code is 1 if traz doesn't work.

From v0.1.2, errors about the memory also say what to do:

| What it says | What to do |
|---|---|
| `database is locked` | Another program is writing to the memory and did not finish within 5 seconds. traz names the programs that have it open, with their process IDs. Try again, and close the one that hangs. |
| `attempt to write a readonly database` | You may read the file, but not change it. Check the permissions of the file and of its folder. |
| `database or disk is full` | Free some room on the disk. |
| `file is not a database`, `database disk image is malformed` | The file is damaged. Move `traz.db`, `traz.db-wal` and `traz.db-shm` to another folder. Then bring back a [backup](#backups-and-restoring) with `traz restore`, or run `traz init` in the project, which offers the latest [safety copy](#safety-copies). |

If traz looks wrong in your terminal, look at “Terminal” in `traz doctor` (from v0.1.2), and see [Colours, symbols and links](#colours-symbols-and-links).

If an AI tool doesn't know traz, look at “AI Tools on This Computer” in `traz doctor`:

| What it says | What to do |
|---|---|
| Connected | Nothing. If the tool still doesn't see traz, restart it. |
| Connected, but not to the traz that runs now | The tool starts another copy of traz, maybe an older one. `traz setup <tool>` changes that. If the command is in a file of the project, traz names the file: set the command there to `traz`. |
| Starts a file which is not there | traz was moved or removed. The way to repair it is the same as above. |
| Switched off in the tool | Turn it on in the settings of the tool. |
| Not connected | `traz setup <tool>` connects it. |
