# Why traz

Your AI coding tools start each chat knowing the code, but not what happened to it. Some of them now have a [memory between chats](./context-memory.md), each one for itself.

traz is one memory for the project. It is a timeline of what was done, by you and by your agents, and every tool can read it. So can you.

## What makes it different

- **It belongs to the project, not to a tool.** You can fix a bug with Claude Code, go on in Codex, and come back a week later in Grok Build. All of them read the same timeline.
- **It records what happened, not only what an agent thought was worth noting.** Every commit is there with its files and diff, whoever wrote the code. So is each Claude Code turn that edits files.
- **It knows about branches and authors.** Each event says when it happened, on which branch, and which tool or subagent wrote it. So an agent gets the context of your branch, and you can take back the notes of one tool without touching the others.
- **It is for you, too.** Search it, browse it in the [terminal](./guide/terminal-ui.md), and see [what your agents are doing](./guide/agents.md) right now.
- **It is one program and one file.** There is no account, no cloud and no telemetry, and nothing has to run in the background. traz sends your timeline nowhere, and calls no AI model to summarise it. Your AI tools send what they read to their own provider, [as they do with your code](./guide/privacy.md).

## Compared with what you may have

This is as of December 2026. All of these projects move fast, so look at their own pages, too.

### CLAUDE.md and AGENTS.md

These files tell an agent how to work in your project. You write them, and every chat starts with them. Keep them: traz adds a few lines of its own there. What they don't tell is what happened yesterday, and nobody wants to write that down by hand.

### The memory of Claude Code

[Claude Code](https://code.claude.com/docs/en/memory) writes notes for itself: about you, your feedback, the project, and where to find things. It is on by default, and each repository has its own notes. It leaves out what the code or the git history already says.

The two go well together. Claude's notes are about how to work with you. The timeline of traz says what was done, with the diff, and your other tools can read it as well.

### The memories of Codex

[Codex](https://learn.chatgpt.com/docs/customization/memories) can turn what was useful in earlier chats into files in its own folder on your computer. This is off until you turn it on. As with Claude Code, it is a memory of Codex for Codex, and traz fits beside it.

### Other memory servers

There are several good ones, and some also record by themselves and keep everything on your computer. They have different ideas of what a memory is:

| | What it keeps | What it needs |
|---|---|---|
| traz | A timeline of commits, agent work and decisions, with branches | One program, nothing in the background |
| [claude-mem](https://github.com/thedotmack/claude-mem) | What happened in your sessions, compressed by AI | A background worker with Bun |
| [agentmemory](https://github.com/rohitg00/agentmemory) | What many different agents do, with a viewer in the browser | Node.js and a background server |
| [Memorix](https://github.com/AVIDS2/memorix) | What agents do, and memories made from git commits | Node.js |
| [Basic Memory](https://github.com/basicmachines-co/basic-memory) | Notes in Markdown files that you and your AI write | Python |

Do you want a knowledge base in Markdown? Basic Memory is made for that. Do you want AI to summarise every session? claude-mem does. traz is for you if you want the history of the project itself, exact and searchable, in every tool.

## When you don't need it

- You use one AI tool for small tasks, and each chat stands on its own.
- The memory that your tool has already knows what you need.
- You want to share a memory with a team or between computers. The memory of traz is on one computer. You can move it with [`traz export`](./guide/all-commands.md#traz-export) and `traz import`, but nothing keeps two of them in step.

## What it can't do

- **Not every tool is recorded as closely as Claude Code.** From the others, traz has your commits and what the agent records with `traz_add`. The rules from `traz init` ask it to do that, but it can forget to.
- **It can't recognise every secret.** It hides [the kinds that it knows](./guide/privacy.md) and leaves out files such as `.env`. A password in plain words looks like any other word, unless you add a pattern for it.

## What it costs

- **Tokens:** an agent catches up with about 400 tokens. A search returns about 2,000 at most, unless it asks for more.
- **Time:** in a timeline with 10,000 events, an AI tool gets its search results in 11 to 33 milliseconds. [Performance](./PERFORMANCE.md) has all the numbers, and how they are measured.
- **Money:** nothing. traz is open source, under the MIT license.

[Set it up in a few minutes](./QUICKSTART.md), and see if your next chat knows more.
