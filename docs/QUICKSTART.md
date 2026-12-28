# Quickstart

Install traz, set it up in a project, and see your AI tool pick up where you left off. It takes a few minutes, and most of that is the installation.

You need a project, preferably in git, and one or more of the [AI coding tools that traz connects](./MCP_INTEGRATION.md#connect-your-tool). You don't need an account.

---

## Step 1: Install

::: code-group

```bash [macOS and Linux]
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/mithilgirish/traz/releases/latest/download/traz-installer.sh | sh
```

```powershell [Windows]
irm https://github.com/mithilgirish/traz/releases/latest/download/traz-installer.ps1 | iex
```

```bash [npm]
npm install -g @traz-dev/traz
```

```bash [Homebrew]
brew install mithilgirish/traz/traz
```

```bash [Cargo]
# Builds from source; needs a Rust toolchain
cargo install --git https://github.com/mithilgirish/traz.git --tag v0.1.2 traz
```

:::

Then open a new terminal and check that it works:

```bash
traz --version
```

There are ready-made programs for Windows (x86-64), macOS (Apple silicon) and Linux (x86-64 and ARM). On an Intel Mac, build it with Cargo.

::: details Building from source on Windows
Put the `usr\bin` folder of Git for Windows on your `PATH` first, for example `C:\Program Files\Git\usr\bin`. The build of SQLite (`libsql-ffi`) runs `cp`, and fails without it. The other ways to install don't need this.
:::

---

## Step 2: Set up your project

Go to your project and run:

```bash
cd my-project
traz init
```

It asks one question about your AI tools, and one about [saving your prompts](./guide/prompts.md) if you use Claude Code. The result looks like this:

```console
$ traz init
  ✓ Traz initialized
  ✓ Git hooks installed in .git/hooks: commits, merges and pulls (including PRs
    merged on GitHub), branch switches and pushes are recorded.

  Connect traz to Claude Code and Codex? [Y/n] y

  ✓ Claude Code  MCP server added, work recording hooks added, live status hooks added, CLAUDE.md added
  ✓ Codex        MCP server added, live status hooks added, AGENTS.md added

  Next
  1. Restart Claude Code and Codex, so that they load traz.
  2. Run `traz capture --range HEAD~20..HEAD` to add your last 20 commits, so that
     your AI tools know about them.
```

**What it changed:**

| Where | What | Why |
|---|---|---|
| `.traz/` | The timeline, a SQLite database. It is added to `.gitignore` | Your project's memory, on your computer only |
| `.git/hooks/` | A few lines in four git hooks. Hooks you already have keep working | Records commits with their diff, the commits that a merging `git pull` brings in, branch switches and pushes |
| The settings of each AI tool | The MCP server `traz` | The tool can read and write the timeline |
| `CLAUDE.md`, `AGENTS.md` | A few rules | They tell the agent when to do that |
| The hooks of each AI tool | `traz hook` | They tell traz [what the agent is doing](./guide/agents.md). Those of Claude Code also record every turn that edits files |

Running `traz init` again is safe: it repairs what's missing and changes nothing else.

::: details Choose what it does
```bash
traz init --tools claude,codex   # only these tools
traz init --no-tools             # no AI tools
traz init --no-hooks             # no git hooks
traz init --yes                  # ask nothing, for scripts
traz init --with-embeddings      # also search by meaning, with a local model of about 90 MB
```

To connect one tool later, run `traz setup <tool>` with `claude`, `codex`, `grok` (Grok Build, formerly Cursor), `agy` (Antigravity), `opencode`, `copilot`, `kiro` or `warp`. For Gemini CLI on a paid plan, it is `gemini`.
:::

---

## Step 3: Follow what "Next" says

1. **Restart your AI tools,** so that they start traz.
2. **Add your last commits** with the command that `traz init` shows. Without it, the timeline starts empty.
3. **If you use Codex,** type `/hooks` in it and trust the hooks of traz. It doesn't run new hooks before that.

Then check that everything is connected:

```bash
traz doctor
```

It lists what there is to do at the end. If there is nothing, you're set.

---

## Step 4: See it work

Open a new chat in your AI tool and ask:

> What was I working on?

The agent calls `traz_boot` and answers from your timeline. Now let it change something, commit, and look at the timeline yourself:

```bash
traz recent
```

Each line is an event: a commit, a turn of Claude Code, or something that an agent recorded. `traz show <ID>` shows all of it, and `traz diff <ID>` the code.

---

## Step 5: Hand the work over

This is what traz is for. Open a **different** AI tool in the same project, and ask it the same question. It never saw the first chat, but it knows what happened.

Before a chat gets too long, tell the agent to save a checkpoint. It writes down where you are and what is left, and the next chat starts from there. [Shared memory](./SHARED_MEMORY.md) says more about it.

---

## A day with traz

You don't have to do anything for the timeline to grow. These are useful to know:

```bash
traz recap                             # what happened in the last 24 hours
traz search "token refresh"            # find a fix or a decision again
traz log "Sessions stay in SQLite"     # record a decision yourself
traz note "Try it on a phone"          # an idea or a to-do for later
traz agents                            # what your coding agents are doing right now
traz tui                               # all of it, with a few keys
```

You can also ask your agent: "Did we fix something like this before?", "Note that down for later", or "Do n3".

With [one line in the settings of your shell](./guide/settings.md#tab-completion), the Tab key completes these commands.

---

## Update

Install traz again the way you did before. Your memory stays, and is upgraded the first time traz opens it. Then run `traz init` once in each of your projects: new versions can have new hooks. [What's new](./releases.md) lists the changes of each release.

---

## Remove traz

To stop using it in a project, delete:

- the `.traz/` folder, which holds the memory and its backups,
- the lines from `# >>> traz` to `# <<< traz` in the files in `.git/hooks/`,
- the traz rules in `CLAUDE.md` and `AGENTS.md`.

[Safety copies](./guide/backups.md#safety-copies) of the memory stay in your user data folder until you delete them. The hooks that tell traz about your agents are listed under [Coding agents](./guide/agents.md#good-to-know). To remove traz altogether, take the MCP server `traz` out of the settings of each AI tool, too, and uninstall it the way you installed it.

---

## If something doesn't work

`traz doctor` checks the database, your git hooks, your AI tools and the backups, and says what to do. [Troubleshooting](./guide/troubleshooting.md) explains what it finds.

## Next

- [Documentation](./USER_GUIDE.md): everything traz can do
- [Agent integration](./AGENT_INTEGRATION.md): get more out of each AI tool
- [Privacy and security](./guide/privacy.md): what is stored, and what is hidden
