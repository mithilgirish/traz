# Changelog

All notable changes to `traz` will be documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

---

## [Unreleased]

### Added
- `traz recap` command: Summarize recent events from a given timeframe for morning standups and AI context syncing.
- Interactive guided onboarding: First-time users get a friendly setup wizard with `dialoguer` menus.
- Antigravity (agy) MCP integration: `traz setup agy` and documented in `MCP_INTEGRATION.md`.
- Automatic backups before every delete (rollback, rewind, compress, rollup, delete/undo, REST `DELETE`, TUI and restore), keeping the newest 5 (`backup_keep` in `config.toml`). New `traz backup [--list]` and `traz restore <backup>` commands; `traz doctor` reports backups (#35).

- TUI timeline: events grouped under day headings with a count per day; each row shows the event ID, a short type label (`fix`, `feat`, …), the agent in its own colour (your own events plain), the branch and the time. New events recorded by agents, hooks or the CLI appear while the TUI is open, highlighted, with "+N new" in the header. `?` lists every key; `g`/`G`, `Home`/`End` and `PgUp`/`PgDn` move faster. An empty database shows how to start recording.

- `traz init` sets everything up in one step: it finds the installed AI coding tools (Claude Code, Codex, Cursor, Antigravity, Gemini CLI, OpenCode), asks once, and connects each one (MCP server, project rules, and for Claude Code the hooks below). `--yes`, `--tools`, `--no-tools`; running it again repairs instead of duplicating. `traz setup <tool>` uses the same steps for one tool.
- Claude Code turns are recorded: each turn that edits files becomes one `task` event with the prompt, Claude's reply, the files and their diff.
- A `post-merge` hook records, in the background, the commits a merge or merging `git pull` brings in, so PRs merged on GitHub are recorded. `traz capture --range <a..b>` and `--commit <rev>` record older commits (and those from `pull --rebase` or a fresh clone, which run no such hook); already-recorded commits are skipped.
- Hook installation keeps existing hooks intact, including their exit status, upgrades older traz scripts by removing exactly what they added, and leaves `core.hooksPath` folders (shared, committed or husky-managed) alone. Setup never rewrites a config or hook file it cannot read.
- `-n` works as a short form of `--limit` (`traz recent -n 5`).
- `traz log --summary` and `--files`. `traz doctor` reports git hooks, the last hook error and Claude Code recording. The TUI detail view and `traz show` show the branch, diff size, commit and session.

### Changed
- `traz init` now automatically creates a `.traz/` local directory and adds it to `.gitignore` without needing the `--local` flag.
- Interactive REPL mode: Returning users see a clean prompt instead of a large ASCII banner.
- MCP server command simplified from `traz mcp serve` to `traz mcp` across all docs.

### Fixed
- Upgrading from v0.1.0 (or restoring a v0.1.0 backup) left its checkpoints unmarked: v0.1.0 marked a checkpoint only by its type, and the `is_checkpoint` column added on upgrade was false for every old event, so they no longer showed or counted as checkpoints. They are now marked when the column is added and when such a backup is restored. Migration tests load a database written by the released v0.1.0 binary and check that every event, file list, tag, embedding and checkpoint survives, that search finds the old events, that upgrading twice changes nothing, and that restoring an old backup works (#36).
- Claude Code turns were titled by the first line of the prompt, so a turn that began with pasted text was titled `<pasted_content …>`, and a long paste cut off the user's own words. Turns are now titled by the user's own words (or "Pasted: …"), pasted text is shortened instead, and Claude Code's automatic messages (task notifications, reminders) are not kept as prompts.
- Antigravity: setup wrote traz to `~/.gemini/antigravity/mcp_config.json`, which the `agy` CLI does not read, and its rules to `.agents/rules/traz.md`, which agy does not load. It now writes `~/.gemini/config/mcp_config.json` (keeping an older file that is in use in step) and adds the rules to `AGENTS.md`.
- Git hooks were installed only with `traz init --hook`, ran `traz` from the PATH, and threw errors away (`2>/dev/null`), so commits often went unrecorded with no sign of why. `traz init` now installs them by default, they run traz by its full path, and failures are logged to `.git/traz-hooks.log`. Older hooks are upgraded in place.
- Commits with more than 100 files or very long messages were rejected by the database and silently dropped; they are now recorded trimmed. Merge commits list their first-parent changes, and a commit's event carries the commit's time.
- `traz setup claude` and `traz setup codex` could not run `claude`/`codex` on Windows (npm installs them as `.cmd` files), and registered `traz` from the PATH; they now find the tool and register traz by its full path. Claude Code's file-edit hook read the file from the wrong field.
- Post-checkout recorded file checkouts as branch switches; it now records only real branch switches.
- The TUI showed only the newest 100 events, with no way to see older ones, while the header counted them all. It now loads 100 at a time as you scroll, and the header says how many are loaded.
- TUI rows no longer use emoji icons, which take two columns in some terminals and pushed the columns out of line. On narrow terminals the list drops side columns instead of squeezing titles, and the status bar keeps the key hints.
- The user guide said `s` searches in the TUI; `/` searches and `s` opens settings.
- TUI compress no longer replaces history with the placeholder summary "Interactive TUI compression". The dialog shows how many events from which dates it will replace (on every branch), lets you pick the age and write a summary, and compresses exactly what it showed. Every epoch now lists the events it replaced. Compress re-links events whose parent it removed, and refuses an empty or over-5000-byte summary or an out-of-range window (an MCP `days` too large for 32 bits used to wrap around). In the TUI note, only Esc finishes typing and pastes cannot answer the dialog (#37).
- Deleting a single event now re-links its children to its parent instead of leaving them pointing at a deleted event (#35).
- CI: Fixed `cargo fmt` formatting failures.
- CI: Fixed flaky semantic search snapshot tests in CI environments where embedding generation fails.
- Documentation: Corrected `traz mcp serve` → `traz mcp` references across `README.md` and `MCP_INTEGRATION.md`.

---

## [0.1.0] — 2026-06-06

### Added
- Local-first engineering memory layer backed by SQLite.
- `traz recent`, `traz search`, `traz timeline`, `traz context` — core read commands.
- `traz add`, `traz log`, `traz capture` — event ingestion commands.
- `traz mcp` — MCP stdio server for Claude Code, Cursor, Gemini CLI, Aider, Warp, and Antigravity.
- `traz init` — project setup with optional git hook integration.
- `traz tui` — ratatui-based terminal UI dashboard.
- `traz doctor` — installation diagnostic tool.
- `traz status` — system health overview.
- `traz setup <tool>` — step-by-step integration guides for popular AI tools.
- Semantic search with local ONNX embeddings (all-MiniLM-L6-v2 via fastembed-rs).
- Dense AI-optimized output format (`--dense` flag) reducing MCP token payloads by 60–75%.
- Session checkpointing via `traz checkpoint` for safe context-window resets.
- Git hook integration for automatic event capture on commit/push/checkout.
- Shell failure tracking hooks for zsh and bash.
- Cross-platform release binaries: Linux (x86_64, aarch64), macOS (x86_64, aarch64), Windows (x86_64).
