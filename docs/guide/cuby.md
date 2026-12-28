# Cuby

traz comes with Cuby, a small terminal pet that reacts to your timeline. It also lives [in the header](./terminal-ui.md#cuby-in-the-header) of `traz tui`, and in a room of its own.

<a id="cubys-room"></a>

## Cuby's room

<TerminalScreen name="cuby" />

`traz cuby play` opens it, and in `traz tui` it is the last page (`Shift+Tab`). It shows what your project did:

| In the room | What it stands for |
|---|---|
| A book on the shelf | A decision |
| A firefly in the jar | A bug that was fixed |
| The plant | It grows with the features |
| The board | Your open [notes](./notes.md) |
| The laptop | It is on while Claude Code works |

Walk with `←` and `→`, and press `Enter` to see what a thing stands for, for example every bug that was fixed. A new project starts with an empty room and a small Cuby.

**It is live.** While Claude Code works, Cuby types along and says which files it has edited so far. When something is saved, by any tool, it flies to its place. And when you come back, Cuby says what happened: “While you were away, Codex fixed 2 bugs.” The room also fits in a small window beside your AI tool; you then see the part of it around Cuby.

| Key | What it does |
|---|---|
| `←` `→` | Walk to the next thing |
| `Enter` | Show what it stands for |
| `a` | Ask Cuby: find something in the timeline |
| `f` | Feed Cuby: save a note to the timeline |
| `b` | Save a [backup](./backups.md#backups-and-restoring) |
| `p` | Pet Cuby, which then tells you something about the project |
| `r` `c` | Give it another name, or another colour |
| `↑` `↓` | Select one of the memories below the room; `Enter` opens it |
| `?` | Show every key |

Every number is counted from your timeline, and Cuby needs no care. What counts is the type of an event: `decision`, `bug_fix` or `feature`. A commit counts by its message: `fix: …` and `Fixed …` are a bug, `feat: …` is a feature. If a tool saved the same kind of work within three hours of the commit, the two count once.

Each project has its own Cuby, with a name and a colour that you can change. To know what is new since your last visit, traz keeps the time of it in `cuby.json` next to the database. Like everything else, it stays on your computer. If you don't want the room, press `s` and turn Cuby off.

## On the command line

```bash
traz cuby status                       # Cuby's mood and memory
traz cuby ask "memory leak"            # Cuby searches the timeline for you
traz cuby feed "Fixed login bug"       # records a note, and Cuby is happy about it
traz cuby talk                         # a line from Cuby
traz cuby pet | sing | dance           # just for fun
```
