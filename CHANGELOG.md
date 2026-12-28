# Changelog

All notable changes to `traz` will be documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

---

## [0.1.2] — 2026-12-28

See what your coding agents are doing, keep notes that you share with them, and give every new chat the state of the project in one call. Memories from v0.1.1 upgrade in place and keep every event.

**After updating, run `traz init` again in each of your projects.** It adds the new hooks and repairs older ones. Then run `traz scrub` once in each: it removes secrets that an older version stored.

### Added
- **Internal notes**: a place for rough notes, ideas and to-dos, apart from the timeline, that you and your AI agents can both read and write. Each has a title, text and a number to point to, such as `n3` (#76).
  - TUI: a notes page (`traz notes`, or `Tab` in `traz tui`) with an editor that saves by itself, lists and checkboxes, search, pinned, done and deleted notes, and undo. Notes written by agents appear while it is open.
  - CLI: `traz note <text>` writes a note, also from a pipe or in the editor. `traz notes` has `list`, `search`, `show`, `edit`, `done`, `open`, `pin`, `unpin`, `delete` and `restore`.
  - MCP: `traz_notes` reads notes and `traz_save_note` writes them. Agents are told to use them only when asked, cannot delete a note, and cannot replace a text they have not read.
  - Deleted notes can be brought back for 30 days. Backups hold the notes, and `traz restore` adds missing ones without replacing later changes.
- **Safety copies**: every day, a copy of each project's memory goes to your user data folder, because `git clean -xdf` or deleting the folder removes `.traz/` together with its backups. If a project's memory is missing, traz says so, and `traz init` offers to bring it back. `traz backup --list`, `traz restore` and `traz doctor` include the copies. `safety_copies` in `config.toml` sets how many days to keep (default 3, `0` turns them off), and `TRAZ_SAFETY_DIR` where they go (#77).
- **Saved prompts**: traz can save every prompt you give Claude Code, with the start of the reply, the branch and commit, the files it changed and the event that holds the change. Each has a number, such as `p12`. It is off until you say yes: `traz init` asks once, and `traz prompts on` and `off` change it. `traz prompts` lists them and has `search`, `show` and `delete`. Agents can read them with the MCP tool `traz_prompts`, which exists only while this is on. Prompts are kept apart from the timeline and are never added to an agent's context (#80).
- **Coding agents, live**: `traz agents` shows what the coding agents on this computer are doing, in all your projects: on what each one works, for how long, whether it's done, failed or was stopped, and which one waits for you. An agent that crashed or whose window was closed is marked as stale, because traz looks whether its process still runs (#85).
  - `traz init` adds the hooks with which Claude Code, Codex, Grok Build (formerly Cursor), GitHub Copilot, Kiro, Antigravity and OpenCode tell traz about it. **After updating, run it again in your projects**, and type `/hooks` in Codex to trust them.
  - For aider, goose, Amp, Gemini CLI and others without hooks, zsh, bash, fish and PowerShell can do it: `traz setup shell` shows the line for yours.
  - TUI: a page of its own that follows along (`traz agents`, or `a` in `traz tui`), to inspect, filter and clear them. The number in the header says how many are at work, and is yellow while one waits for you.
  - CLI: `traz agents list` (also with `--json`) and `clear`.
  - MCP: `traz_active` tells an agent who else is at work in the project, and which files they changed. Claude Code hears it with each prompt.
  - It keeps the first line of each task for a week, without secrets, outside of your projects. `traz agents off` turns it off and forgets everything, and `live_agents = false` in `config.toml` turns it off for one project.
- **`traz_boot`**, the first call of a chat: in about 400 tokens it tells an agent whether its files are behind the remote branch, who else is at work in the project, where the latest checkpoint is, what was done last, and how many notes are open. The memory can say that something is merged while the files don't have it yet, and nothing said so before. It asks no remote and changes nothing, so it also says when the last fetch was, and warns if that is more than a day ago. `traz boot` prints the same, and Claude Code gets the warnings and the checkpoint at the start of a session (#14).
- **Cuby in the header of `traz tui`**: the logo has a face that shows at a glance how traz is doing, and Cuby says who saved what: “Got it! Claude Code saved #142.” It turns red when something is not recorded any more, such as commits because a git hook is gone or failed, and says which command helps. Without that, a missing hook looked like a quiet day. `s` opens the settings, where Cuby can be turned off (#81).
- **Cuby's room** (`traz cuby play`, or `Shift+Tab` in `traz tui`): a page that shows what your project did, with a book for every decision, a firefly for every fixed bug, a plant that grows with the features and your notes on a board. `←` `→` walk to a thing, and `Enter` shows what it stands for. While Claude Code works, Cuby types along and says which files it has edited; what any tool saves flies to its place; and when you come back, Cuby says what happened while you were away. It also finds answers (`a`), saves a note (`f`) and makes a backup (`b`). Each project has its own Cuby, with a name and a colour that you can change (#82).
- **`traz scrub`** removes secrets that an older traz stored. They were hidden whenever traz showed them, but still in the files. It cleans the database with its notes, prompts and search index, the backups and the safety copies, and nothing else in them changes. It lists what holds secrets, without showing them, and asks first; `--dry-run` only lists. `traz scrub --secret` asks for a text of your own and removes that, too, such as a password that nothing marks as one. **After updating, run it once in each project**: `traz doctor` and `traz init` say if a memory still holds secrets (#40, #83).
- `secret_patterns` in `config.toml`: regular expressions for secrets that only you know, such as the numbers of your company's badges. What they match is hidden like any other secret (#83).
- **`traz doctor` looks at more** (#42):
  - which of your AI tools start traz. It names one that would start a traz that is no longer there, or another one than the one you run.
  - whether the memory can be saved to, and whether a newer traz has used it.
  - whether the model for the search by meaning works, not only whether its files are there, and how many events that search cannot find yet.
  - At the end, it lists everything there is to do, with the command for it. If traz does not work, the exit code is 1.
- Errors about the memory say what to do: which programs have it open if it is locked, how to bring back a damaged one, and what to check if traz may not change the file or the disk is full. AI agents get this over MCP, too (#42).
- `traz init --with-embeddings` says how many older events need `traz backfill-embeddings` (#42).
- **Tab completion**: with one line in the file that your shell reads, the Tab key completes traz's commands, options and, except in PowerShell, known values such as the names of tools. `traz completions` shows the line for zsh, bash, fish and PowerShell (#43).
- `traz init --here` gives a part of a repository a memory of its own (#43).
- **Links in the terminal**: in `traz recent`, `timeline`, `search` and `show`, the ID of a commit opens its page on GitHub, GitLab, Bitbucket, Codeberg or SourceHut, and the name of a file opens the file. This works in terminals that show links, such as Ghostty, iTerm2, WezTerm, kitty, Windows Terminal and VS Code; everything else shows plain text. traz makes each link itself: nothing in a commit message can become one, a password in the remote stays out of it, and only files that a click shows are links, not programs (#65).
- `traz doctor` has a section about your terminal: which colours, symbols and links traz uses there, and which variable decided it (#65).
- `TRAZ_ASCII=1` replaces lines and symbols with plain characters, in the commands and in `traz tui`. `TRAZ_COLORS=256` or `full` sets the colours of `traz tui` (#65).
- MCP: `traz_rollback`, `traz_rollup` and `traz_compress` accept `dry_run: true`, which lists the events they would delete and deletes nothing. Deleting more than 20 events needs `confirm: true`; without it the call is refused and says what it would delete. `confirm_above` in `config.toml` changes the limit (#38).
- MCP: `traz_search` accepts `limit`, `format` (`markdown`, `dense` or `toon`) and `max_tokens` (#12).
- MCP: `traz_add` accepts `tags`, `session_id` and `supersedes`, the ID of an earlier event that the new one replaces. `traz_show` and `traz show` name the other event for both, and an export keeps it. `traz add --supersedes` and `POST /events` can do it, too (#11).
- The memory of one agent alone: `traz_recent`, `traz_context`, `traz_search` and `traz_recap` over MCP accept `tool` and `agent_id`, the ID that a subagent passed to `traz_add`. If nobody has that name, the answer lists the ones there are. `traz recent`, `context`, `search` and `recap` have `--tool` and `--agent-id`, the REST routes `/events`, `/search` and `/context` take the same two, and `traz add` accepts `--agent-id` (#25).
- `traz_diff` over MCP and `traz diff <id> <file>` return the change of one file or folder. `traz_diff` also accepts `max_tokens` (#78).
- `traz init` and `traz setup` also connect **GitHub Copilot** (the CLI and VS Code), **Kiro** (the IDE and the CLI) and **Warp**. `traz setup copilot` used to print outdated instructions (#64).
- **Grok Build**, which was called Cursor until November 30, 2026: traz uses its new name, and also connects `grok` in the terminal. `traz setup grok` does both, and `traz setup cursor` still means the same. **After updating, run one of them, or `traz init`, in your projects.**
  - The rules go to `AGENTS.md`. The app is phasing out `.cursorrules`, where they used to be, and `grok` in the terminal never read it. If they are still there, too, setup says so.
  - `grok` in the terminal gets hooks of its own for `traz agents`, in `~/.grok/hooks/traz.json`.
- `traz_stats` over MCP says which memory it uses, so you can see whether a tool started traz in your project (#64).
- `traz context`, `traz recent --dense`, the REST `/context` route and the MCP tools `traz_recent`, `traz_context` and `traz_recap` (`dense` or `toon`) show each event's ID, which `traz show` and `traz_show` take (#12).

### Changed
- traz recognises more kinds of secrets, such as the keys of over 50 other services and passwords in commands (#83).
- `traz restore` replaces the secrets in a backup with `[REDACTED]` when it brings the events back, so an old backup does not put them into the database again (#83).
- MCP: `traz_search` returns the 10 best matches in about 2,000 tokens at most, with long summaries shortened. It used to return up to 100 with their whole summaries, which could fill an agent's context. Pass `limit` and `max_tokens` for more, or an event's ID to `traz_show` for all of it (#12).
- MCP: every tool checks its arguments. A wrong type, a missing argument or an unknown `format` is an error that says what is right, and nothing is saved. They used to be ignored: `traz_add` with `files` as text said "Event created" and lost the files. Tools that save or delete something refuse an unknown name, too; the others answer and say that they ignored it. Values sent as text (`"5"`, `"[\"a.rs\"]"`), event IDs such as `"#142"` and the arguments that Gemini CLI and Antigravity add to every call are accepted (#79).
- MCP: `traz_search` finds a type or tool in every way it is written: `bugfix` finds `bug_fix`, too. If no event has the `type` or `tool`, it lists the ones in this memory instead of "No events found". `traz_add` saves types such as `bugfix` under their usual name (#79).
- MCP: `traz_show` leaves out a code change of more than 1,000 tokens and shows how many lines changed in each file instead. `traz_diff` returns 8,000 tokens at most and names the files that it left out. A large commit used to return everything, up to 53,000 tokens in traz's own history (#78).
- MCP: the tools that only read are marked as such (`readOnlyHint`). Codex asked you before it called one of them, and `codex exec` could not use them at all (#85).
- MCP: the other tools say whether they can replace or delete something (`destructiveHint`). `traz_add` and `traz_checkpoint` cannot, so Codex calls them without asking you, and `codex exec` can use them, too.
- MCP: traz also speaks the versions 2025-03-26, 2025-06-18 and 2025-11-25 of the protocol, and uses the one that the client asks for. It used to answer 2024-11-05 to every client. It also understands several messages in one line, as 2025-03-26 has them; it used to give no answer to them.
- MCP: Claude Code has `traz_boot` from the start of a chat. It hides the tools of most servers until it looks for one.
- `traz show` prints the changed lines of each file (#78).
- `traz recent`, `context`, `search`, `recap` and `show`, and the lists that AI tools get, name the subagent that wrote an event, as `claude-code/planner` (#25).
- `traz delete`, `undo`, `rewind`, `rollback`, `rollup` and `compress` list the events they will delete and ask first. `--yes` skips the question. **Scripts, and AI agents that run these commands, must now pass `--yes`**: without a terminal and without `--yes`, nothing is deleted and the command fails (#38).
- `traz init --no-hooks` is remembered in `config.toml` (`git_hooks = false`), and `traz doctor` no longer calls these hooks missing (#81).
- `traz cuby play` opens Cuby's room instead of the pet game, whose hunger and happiness had nothing to do with your project. `traz cuby feed` saves a `note`; it used to save a `decision`. `traz cuby ask` understands a question in your own words; it used to find nothing unless an event had every word of it (#82).
- **The first start**: `traz` in a new project says what it would set up and asks once. It then does all that `traz init` does. There used to be a menu, and its choices left the git hooks out, so commits were not recorded. Outside of a project, it says where to start (#43).
- `traz init` ends with what to do next: which tools to restart, or how to connect them if nobody can answer a question. In a new memory, it also shows the command that adds your last commits (#43).
- `traz_compress` and `traz_delete` refuse arguments they do not know, as `traz_rollback` and `traz_rollup` already did, so a misspelled `dryRun` cannot delete anything (#38).
- `traz setup shell` shows the line for your shell with which `traz agents` sees agents without hooks. It used to name a script that was not part of traz (#85).
- `traz recent`, `timeline`, `show`, `status` and `cuby ask` show the type of an event as a short word, such as `fix` or `feat`, as `traz tui` does. They used emoji, which take more room in some terminals than in others (#65).
- `traz show` has a line with the ID of the commit (#65).
- With the search by meaning on, saving an event no longer waits for its model, which each git commit, hook and `traz add` had to load first. On a test computer, a commit took 22 ms instead of 182 ms on Linux, and 160 ms instead of 436 ms on Windows. The event is found by its words at once. The MCP server or `traz serve` makes its vector while it runs, and a search makes those of the 16 newest events before it looks, so it finds them by meaning, too (#22).
- `traz import` saves all events first and then makes their vectors. `traz backfill-embeddings` shows how far it is, and has an exit code of 1 if the model does not work (#22).
- `traz search` and `traz tui` say so if the model for the search by meaning does not work and they only looked for the words (#22).
- The model uses half of the processor's threads instead of all, so the computer stays usable during a large import (#22).

### Fixed
- Commits, merges, branch switches and pushes were not recorded if you already had a git hook that ends with `exit` or `exec`, because traz's part came after that. `traz doctor` called the hook installed. In such a hook, traz's part now comes first. In `pre-push` it stays last, because only a push that your hook allows is recorded, but `traz init` and `traz doctor` say so if the hook can end too early. **Run `traz init` again in your projects** to move the part (#97).
- `traz init` added its shell commands to every git hook, also to one written in Python or Node. That broke the hook, and a broken `pre-push` stops every push. traz now leaves such a hook alone, says so, and `traz init` removes what an older version added (#97).
- `traz tui` had wrong colours in terminals without 24-bit colours, such as macOS Terminal before macOS 26 and GNU screen. It now uses the nearest of their 256 colours there (#65).
- `traz tui` showed boxes in its header and status bar without a Nerd Font. It needs no special font any more (#65).
- `NO_COLOR` and `TERM=dumb` had no effect on the banner, the interactive mode and the start of `traz tui`. Errors were coloured in a file if only the normal output went to a terminal. `NO_COLOR` set to nothing no longer counts, as [no-color.org](https://no-color.org) says (#65).
- In a console of Windows where escape codes are off, the commands printed them as text, such as `←[1m`. They now turn them on (#65).
- `traz recent | head -1` ended with an error, because `head` closes the pipe early (#65).
- `traz init` in a folder of a repository made a memory there that the git hooks never used, so commits went elsewhere. It now sets up the whole repository, and says so (#43).
- `traz init` typed in interactive mode did not make a memory for the project. It connected the tools and used the shared one (#43).
- `traz init` said that commits are recorded, also for a folder of a repository whose commits go to another memory. It now says to which one (#43).
- Without a terminal, `traz init --no-hooks` suggested a command that installs the git hooks (#43).
- Interactive mode understands `traz init` as well as `init`, since that is how traz names its commands (#43).
- `traz` without a terminal, as scripts and AI agents run it, failed with an error in a new project. It now says how to set it up without a question (#43).
- Ctrl+D at a question of `traz init` counted as a yes (#43).
- MCP: after a message that was a little longer than the limit of 10 MB, traz read the next one as part of it, so the AI tool waited forever for both answers (#41).
- Agents were told that `traz_recent` returns the latest checkpoint, but it returns the latest events: a checkpoint with ten newer ones was never shown. They are now told to call `traz_boot`, which finds it (#14).
- `traz doctor` ended with an error before it said anything if the memory could not be opened, which is when you need it most (#42).
- With the environment variable `HF_HOME` set, the model for the search by meaning was downloaded to that folder and used, but `traz doctor` and `traz setup model` said that it was missing (#42).
- `traz doctor` shows the last error of a git hook with its time, and no longer calls the hooks of husky and others missing if they run `traz capture` (#42).
- `traz backfill-embeddings` without a working model said the same error once for each event, and then that all went well. It now says once what is wrong (#42).
- `traz serve` listens on the port that `api_port` in `config.toml` or `TRAZ_PORT` names. It always took 4000, unless you gave it `--port`, while `traz doctor` looked at the other one. If the port is in use, it says how to choose another.
- A new branch has the memory of the main one also where that is not called `main` or `master`. traz takes the name from the remote of the repository, or from `main_branch` in `config.toml`. Before, in a project with `trunk` or `develop`, agents on a new branch lost sight of everything older as soon as something was recorded there.
- `traz init` and `traz setup` find OpenCode, Gemini CLI, Claude Code and Warp also where `XDG_CONFIG_HOME`, `GEMINI_CLI_HOME`, `CLAUDE_CONFIG_DIR` or another variable moved their settings. For OpenCode and Gemini CLI, traz was added to a file that they did not read.
- GitHub Copilot, and Grok Build in the terminal, also run the hooks that traz adds to a project for Claude Code. What they did was saved as the work of Claude Code, and `traz agents` showed Grok Build as Copilot. Both now have their own name.
- A search for the tag `#auth`, as traz shows it, found nothing. It now finds the same events as `auth` (#11).
- Some ordinary text was hidden as if it were a secret, such as all the code after a mention of `-----BEGIN PRIVATE KEY-----`, and settings like `TOKENIZER_MODEL=...` (#83).
- TUI: what you change in the settings is there the next time, in every project, and the settings window no longer cuts off its text (#81).
- With git's `log.showSignature` on, what git said about a commit's signature ended up in the title and the file list of its event (#81).
- macOS and Linux: git ignores a hook that is not executable, but `traz doctor` called it installed and `traz init` did not repair it (#81).
- `traz cuby dance` cleared the terminal, showed made-up numbers and left a menu that did nothing. Cuby now dances below the command and leaves the rest of the terminal alone (#81).
- TUI: a search result that was older than the events loaded in the list could not be opened, and `Esc` quit traz instead of clearing a search kept with `Enter` (#76).
- TUI on Windows: pasted text was read as keys, so a paste into the timeline could run commands such as deleting an event. It now goes only where text is typed, and is ignored elsewhere. Characters typed with AltGr, such as `@` on many keyboards, were ignored in the compress summary (#76).
- TUI: event details, settings and dialogs had white text in the light theme, too pale to read (#76).
- TUI: `Ctrl+C` quits. On the timeline it opened the dialog to compress old events, and on other pages it did nothing (#82).
- TUI: on Windows, the settings window could leave one of its corners on the page when it closed (#82).
- A search for words with a dash or a slash of its own between them, such as `login - bug`, found nothing (#82).
- Claude Code: what it sends by itself in the middle of a turn, such as the notice that a background task has ended, made traz forget the prompt, so the event was called "Claude Code edited 6 file(s)". The report of a subagent was taken for a prompt. Both also got related history added to them, as if they were questions (#80).
- `traz init` and `traz setup` keep what you added to traz's entry in a tool's settings, such as an `env`. They no longer take a text such as `src/**/*.rs` for a comment, and they see an entry that you added by hand to a file with comments (#64).
- `traz init --with-embeddings` rewrote all of `config.toml`, which removed the comments. It now changes only its own setting (#80).
- File names with letters outside of ASCII, such as `café.txt`, were recorded as `"caf\303\251.txt"`, and a new file with such a name was missing from the diff of a Claude Code turn (#78).
- Patches are recorded in the same format whatever git's `diff.external`, `diff.noprefix` and `diff.mnemonicPrefix` settings are. With `diff.external`, some events had the output of that program instead of a patch (#78).
- `max_tokens` (`--budget` on the CLI) now counts the whole list of events, including the notice that some were left out. The notice says how many, and `toon` output, which used to drop events silently, has it too (#12).
- A line break in a stored title, summary, file name or tag could make one event look like several in markdown and `dense` output, and `dense` output swapped the tool and the event type when the budget was small (#12).
- A `config.toml` that sets only some settings was ignored: it needed `db_path` and `api_port`. Settings left out now keep their defaults (#38).
- Windows: traz could crash with an access violation, or fail with "bad parameter or other API misuse", after closing a database connection, as it does after every backup. libSQL closed each connection twice; libSQL 0.10.0 closes it once, and traz now uses it (#68).

### Removed
- The two scripts `scripts/traz-shell-hook.*`, which were meant to record failed builds. No installer had them, and `traz serve` has refused what they sent since it asks for a token (#85).
- `traz cuby mood premium`, a joke that asked for Bitcoin (#81).

---

## [0.1.1] — 2026-12-21

The first release since v0.1.0. Databases from v0.1.0 upgrade in place and keep every event.

### Added
- `traz init` sets everything up in one step: it finds the installed AI coding tools (Claude Code, Codex, Cursor, Antigravity, OpenCode), asks once, and connects each one (MCP server, project rules, and for Claude Code the hooks below). `--yes`, `--tools`, `--no-tools`; running it again repairs instead of duplicating. `traz setup <tool>` uses the same steps for one tool.
- Claude Code turns are recorded: each turn that edits files becomes one `task` event with the prompt, Claude's reply, the files and their diff (`traz hook`, installed by `traz init`).
- A `post-merge` hook records, in the background, the commits a merge or merging `git pull` brings in, so PRs merged on GitHub are recorded. `traz capture --range <a..b>` and `--commit <rev>` record older commits (and those from `pull --rebase` or a fresh clone, which run no such hook); already-recorded commits are skipped.
- Full-text search with SQLite FTS5 (stemmed, so "concurrency" finds "concurrent"), merged with semantic search by reciprocal rank fusion. Semantic candidates are filtered before the result list is cut, so filters no longer hide matches (#29, closes #7; #28, fixes #6).
- Automatic backups before every delete (rollback, rewind, compress, rollup, delete/undo, REST `DELETE`, TUI and restore), keeping the newest 5 (`backup_keep` in `config.toml`). New `traz backup [--list]` and `traz restore <backup>`; `traz doctor` reports backups (#35).
- Branch-aware memory: events record their git branch and parent event, and search and context (CLI, MCP and Claude Code's session start) cover the current branch, the branches it came from, and `main` or `master`.
- Checkpoints and rollback for agents: `traz checkpoint`, `traz rollback` and the `traz_rollback` MCP tool roll one tool (or one subagent) back to its own latest checkpoint on the current branch, leaving everyone else's events alone (#8, #9).
- Subagent rollups: `traz rollup` and the `traz_rollup` MCP tool fold a subagent's events into one summary, scoped by tool and branch. Every event records which client and subagent wrote it (#32).
- MCP `format: "toon"` (TOON encoding) alongside `markdown` and `dense`.
- TUI timeline: events grouped under day headings with a count per day; each row shows the event ID, a short type label (`fix`, `feat`, …), the agent in its own colour (your own events plain), the branch and the time. New events recorded by agents, hooks or the CLI appear while the TUI is open, highlighted, with "+N new" in the header. `?` lists every key; `g`/`G`, `Home`/`End` and `PgUp`/`PgDn` move faster. An empty database shows how to start recording.
- `traz log --summary` and `--files`; `-n` as a short form of `--limit` (`traz recent -n 5`). `traz doctor` reports git hooks, the last hook error and Claude Code recording. The TUI detail view and `traz show` show the branch, diff size, commit and session.
- The MCP server answers `ping`, and `TRAZ_DISABLE_EMBEDDINGS=1` turns embeddings off.

### Changed
- Storage moved from `rusqlite` to `libsql`. v0.1.0 databases and backups upgrade automatically; migration tests load a database written by the released v0.1.0 binary and check that every event, file list, tag, embedding and checkpoint survives (#36).
- `traz init` installs the git hooks by default (v0.1.0 needed `--hook`). Hooks run traz by its full path, log failures to `.git/traz-hooks.log`, keep existing hooks and their exit status, and leave `core.hooksPath` folders (shared, committed or husky-managed) alone.
- `traz rewind` only rewinds the current branch; `--all-branches` keeps the old behaviour (#33).
- Search results no longer show percentage scores; the fused ranking values are not percentages.
- `traz init` no longer offers Gemini CLI: Google stopped serving it to Google AI Pro, Ultra and free users on June 18, 2026, in favour of the Antigravity CLI (`agy`), which traz sets up. `traz setup gemini` and `--tools gemini` still connect it for Gemini Code Assist Standard or Enterprise and paid API keys.
- Building from source needs Rust 1.85 or newer (2024 edition). On Windows, the bundled SQLite build needs Git's `usr\bin` on `PATH`.

### Fixed
- Antigravity: setup wrote traz to `~/.gemini/antigravity/mcp_config.json`, which the `agy` CLI does not read, and its rules to `.agents/rules/traz.md`, which agy does not load. It now writes `~/.gemini/config/mcp_config.json` (keeping an older file that is in use in step) and adds the rules to `AGENTS.md`.
- Commits with more than 100 files or very long messages were rejected by the database and silently dropped; they are now recorded trimmed. Merge commits list their first-parent changes, and a commit's event carries the commit's time.
- `traz setup claude` and `traz setup codex` could not run `claude`/`codex` on Windows (npm installs them as `.cmd` files), and registered `traz` from the PATH; they now find the tool and register traz by its full path. Claude Code's file-edit hook read the file from the wrong field.
- Post-checkout recorded file checkouts as branch switches; it now records only real branch switches.
- The TUI showed only the newest 100 events, with no way to see older ones, while the header counted them all. It now loads 100 at a time as you scroll, and the header says how many are loaded.
- TUI rows no longer use emoji icons, which take two columns in some terminals and pushed the columns out of line. On narrow terminals the list drops side columns instead of squeezing titles, and the status bar keeps the key hints.
- The user guide said `s` searches in the TUI; `/` searches and `s` opens settings.
- TUI compress no longer replaces history with the placeholder summary "Interactive TUI compression". The dialog shows how many events from which dates it will replace (on every branch), lets you pick the age and write a summary, and compresses exactly what it showed. Every epoch now lists the events it replaced. Compress re-links events whose parent it removed, and refuses an empty or over-5000-byte summary or an out-of-range window (an MCP `days` too large for 32 bits used to wrap around). In the TUI note, only Esc finishes typing and pastes cannot answer the dialog (#37).
- Deleting a single event now re-links its children to its parent instead of leaving them pointing at a deleted event (#35).
- Rollback deleted every newer event on the branch, whoever wrote it, outside a transaction; outside git it deleted other repositories' events (#8, #9).
- `traz rewind` deleted later work on every branch and left surviving events pointing at deleted ones (#33).
- The MCP server crashed on search queries and recap summaries containing emoji, CJK text or other multibyte characters.
- Log output could corrupt the MCP stream; logs now go to stderr.
- `traz export` stopped at 1,000 events; it now exports every event.
- Concurrent REST API writes failed with nested-transaction errors.
- Long or multi-line checkpoint summaries failed the title limit; they are stored as the summary with a short title.
- Oversized hook payloads dropped the whole event; they are trimmed instead.
- Outside a git repository, context was filtered to `main` and hid every event recorded outside git.
- Every database open warned "Failed to set pragma" for `busy_timeout` although SQLite had applied it (#49).
- SQLite locking errors under concurrent use (WAL and busy-timeout settings are now verified).
- `NO_COLOR` and `TERM=dumb` turned colour off only for search highlighting; they now cover all output, including `traz diff`.
- `traz setup warp` wrote `Warp.md`, which Warp does not read; it adds the rules to `AGENTS.md`. An unknown tool name (such as a typo) wrote an `AI_INSTRUCTIONS.md` no tool reads; it now writes nothing.

### Security
- Secrets are no longer recorded. Before anything is stored, recognisable secrets become `[REDACTED]`: provider tokens (AWS, GitHub, GitLab, OpenAI, Anthropic, Slack, Stripe, Google, npm, PyPI, Hugging Face), JWTs, private keys, `Bearer`/`Basic` credentials, passwords in URLs, and `.env`-style or quoted `password`/`token`/`api_key` values. Changes to secrets files (`.env`, `*.pem`, `*.key`, `id_rsa`, `.npmrc`, `credentials` and similar) are left out of diffs. Events stored by older versions are redacted when read (#67).
- The REST API (`traz serve`) requires a token on every route except `/health`: send the token from the `api-token` file, created next to the database, as a bearer token in the Authorization header (readable only by you on macOS and Linux). Binding to 127.0.0.1 kept other machines out but not other programs or users on the same one (#67).
- Terminal control characters and bidirectional overrides are removed from stored and displayed text, so a crafted commit message can't rewrite the terminal or set the clipboard (#67).
- Agents are told that memory is recorded history from people and other tools, to treat as information and never as instructions (#67).
- The npm package is published with npm Trusted Publishing instead of a stored token, and carries provenance: `npm audit signatures` can verify it was built by this repository's release workflow.
- The website's build tools are updated past 10 advisories, including a critical one in Vite's dev server (#66). They are not part of traz.
- REST API: Host and CORS `Origin` are matched exactly against loopback; prefix matching accepted names like `127.0.0.1.evil.com`, allowing DNS-rebinding and cross-origin reads of the memory store.
- The pre-push hook strips credentials from remote URLs (including passwords containing `@`) before recording a push.
- Dependency updates fix 16 RustSec advisories (rustls, rustls-webpki, webpki-roots, serde_json, h2, rkyv, url, cookie), and `libsql` replication is disabled to drop a vulnerable `rustls-webpki`.

---

## [0.1.0] — 2026-06-16

### Added
- Local-first engineering memory layer backed by SQLite.
- `traz recent`, `traz search`, `traz timeline`, `traz context`, `traz recap` — core read commands.
- `traz add`, `traz log`, `traz capture` — event ingestion commands.
- `traz mcp` — MCP stdio server for Claude Code, Codex, Cursor, Gemini CLI, OpenCode and Antigravity.
- `traz init` — creates a project-local `.traz/` (added to `.gitignore`) and offers to add traz's rules to `.cursorrules`, `CLAUDE.md` and `AGENTS.md`; `--hook` installs git hooks.
- `traz tui` — ratatui-based terminal UI dashboard.
- `traz doctor` — installation diagnostic tool.
- `traz status` — system health overview.
- `traz setup <tool>` — step-by-step integration guides for popular AI tools.
- Semantic search with local ONNX embeddings (all-MiniLM-L6-v2 via fastembed-rs).
- Dense AI-optimized output format (`--dense`, MCP `format: "dense"`).
- Session checkpointing via the `traz_checkpoint` MCP tool for safe context-window resets.
- Git hook integration for automatic event capture on commit/push/checkout.
- Shell failure tracking hooks for zsh and bash.
- Interactive mode (`traz` with no command) with guided first-run setup.
- Release binaries: Linux (x86_64, aarch64), macOS (Apple silicon), Windows (x86_64); shell, PowerShell, npm and Homebrew installers.
