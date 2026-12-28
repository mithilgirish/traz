// What is worth knowing about each release, for people who don't read the whole list.
// That list is in CHANGELOG.md. `screen` is a picture of `traz tui` (TerminalScreen.vue).

export const highlights = {
  '0.1.2': [
    {
      title: 'See what your coding agents are doing',
      text: '`traz agents` shows every coding agent on this computer, in all your projects: what it works on, for how long, whether it is done, and which one waits for you. If one crashed, the page says so.',
      link: '/guide/agents',
      screen: 'agents',
    },
    {
      title: 'A new chat knows where things stand',
      text: 'With one call, `traz_boot`, an agent learns whether its files are behind the remote branch, who else is at work, where the last checkpoint is and what was done last. That takes about 400 tokens. `traz boot` shows you the same.',
      link: '/MCP_INTEGRATION#the-start-of-a-chat',
    },
    {
      title: 'Notes that you and your agents share',
      text: 'Ideas and to-dos have a place of their own, apart from the timeline. Each has a number, so you can say “do n3” in any AI tool. Write one with `traz note`, or on a page with a simple editor.',
      link: '/guide/notes',
      screen: 'notes',
    },
    {
      title: 'Your project as a room',
      text: 'In Cuby’s room, every decision is a book, every fixed bug a firefly, and the features make a plant grow. While Claude Code works, Cuby types along.',
      link: '/guide/cuby',
      screen: 'cuby',
    },
    {
      title: 'Secrets from older versions can go',
      text: '`traz scrub` removes the secrets that an older traz stored, from the database, its backups and its safety copies. traz also recognises the keys of over 50 more services, and patterns of your own.',
      link: '/guide/privacy#removing-stored-secrets',
    },
    {
      title: 'A copy outside of the project',
      text: '`git clean -xdf` deletes a project’s memory with all its backups. traz now keeps a daily copy in your user data folder, and `traz init` offers to bring a lost memory back.',
      link: '/guide/backups#safety-copies',
    },
    {
      title: 'Look up what you asked Claude Code',
      text: 'If you turn it on, traz saves every prompt with the start of the reply and the files that changed. `traz prompts search` finds them again.',
      link: '/guide/prompts',
    },
    {
      title: 'Nothing is deleted without a question',
      text: 'Every command that deletes events lists them and asks first. AI tools can do a dry run, and have to confirm when it is more than 20 events.',
      link: '/guide/deleting',
    },
    {
      title: 'More tools, less to set up',
      text: 'GitHub Copilot, Kiro and Warp are connected by `traz init`, too. In a new project, type `traz` and answer one question.',
      link: '/QUICKSTART',
    },
  ],
  '0.1.1': [
    {
      title: 'One command to set up',
      text: '`traz init` finds your AI coding tools, asks once, and connects each of them.',
      link: '/QUICKSTART',
    },
    {
      title: 'Claude Code’s work is recorded',
      text: 'Each turn that edits files becomes an event with your prompt, Claude’s reply, the files and their diff.',
      link: '/guide/recording',
    },
    {
      title: 'PRs merged on GitHub are recorded, too',
      text: 'When you pull, traz records every commit that a merge brings in.',
      link: '/guide/recording#recorded-for-you',
    },
    {
      title: 'Context that fits your branch',
      text: 'Search and context cover the current branch, the ones it came from and the main one, not every branch.',
      link: '/MCP_INTEGRATION#branches',
    },
    {
      title: 'Agents can go back to a checkpoint',
      text: 'One tool, or one subagent, returns to its own last checkpoint. Everybody else’s events stay.',
      link: '/MCP_INTEGRATION#rollbacks',
    },
    {
      title: 'Secrets are not recorded',
      text: 'Keys, tokens and passwords that traz recognises become `[REDACTED]` before anything is stored.',
      link: '/guide/privacy',
    },
    {
      title: 'A backup before every delete',
      text: '`traz restore` brings back what was deleted by mistake.',
      link: '/guide/backups',
    },
  ],
  '0.1.0': [
    {
      title: 'A timeline in your project',
      text: 'What happened in a project is in a local SQLite database, and `traz recent`, `recap` and `search` show it.',
      link: '/guide/commands',
    },
    {
      title: 'One memory for all your AI tools',
      text: 'An MCP server gives the timeline to Claude Code, Codex, Cursor and others.',
      link: '/MCP_INTEGRATION',
    },
    {
      title: 'Search by meaning',
      text: 'With a small model that runs on your computer, a search finds events that use other words.',
      link: '/guide/search#search-by-meaning',
    },
    {
      title: 'A terminal UI',
      text: '`traz tui` is for looking through the timeline without a command for each event.',
      link: '/guide/terminal-ui',
    },
  ],
}
