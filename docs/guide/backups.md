# Backups

traz takes a backup before it deletes anything, and keeps a daily copy of each project's memory outside of the project.

## Backups and restoring

traz backs up the database automatically before anything deletes events: `traz rollback`, `rewind`, `compress`, `delete` and `undo`; the MCP tools `traz_rollback`, `traz_rollup`, `traz_delete` and `traz_compress`; the REST `DELETE /events/:id`; the TUI's undo, rewind and compress; and `traz restore` itself. An operation that deletes nothing takes no backup. If the backup cannot be written (for example, the disk is full), the operation is refused and nothing is deleted.

Backups are complete copies of the database, including embeddings, written to a `backups` folder next to it: `.traz/backups/` in a project (already ignored by git, like the rest of `.traz/`), or `backups/` beside the global database. traz keeps the newest 5 automatic backups. Change this with `backup_keep` in `config.toml`, where `0` turns automatic backups off.

```bash
traz backup            # take a manual backup now (never removed automatically)
traz backup --list     # list backups, newest first, with what triggered each one
traz restore auto-20261220T101530123Z-rollback.db   # a name from the list, or a path
```

`traz restore` shows how many events the backup holds and how many it will replace, then asks for confirmation (`--yes` skips the question; without a terminal, `--yes` is required). The current memory is backed up first, so a restore can itself be undone: the command prints the name to restore. The backup you restore from is never removed by that restore, and a restore that fails changes nothing and removes no backup. Old backups are only cleaned up after an operation succeeds. A restore replaces all memory on every branch, and it is safe while other traz processes, such as `traz mcp`, have the database open: they see the restored memory straight away. Backups written by older traz versions can be restored; the columns they lack are left empty, and secrets in them are replaced with `[REDACTED]`. You can also restore another traz database file, but it should not be in use while you do: copy it from a project where no traz process is running. Backing up and restoring hold the database's write lock while they copy, so on a very large database other traz processes may briefly wait or report it busy.

[Internal notes](./notes.md) are the exception: a restore brings them in, but doesn't replace them. Notes that are missing are added, and where a note's text differs, the version that was changed last stays. No note is deleted. So restoring an old backup never loses a note you wrote since, and undoing a restore leaves the notes as they are. [Saved prompts](./prompts.md) are not replaced either: missing ones are added, and one that has no reply yet gets the reply from the backup.

`traz doctor` shows the backup folder, how many backups there are, and the latest one.

## Safety copies

Git ignores `.traz/`, so `git clean -xdf` deletes a project's memory together with its backups, and so does deleting the folder. traz also keeps copies of a project's memory outside of the project:

- **Where:** in `traz/safety/` in your user data folder (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS, `~/.local/share` on Linux), in a folder for each project. `traz doctor` shows it. `TRAZ_SAFETY_DIR=/another/folder` puts them somewhere else, such as on a second drive.
- **When:** any traz command, git hook or connected AI tool saves a copy if the memory changed and the latest copy is more than an hour old. That takes a fraction of a second for most projects. `traz doctor` says if it doesn't work.
- **How many:** the last copy of each day, for the newest 3 days, and the biggest copy. Change the number of days with `safety_copies` in `config.toml`; `0` turns the copies off.
- **After a loss:** the last copy of a lost memory stays until you delete it, and its other copies stay for a month. So the new memory doesn't push them out.

If a project's memory is missing, traz commands say so, and AI tools connected over MCP are told to tell you. Run `traz init` in the project: it offers to bring the memory back. `traz backup --list` lists the safety copies too, and `traz restore <name>` restores any of them.

A copy holds everything the memory held, including events you have deleted since, and it stays when you delete the project. [`traz scrub`](./privacy.md#removing-stored-secrets) removes secrets from the copies, too. To remove a project's copies, delete its folder in `traz/safety/`. A project that you move or rename starts a new folder; to restore from the old one, give `traz restore` the path of the copy.

The shared memory for work outside of projects has no safety copies, and neither has another database that `TRAZ_DB` points to.
