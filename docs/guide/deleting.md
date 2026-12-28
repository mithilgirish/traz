# Delete events

Take back one event, the work of one tool, or everything since a point in time. traz shows what it will delete, asks, and takes a [backup](./backups.md#backups-and-restoring) first.

## One event

```bash
traz delete 42      # delete event 42
traz undo           # delete the latest event
```

**Every command that deletes events lists them and asks first**: `delete`, `undo`, `rewind`, `rollback`, `rollup` and `compress`.

```console
$ traz rollback --tool codex
  ℹ Rolling codex back to checkpoint #40 on branch 'main' deletes 2 of its event(s):
    #42 [bug_fix] Fix token refresh race (codex, main, 4m ago)
    #41 [note] Tried Redis sessions (codex, main, 2h ago)
  Delete these 2 event(s)? [y/N]
```

- `--yes` (`-y`) skips the list and the question. Without a terminal, as in a script or when an AI agent runs the command, `--yes` is required: without it, nothing is deleted and the command fails.
- The newest 20 events are listed, and the others are counted.
- Only those events are deleted. If the list changes before you answer, for example because an AI tool records another event, nothing is deleted and you can run the command again.

AI tools connected over MCP can't answer a question, so they have a dry run and a `confirm` argument instead (see [Dry runs and confirmation](../MCP_INTEGRATION.md#dry-runs-and-confirmation)).

`traz export > traz.json` writes every event as JSON, and `traz import < traz.json` reads them in again. Internal notes and saved prompts are not part of it.

## Rewinding a branch

To throw away everything recorded after an event on the branch you are on:
```bash
traz rewind 42
```
This deletes every later event on the current git branch, from every tool and agent, checkpoints included. Event `#42` is kept, and so is everything on other branches. Event `#42` must be on the current branch; otherwise nothing is deleted. Outside a git repository, only events recorded outside git are affected. If git cannot tell which branch is checked out, the rewind refuses and deletes nothing.

To delete later events on **every** branch, say so explicitly:
```bash
traz rewind 42 --all-branches
```

A backup is taken before the rewind deletes anything, so it can be undone with `traz restore` (see [Backups and Restoring](./backups.md#backups-and-restoring)). To undo only one tool's work since its own checkpoint, use `traz rollback` instead (see [Rollbacks](../MCP_INTEGRATION.md#rollbacks)).

## Compressing old history

To keep the timeline short, replace old events with one summary ("epoch") event:
```bash
traz compress --days 30 --summary "Auth rewrite: moved sessions to Redis, fixed token refresh"
```
This removes every event older than 30 days (default 14), **on every branch and from every tool**, except earlier epochs. The epoch's summary is your text followed by a list of the events it replaced (UTC date, type, title, tool and branch; very long lists end with "… and N more"), so their gist stays searchable. `--summary` must not be empty and is limited to 5000 bytes, which leaves room for that list. A backup is taken first. `traz restore` of that backup brings the full events back, but note that a restore replaces the whole database, so anything recorded after the compress is then only in the backup the restore itself takes first.
