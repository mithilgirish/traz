# Context memory for AI coding agents

An AI coding agent can read your code. It can't read what happened to it: what you tried last week, why you chose SQLite, or what is still broken. Context memory keeps that outside of the chat, and gives each new chat the part that it needs.

## Why an agent forgets

A model works with what is in its context window: your messages, the files it opened, and the output of its commands. When the window is full, the older part is shortened to a summary. When the chat ends, all of it is gone.

A bigger window doesn't change that. It holds a longer chat, but the next one still starts empty, and everything in the window costs tokens again with each answer.

## Where context can live

| | What it holds | How long it lasts |
|---|---|---|
| Context window | This chat | Until the chat ends |
| Rules file, such as `CLAUDE.md` or `AGENTS.md` | How to work in the project | Until you edit it |
| Context memory | What was done, why, and what is next | As long as the project |

They need each other. The rules file tells the agent to look into the memory, and what it finds there goes into the window.

## What to look for

- **It fills itself.** A memory that you have to write by hand is out of date after a week.
- **It gives a little at a time.** An agent needs a short start and a search, not the whole history.
- **It says where something comes from:** which commit, which branch, who wrote it and when. Then the agent can check it against the code.
- **It isn't tied to one tool.** You may use another one next month, or two at once.
- **It belongs to you.** You can read it, search it and delete from it, and you know where it is stored.

## How traz does it

traz is a context memory for developers. It is a timeline of your project in one file on your computer, and your AI tools read it over the Model Context Protocol (MCP).

- **It [records](./guide/recording.md)** your git commits, the work of Claude Code, and what other agents save.
- **A new chat calls `traz_boot`** and learns where things stand: the last checkpoint, the latest work, and who else is in the project.
- **For the rest it searches,** [by words or by meaning](./guide/search.md), and gets short answers that name the event, so it can open the one that matters.
- **Before a chat gets too long,** the agent saves a checkpoint, and you go on in a fresh one.

[MCP integration](./MCP_INTEGRATION.md) lists all the tools an agent gets, and [Why traz](./why-traz.md) compares it with the built-in memory of AI tools and with other memory servers.

## Context for a chat without MCP

Some chats can't start an MCP server, such as one in the browser. `traz context` prints the memory as Markdown, for you to paste:

```bash
traz context --query "token refresh"
```

There is [more about it](./guide/commands.md#context-for-an-ai-chat) on the page about commands.

## Try it

[Install traz](./QUICKSTART.md), run `traz init` in a project, and work as usual for a day. Then open a new chat and ask: "What was I working on?"
