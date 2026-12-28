// What search engines and link previews show for each page.
import { lastChange } from './history.mjs'
import { repository, site } from './links.mjs'
import { latest, releases } from './releases.mjs'

const image = `${site}/og.png`
const author = { '@type': 'Person', name: 'Mithil Girish', url: 'https://github.com/mithilgirish' }

const home = {
  name: 'traz',
  title: 'traz: context memory for AI tools like Claude Code and Codex',
  description:
    'traz gives AI coding agents a shared context memory of your project: a free, local, open-source MCP server for developers using Claude Code, Codex and others.',
}

// What people also search for: the package is @traz-dev/traz.
const otherNames = ['traz AI', 'traz dev', 'traz-dev']

// `name` is the page's name in the sidebar and in the breadcrumb. Every `title` but that
// of the home page gets " | traz" at its end.
export const pages = {
  'index.md': home,
  'QUICKSTART.md': {
    name: 'Quickstart',
    title: 'Install traz and connect your AI coding tools',
    description:
      'Install traz on Windows, macOS or Linux and run traz init: one command records your commits and connects Claude Code, Codex, Grok Build and others.',
  },
  'SHARED_MEMORY.md': {
    name: 'Shared memory',
    title: 'Share memory between Claude Code, Codex and Grok Build',
    description:
      'Switch between Claude Code, Codex and Grok Build (formerly Cursor) without explaining your project again: one local memory with the traz MCP server.',
  },
  'USER_GUIDE.md': {
    name: 'Documentation',
    title: 'Documentation: everything traz can do',
    description:
      'Find your way around traz: get started, search your timeline, share notes with your AI agents, watch them work, and keep your memory safe and private.',
  },
  'why-traz.md': {
    name: 'Why traz',
    title: 'Why traz: how it compares to built-in agent memory',
    description:
      'What traz adds to CLAUDE.md, the built-in memory of Claude Code and Codex, and other MCP memory servers, and when you do not need it.',
  },
  'context-memory.md': {
    name: 'Context memory',
    title: 'What is context memory for AI coding agents?',
    description:
      'Why AI coding agents forget your project between chats, how a context memory differs from the context window and CLAUDE.md, and how traz keeps one for you.',
  },
  'guide/recording.md': {
    name: 'What gets recorded',
    title: 'What traz records: commits, agent work and decisions',
    description:
      'traz records your git commits, merged PRs, branch switches and the work of your AI agents by itself. See what each event holds and how to add your own.',
  },
  'guide/commands.md': {
    name: 'Commands',
    title: 'traz recent, traz context and other daily commands',
    description:
      'See what happened in your project from the command line: recent work, the whole timeline, a recap of the day, one event with its diff, and context for a chat.',
  },
  'guide/all-commands.md': {
    name: 'All commands',
    title: 'Command reference: every traz command and option',
    description:
      'The reference of the traz command line: every command with all of its options and defaults, made from the program itself.',
  },
  'guide/search.md': {
    name: 'Search',
    title: 'Search your project history by words or meaning',
    description:
      'Find an earlier fix, decision or file with full-text search, or by meaning with an embedding model that runs on your own computer.',
  },
  'guide/notes.md': {
    name: 'Internal notes',
    title: 'Notes and to-dos you share with your AI agents',
    description:
      'Numbered notes that you and your AI coding agents can both read and write: ideas, to-dos and reminders, in the terminal, apart from the project history.',
  },
  'guide/prompts.md': {
    name: 'Saved prompts',
    title: 'Save and search your Claude Code prompts',
    description:
      'Let traz save every prompt you give Claude Code with the start of the reply and the files that changed, on your computer, and find it again later.',
  },
  'guide/agents.md': {
    name: 'Coding agents',
    title: 'See what your coding agents are doing, live',
    description:
      'One page in your terminal for Claude Code, Codex, Grok Build, OpenCode and others: what each works on, which one waits for you, and which one crashed.',
  },
  'guide/terminal-ui.md': {
    name: 'The terminal UI',
    title: 'The terminal UI: browse your project timeline',
    description:
      'traz tui shows your timeline by day, with search, diffs, notes, live coding agents and safe ways to rewind and compress. Every key explained.',
  },
  'guide/cuby.md': {
    name: 'Cuby',
    title: 'Cuby, the terminal pet that shows your project',
    description:
      'Cuby lives in the terminal UI of traz. Its room shows what your project did: a book for every decision and a firefly for every fixed bug.',
  },
  'guide/deleting.md': {
    name: 'Delete events',
    title: 'Delete, rewind and compress the timeline',
    description:
      'Undo one event, rewind a branch, roll back one AI tool or compress old history. traz shows what it will delete, asks first and takes a backup.',
  },
  'guide/backups.md': {
    name: 'Backups',
    title: 'Back up and restore your project memory',
    description:
      'traz backs up before anything is deleted and keeps daily copies outside of your project, so a memory survives git clean and can be restored.',
  },
  'guide/privacy.md': {
    name: 'Privacy and security',
    title: 'Privacy: local storage and hidden secrets',
    description:
      'What traz stores and who can see it, how keys and passwords are hidden before they are saved, and how traz scrub removes secrets from older versions.',
  },
  'guide/settings.md': {
    name: 'Settings',
    title: 'Settings, tab completion and terminal colours',
    description:
      'Where traz keeps its database, every setting in config.toml and every environment variable, tab completion for your shell, colours and links.',
  },
  'guide/rest-api.md': {
    name: 'The REST API',
    title: 'Local REST API for the memory of your project',
    description:
      'Read and add events from scripts and tools without MCP: a local REST API with a token, filters by tool, agent, type and time.',
  },
  'guide/troubleshooting.md': {
    name: 'Troubleshooting',
    title: 'Troubleshooting: when something does not work',
    description:
      'What traz doctor checks, what the error messages of the database mean, and what to do if an AI coding tool does not see traz.',
  },
  'releases.md': {
    name: "What's new",
    title: "What's new in traz: every release",
    description:
      'Every release of traz with its highlights and the full list of changes, newest first, and how to update.',
  },
  'MCP_INTEGRATION.md': {
    name: 'MCP integration',
    title: 'MCP memory server setup for AI coding tools',
    description:
      'Connect the traz MCP server to Claude Code, Codex, Grok Build, GitHub Copilot, Kiro, Warp and others by hand, and see what each of its memory tools does.',
  },
  'AGENT_INTEGRATION.md': {
    name: 'Agent integration',
    title: 'Give your AI coding agents a memory',
    description:
      'How Claude Code, Codex, Grok Build, GitHub Copilot and others use traz: rules for your agent, checkpoints between chats, subagents, and spending fewer tokens.',
  },
  'ARCHITECTURE.md': {
    name: 'Architecture',
    title: 'Architecture: a local-first memory layer in Rust',
    description:
      'How traz works inside: a local SQLite timeline with full-text and semantic search, git hooks that record commits, and an MCP server written in Rust.',
  },
  'PERFORMANCE.md': {
    name: 'Performance',
    title: 'Performance: how fast traz searches 10,000 events',
    description:
      'Measured on Linux, macOS and Windows: how long traz takes to start and to search 10,000 events, from the command line and over MCP, with median and p95.',
  },
}

// The pages of the releases are made from the changelog.
for (const { name, date, highlights } of releases) {
  pages[`releases/${name}.md`] = {
    name,
    title: `What's new in traz ${name}`,
    description: `traz ${name}, released on ${date}. ${highlights.slice(0, 3).map(({ title }) => title).join('. ')}.`,
  }
}

/** The page above another one in the breadcrumb. */
const above = { guide: 'USER_GUIDE.md', releases: 'releases.md' }

/** The clean address of a page, as in the sitemap. */
function address(relativePath) {
  return `${site}/${relativePath.replace(/(^|\/)index\.md$/, '$1').replace(/\.md$/, '')}`
}

function structuredData(relativePath, url, changed) {
  if (relativePath === 'index.md') {
    return [
      { '@type': 'WebSite', name: 'traz', alternateName: otherNames, url },
      {
        '@type': 'SoftwareApplication',
        name: 'traz',
        alternateName: otherNames,
        description: home.description,
        url,
        image,
        applicationCategory: 'DeveloperApplication',
        applicationSubCategory: pages['context-memory.md'].name,
        softwareVersion: latest.version,
        releaseNotes: address(`releases/${latest.name}.md`),
        operatingSystem: 'Windows, macOS, Linux',
        license: `${repository}/blob/main/LICENSE`,
        downloadUrl: `${repository}/releases/latest`,
        author,
        sameAs: [repository, 'https://www.npmjs.com/package/@traz-dev/traz'],
        offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' },
      },
    ]
  }
  const { title, description } = pages[relativePath]
  const path = ['index.md', above[relativePath.split('/')[0]], relativePath].filter(Boolean)
  return [
    {
      '@type': 'BreadcrumbList',
      itemListElement: path.map((page, index) => ({
        '@type': 'ListItem',
        position: index + 1,
        name: pages[page].name,
        item: address(page),
      })),
    },
    { '@type': 'TechArticle', headline: title, description, url, image, author, dateModified: changed },
  ]
}

/** VitePress hook: give each page its own title, description and tags. */
export function transformPageData(pageData) {
  if (pageData.isNotFound) return
  const { relativePath } = pageData
  if (!pages[relativePath]) throw new Error(`seo.mjs has nothing about ${relativePath}`)
  const page = pages[relativePath]
  const title = page === home ? page.title : `${page.title} | ${home.name}`
  const { description } = page
  const url = address(relativePath)
  const changed = lastChange(relativePath)
  pageData.lastUpdated = changed?.getTime()
  pageData.title = title
  pageData.description = description

  const head = [
    ['link', { rel: 'canonical', href: url }],
    ['meta', { property: 'og:type', content: relativePath === 'index.md' ? 'website' : 'article' }],
    ['meta', { property: 'og:site_name', content: 'traz' }],
    ['meta', { property: 'og:locale', content: 'en_US' }],
    ['meta', { property: 'og:title', content: title }],
    ['meta', { property: 'og:description', content: description }],
    ['meta', { property: 'og:url', content: url }],
    ['meta', { property: 'og:image', content: image }],
    ['meta', { property: 'og:image:width', content: '1200' }],
    ['meta', { property: 'og:image:height', content: '630' }],
    ['meta', { property: 'og:image:alt', content: 'traz: one memory for every AI coding tool' }],
    ['meta', { name: 'twitter:card', content: 'summary_large_image' }],
    ['meta', { name: 'twitter:title', content: title }],
    ['meta', { name: 'twitter:description', content: description }],
    ['meta', { name: 'twitter:image', content: image }],
  ]
  const graph = structuredData(relativePath, url, changed)
  if (graph.length) {
    const json = JSON.stringify({ '@context': 'https://schema.org', '@graph': graph })
    head.push(['script', { type: 'application/ld+json' }, json])
  }
  pageData.frontmatter.head = [...(pageData.frontmatter.head ?? []), ...head]
}
