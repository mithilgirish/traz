# Saved prompts

traz can save every prompt you give Claude Code, so that you can look up later what you asked and what came of it. The timeline alone can't tell you that, because it holds a prompt only if Claude edited files for it.

## Turn it on

This is off until you say yes. `traz init` asks once when it connects Claude Code, and you can change it at any time:

```bash
traz prompts on
traz prompts off                    # stops saving; the saved ones stay
```

## What is saved

Every prompt has a number, such as `p12`, and comes with:

- **What you wrote**, up to about 2,000 characters, and the start of each text you pasted.
- **The start of the reply**, up to 600 characters. When Claude goes on by itself after that, for example because a background task has ended, its latest reply is added below `[later]`. Of the replies before that one, the longest is kept.
- **Where you were:** the git branch and commit, and the chat.
- **What changed:** the files that Claude edited, and the event that holds the change.

## Look one up

```bash
traz prompts                        # the latest 20
traz prompts search redis cache     # all of these words: in the prompt, the reply, the branch or a file name
traz prompts show p12               # a whole prompt with its reply, and which ones came before and after it
traz prompts delete p12 p13         # for good, after asking; --all deletes all of them
```

`traz prompts list -n 100` lists more of them, and `search` takes `-n` as well. `list`, `search` and `show` take `--json`, for scripts. `traz show p12` shows a prompt, too.

## Good to know

- Saved prompts are in the same database as the timeline, but they are not part of it. Searching the timeline doesn't find them, Claude doesn't get them as context, and rewinding, rolling back or compressing never touches them.
- While they are saved, AI tools connected over MCP can read them, and are told to do so only when you ask: "What did I ask about Redis last week?" Restart an AI tool that is open after you turn this on or off.
- A prompt is saved when you send it. If you stop Claude in the middle, the prompt stays, without a reply and with the files edited until then. If you write again while Claude is still working, the reply goes to the last prompt, and each prompt gets the files that Claude edited after it.
- What Claude Code sends by itself, for example when a background task has ended, is not saved as a prompt.
- Secrets are replaced with `[REDACTED]` in prompts and replies as well (see [Privacy and security](./privacy.md)).
- Deleting a prompt doesn't delete the event of its turn, which can hold the prompt and the reply, too. `traz prompts delete` names these events, and `traz delete <id>` deletes one.
- Backups and safety copies hold the prompts, too. Deleting a prompt doesn't remove it from copies taken before, and restoring one of those brings it back.
- So far, only the hooks of Claude Code tell traz about prompts. GitHub Copilot and Grok Build in the terminal can run them, too, in a project where you connected Claude Code. Their prompts are then saved under their own names.
