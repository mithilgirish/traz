# The terminal UI

```bash
traz tui
```

It has four pages: the timeline, your [internal notes](./notes.md), your [coding agents](./agents.md) and [Cuby's room](./cuby.md#cubys-room). `Tab` turns to the next one, and `?` shows every key.

## Reading the timeline

Events are grouped under day headings ("Today", "Yesterday", "Mon, Dec 14") with how many events each day has. Each row shows:

<TerminalScreen name="timeline">

```
 Today  7 events
▍#27 ├● refactor   Move the prices to one module              claude-code  feat/cart  9m ago
 #26 ├● test       Cover the token refresh                    codex        main       26m ago
 Yesterday  5 events
 #20 ├◆ checkpoint Login works, the token refresh does not    claude-code  main       15:03
```

</TerminalScreen>

- **`#27`**: the event ID, the one `traz show`, `traz diff` and `traz rewind` take.
- **The node**: `●` an event, `◆` a checkpoint, `■` a compressed summary. Its colour is the agent that wrote it; each agent keeps its colour, and events you wrote yourself (`cli`, `git`) are plain.
- **The type**, shortened: `fix`, `feat`, `refactor`, `decision`, `test` and so on. `revert` and `build fail` are red; `checkpoint` and `summary` are yellow.
- **The title, the agent, the branch and the time**: minutes ago within the last hour, otherwise the time of day. Narrow terminals drop the branch, then the agent, then the type, so the title always has room.

The newest 100 events are loaded first; the header says how many of the total are loaded, and moving past the last one loads the next 100. **New events appear while traz is open**: events agents, hooks or the CLI record show up within a couple of seconds, their IDs highlighted green for a few seconds, and Cuby says in the header who wrote them. The selected event stays selected.

## Navigation

- **`?`**: Show every key. Press `?` or `Esc` to close it.
- **`k` / `Up Arrow`**: Move up the timeline.
- **`j` / `Down Arrow`**: Move down the timeline.
- **`g` / `G`** (or `Home` / `End`): Jump to the newest or the last loaded event.
- **`PgUp` / `PgDn`**: Move ten events at a time.
- **`Tab`** (`Shift+Tab` goes back): Turn to the next page: the timeline, the [internal notes](./notes.md), the [coding agents](./agents.md) and [Cuby's room](./cuby.md#cubys-room). `n` goes to the notes, and `a` to the agents.
- **`q` / `Esc`**: Quit the TUI. `Ctrl+C` does, too.

## Actions

- **`Enter`**: Open the Detail View to see the full reasoning, summary, and affected files for an event.
- **`d`**: View the full source code `diff` (if the AI tool attached one).
- **`/`**: Search by meaning and keywords. Results update as you type; `Enter` keeps them and `Esc` clears the search.
- **`s`** (or `,`): Settings: theme, the timeline line, event IDs and Cuby. traz [remembers them](./settings.md#change-a-setting) for every project.
- **`c`**: Compress old events into one summary event. The dialog says how many events from which dates will be replaced, on every branch. **`←`/`→`** change the age (1, 3, 7, 14, 30, 60, 90, 180 or 365 days; 14 to start) and **`e`** lets you write your own summary (up to 500 characters), which goes above the generated list of the compressed events; without one, the list alone is the summary. While you type, every key is text: press **`Esc`** to finish (Enter and pasted line breaks become spaces, so a pasted "yes" cannot confirm the dialog). Confirming compresses exactly the events the dialog showed. If that changes while it is open, nothing is compressed and the dialog shows the new count to confirm again. A backup is taken first.
- **`u`**: Delete the selected event, after confirming. A backup is taken first (see [Backups and Restoring](./backups.md#backups-and-restoring)).
- **`r`**: Rewind the current git branch to the selected event, after confirming. The dialog names the branch and how many later events it will delete, and confirming deletes exactly those events. If anything on the branch changes while the dialog is open (for example an AI tool records a new event), nothing is deleted and the dialog shows the updated list to confirm again. Other branches are kept. The selected event must be on the current branch, and the rewind is refused if git cannot tell which branch that is. The TUI has no all-branches rewind; use `traz rewind <id> --all-branches`.

## Cuby in the header

The logo has a face. It shows at a glance how traz is doing:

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
