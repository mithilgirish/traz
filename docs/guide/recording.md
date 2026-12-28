# What gets recorded

traz keeps a timeline of your project: what you committed, what your AI agents did, and what you decided. `traz recent` and `traz tui` show it.

## Events

The timeline is made of **events**. Each event has:

- **tool**: what recorded it, such as `git`, `claude-code`, `codex` or `cli`
- **type**: what kind of event it is, such as `commit`, `bug_fix`, `refactor` or `decision`
- **title**: one line saying what happened
- **summary** (optional): the reasoning or detail
- **files** (optional): the files it touched
- **diff** (optional): the patch
- **timestamp**: when it happened
- **branch** and **owner**: the git branch it was written on, and which tool (and subagent) wrote it

## Recorded for you

After `traz init`, these are recorded without you doing anything:

| Source | Recorded as | What it holds |
|---|---|---|
| A commit (`git commit`) | `commit` by `git` | The commit message, author, branch, changed files and diff, at the commit's time |
| A merge, or a `git pull` that merges | One `commit` per new commit | The same, for every commit it brought in, recorded in the background so the pull is not held up: PRs merged on GitHub appear after your next pull. A commit already recorded is skipped |
| A Claude Code turn that edits files | `task` by `claude-code` | Your prompt as the title, Claude's final reply as the summary, the edited files and their diff. Turns that only answer questions are not recorded, but you can [save those prompts too](./prompts.md) |
| An agent calling `traz_add` | What the agent chose | The title, summary and files it passed (the project rules ask for all three) |
| Branch switches and pushes | `branch_switch`, `pre_push` | Where you switched from and to; what was pushed |

The git hooks never stop git, and keep your own hooks' results: if traz fails, the error goes to `.git/traz-hooks.log` and `traz doctor` shows the last one. Recording a commit takes a fraction of a second; a pull's commits are recorded in the background. If you have a hook that is not a shell script, but written in Python or Node for example, traz leaves it alone, and `traz setup git` shows what to run in it. traz records a push only if your own `pre-push` hook allows it, so its part comes last there: if that hook ends early with `exit 0` or `exec`, the push is not recorded, and `traz init` and `traz doctor` say so.

Some changes run no hook that sees the new commits: `git pull --rebase` (or `pull.rebase = true`), the first pull into an empty clone, and `git clone` itself. PRs that GitHub rebases or squashes get new commit hashes, so they are recorded as new commits. If git is set to use a shared hooks folder (`core.hooksPath`, as with husky), traz does not install its hooks there; it tells you what to add instead.

To record commits the hooks did not see (say, everything merged this week), run:

```bash
traz capture --range main~30..main   # commits already recorded are skipped
traz capture --commit a1b2c3d        # one commit
```

## Record something yourself

```bash
traz log "Chose Redis over Memcached because we need persistence"
traz log "Use Redis for the cache" \
  --summary "Memcached loses data on restart; we need persistence for sessions." \
  --files src/cache.rs,config/redis.toml
traz log "Login loop fixed" --type bug_fix --diff   # attaches your uncommitted diff
```

For a rough note, an idea or a to-do that isn't part of the project's history, write an [internal note](./notes.md) instead.

`traz add` takes every field (`--tool`, `--event-type`, `--title`, `--summary`, `--files`, `--tags`, `--session`, `--metadata`, `--diff`) for scripts. `--agent-id <ID>` says which subagent of the tool did the work, and `traz recent`, `context`, `search` and `recap` take `--tool` and `--agent-id` to show only one agent's events. `--supersedes <ID>` says which earlier event the new one replaces, and `traz show` names it for both.

`traz capture` records the latest git commit; the git hooks from `traz init` run it for you. `traz capture --range main~30..main` and `--commit <rev>` record commits the hooks did not see.
