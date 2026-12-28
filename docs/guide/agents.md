# Coding agents

traz shows what the coding agents on this computer are doing: which ones are at work, on what and for how long, and which one waits for you. It shows them for all your projects at once, and [your agents can see it](#what-your-agents-see), too.

`traz init` connects the agents you have. They then tell traz themselves when a task starts and how it ends. For aider and others that can't, [your shell does it](#agents-without-hooks).

If you set up traz with an older version, run `traz init` once more. **Codex** runs new hooks only after you trust them: type `/hooks` in it.

## The agents page

`traz agents` opens it. In `traz tui`, press `a` on the timeline (or `Tab`) to go there, and `Esc` to go back.

<TerminalScreen name="agents">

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

</TerminalScreen>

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

## On the command line

```bash
traz agents list         # the open chats, and those closed in the last 24 hours
traz agents list --all   # those closed earlier, too
traz agents clear        # remove the completed, failed, stopped and stale ones
```

`list` takes `--json`, for scripts. In a pipe, `traz agents` is `traz agents list`.

## What each tool says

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

## Agents without hooks

Your shell can tell traz when a command starts an agent, and how it ended. `traz setup shell` shows the line that your shell needs. Put it at the end of the file, because what comes after it can replace the prompt that traz uses:

| Shell | Its file | The line |
|---|---|---|
| zsh | `~/.zshrc` | `eval "$(traz shell-hook zsh)"` |
| bash (4.4 or newer) | `~/.bashrc` | `eval "$(traz shell-hook bash)"` |
| fish | `~/.config/fish/config.fish` | `traz shell-hook fish \| source` |
| PowerShell | `$PROFILE` | `traz shell-hook powershell \| Out-String \| Invoke-Expression` |

It knows aider, Amp, Auggie, Cline, Crush, Droid, Gemini CLI, goose, Kilo Code and Qwen Code, besides the tools above. The task is then the command that you typed, and how the program ended decides whether it's completed, failed or stopped. A program that ran for less than 10 seconds isn't kept.

Your shell never waits for traz, and other commands are not looked at. Delete the line to undo it.

## What your agents see

Agents that are connected over MCP can ask traz who else is at work in the project, with [`traz_active`](../MCP_INTEGRATION.md#agents-at-work). Claude Code is told so with each prompt while others are at work. So two agents can keep out of each other's files. You can also ask: "What are my other agents doing?"

They only see the tasks in the same project, and of the others how many there are.

## Good to know

- **What is kept:** the agent, its folder, project and branch, its process, the status with its times, the first line of the task (160 characters at most, with secrets replaced by `[REDACTED]`) and the names of up to 20 changed files. Replies and code are not kept.
- **Only in your traz projects:** in a folder without a traz memory, the page shows that an agent works there, but not on what.
- **For a week:** traz forgets a closed chat after 7 days, and keeps 200 of them at most. They are in `live.db` in the [folder of the shared database](./settings.md#where-your-timeline-lives), and not part of the timeline, its backups or its safety copies.
- **To turn it off,** run `traz agents off`. That forgets everything, and the hooks in your tools do nothing from then on. `traz agents on` turns it on again. For a single project, write `live_agents = false` in its `.traz/config.toml`.
- **To remove the hooks as well,** delete the entries with `traz hook` in them. They are in `.claude/settings.local.json` in the project (Claude Code; the ones there also record your work), `~/.codex/hooks.json`, `~/.cursor/hooks.json` (the app of Grok Build) and `~/.gemini/config/hooks.json` (Antigravity). These files hold nothing else: `~/.grok/hooks/traz.json` (Grok Build in the terminal), `~/.copilot/hooks/traz.json`, `~/.kiro/hooks/traz.json` and `~/.config/opencode/plugins/traz.js`.
