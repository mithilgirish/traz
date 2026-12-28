# Settings

Everything works without settings. This page is for when you want something else.

## Where your timeline lives

`traz init` creates `.traz/traz.db` in your project. traz uses the nearest `.traz/traz.db` in the current folder or any parent folder, so each project keeps its own timeline.

In a folder of a git repository, `traz init` sets up the whole repository, because the git hooks use its memory. To give a part of a repository a memory of its own, run `traz init --here` in that part. The commits still go to the memory of the repository, or to the shared one below if the repository has none: `traz init --here` tells you which.

Outside a project, traz uses a shared database in your system's data folder:

| System | Path |
|---|---|
| Linux | `~/.local/share/traz/traz.db` |
| macOS | `~/Library/Application Support/traz/traz.db` |
| Windows | `%APPDATA%\traz\traz.db` |

## Change a setting

- `TRAZ_DB=/path/to/traz.db` uses that database instead.
- `TRAZ_PORT=7474` changes the port `traz serve` listens on (default `4000`). So does `traz serve --port 7474`.
- `TRAZ_SAFETY_DIR=/another/folder` is where the [safety copies](./backups.md#safety-copies) go. It has to be a full path.
- `TRAZ_LIVE_DB=/another/folder/live.db` is the file that holds what your [coding agents](./agents.md) are doing. It has to be a full path.
- `TRAZ_CLIENT_NAME=claude` sets the name `traz mcp` records as the author of every event it writes, instead of the name the MCP client reports. `traz_rollback` and `traz_rollup` need a client name: set this for clients that send none. See [Event ownership](../MCP_INTEGRATION.md#event-ownership).
- `TRAZ_DISABLE_EMBEDDINGS=1` turns embeddings off, for example in CI.
- `TRAZ_ASCII`, `TRAZ_COLORS`, `NO_COLOR` and `FORCE_HYPERLINK` change [what traz shows in your terminal](#colours-symbols-and-links).

A `config.toml` next to the database holds the same settings:

```toml
api_port = 4000
embeddings_enabled = false   # true after --with-embeddings
backup_keep = 5               # automatic backups to keep; 0 turns them off
safety_copies = 3             # days of safety copies to keep outside of the project; 0 turns them off
confirm_above = 20            # AI tools must confirm deleting more events than this
save_prompts = false          # true saves the prompts you give Claude Code
secret_patterns = []          # regular expressions for secrets that only you know
live_agents = true            # false doesn't keep what coding agents do in this project
main_branch = "trunk"         # the branch that others start from, if traz cannot know it (see below)
git_hooks = true              # false (after traz init --no-hooks) if you don't want them, so that nothing says they are missing
cuby_name = "Cosmo"           # the name of this project's Cuby, if you gave it one
cuby_color = "blue"           # its colour: blue, peach, green, mauve, pink or teal
```

Every setting is optional, and those you leave out keep their defaults.

A new branch has the memory of the main one, too. That is `main` or `master`, and also the one that the remote of your repository names, such as `trunk` or `develop`. `traz doctor` shows which one it is.

Git knows that name in a repository that you cloned. In one that you started with `git init` and pushed later, or cloned with `--bare`, it can be missing. Then set `main_branch`, or let git ask the remote with `git remote set-head origin --auto`, which does not work in a bare one.

What you change in the settings window of `traz tui` (press `s`) counts for all your projects. traz remembers it in `tui.toml`, in the folder of the shared database (see the table above):

```toml
theme = "dark"                # or "light", or "custom" for the colours in theme.json
timeline_line = true          # the line that connects the events of a day
event_ids = true              # the number in front of each event
cuby = true                   # Cuby in the header, and its room
```

`theme.json` is in the same folder, and traz writes one to start from when you choose the custom theme. A project can have its own in `.traz/theme.json`.

## Tab completion

The Tab key can complete traz's commands and options: `traz se` becomes `traz search`, and `traz recent --` shows what else you can add. Put the line of your shell at the end of its file, and open a new terminal:

| Shell | Its file | The line |
|---|---|---|
| zsh | `~/.zshrc` | `eval "$(traz completions zsh)"` |
| bash | `~/.bashrc` | `eval "$(traz completions bash)"` |
| fish | `~/.config/fish/config.fish` | `traz completions fish \| source` |
| PowerShell | `$PROFILE` | `traz completions powershell \| Out-String \| Invoke-Expression` |

`traz completions` shows the same table. In zsh, bash and fish, the Tab key also knows some values, such as the names of tools after `traz setup`. Delete the line to undo it.

If PowerShell says that running scripts is disabled, it does not read `$PROFILE`. `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned` allows your own scripts.

## Colours, symbols and links

traz looks at the terminal it runs in and uses what that can show. In a pipe or a file, there is only text. `traz doctor` says what traz uses in your terminal, and which variable decided it. If it guesses wrong, these environment variables change it:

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
