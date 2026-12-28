# Internal notes

traz has a place for rough notes: ideas, to-dos, and things you don't want to forget. It works like the notes app on a phone. A note has a title and, if you want, text below it, and you can have as many as you like. You and your AI tools can both read and write them.

Every note has a number: `n1`, `n2`, `n3` and so on. Use it to point to a note. Tell an agent "do n3", or write "see n3" in another note.

Notes are in the same database as the timeline, but they are not part of it. Searching the timeline doesn't find them, and rewinding, rolling back or compressing it never touches them.

## The notes page

`traz notes` opens it. In `traz tui`, press `n` (or `Tab`) to go there, and `Esc` to go back.

<TerminalScreen name="notes">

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

</TerminalScreen>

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

## Writing a note

The first line is the title. Everything is saved by itself, and `Esc` saves and closes the note.

- `Enter` in a list starts the next item, and `Tab` and `Shift+Tab` move an item in and out.
- `Ctrl+T` turns a line into a checkbox, then ticks and unticks it.
- `Ctrl+Z` and `Ctrl+Y` undo and redo.
- Notes that an agent or another terminal writes appear on the page while it is open. If somebody changes the text you are writing in, neither text is lost: theirs stays, and yours becomes a new note.

## From the command line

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

## With your AI tools

Tools connected over MCP can use your notes, and are told to do so only when you ask:

- "Note down that the login test is flaky on Windows": the agent writes a note and tells you its number.
- "What is still open in my notes?": it lists them.
- "Do n3": it reads the note, does what it says, and marks it as done.

An agent can't delete a note, and can't replace a text that it hasn't read. The notes page shows who wrote what. See [MCP Integration](../MCP_INTEGRATION.md#internal-notes) for the details.

## Good to know

- A title can have 120 characters, and the text 20,000.
- Secrets are replaced with `[REDACTED]` in notes as well (see [Privacy and security](./privacy.md)).
- A deleted note can be brought back for 30 days. To delete it for good at once, press `d` on it among the deleted notes, or run `traz notes delete n3 --forever`. Backups taken before that still have it.
- Backups hold the notes, too. See [Backups and restoring](./backups.md#backups-and-restoring) for what a restore does with them.
- `traz export`, `traz import` and the REST API are for events only.
