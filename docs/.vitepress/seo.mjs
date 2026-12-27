// What search engines and link previews show for each page.

export const site = 'https://traz.mithilgirish.dev'
const repository = 'https://github.com/mithilgirish/traz'
const image = `${site}/og.png`

const home = {
  title: 'traz: shared memory for Claude Code, Codex and Grok Build',
  description:
    'traz is a free, open-source MCP server that gives Claude Code, Codex, Grok Build (formerly Cursor) and others one shared memory of your project, locally.',
}

// `name` is the page's name in the breadcrumb. A page missing here keeps its
// heading as title and the site's description.
const pages = {
  'index.md': home,
  'QUICKSTART.md': {
    name: 'Quickstart',
    title: 'Install traz and connect your AI coding tools | traz',
    description:
      'Install traz on Windows, macOS or Linux and run traz init: one command records your commits and connects Claude Code, Codex, Grok Build and others.',
  },
  'SHARED_MEMORY.md': {
    name: 'Shared memory',
    title: 'Share memory between Claude Code, Codex and Grok Build | traz',
    description:
      'Switch between Claude Code, Codex and Grok Build (formerly Cursor) without explaining your project again: one local memory with the traz MCP server.',
  },
  'USER_GUIDE.md': {
    name: 'User guide',
    title: 'User guide: commands, search, backups and terminal UI | traz',
    description:
      'Every traz command: search what you and your AI agents did, record notes, rewind a branch, back up and restore, and browse the timeline in your terminal.',
  },
  'MCP_INTEGRATION.md': {
    name: 'MCP integration',
    title: 'MCP memory server setup for AI coding tools | traz',
    description:
      'Connect the traz MCP server to Claude Code, Codex, Grok Build, GitHub Copilot, Kiro, Warp and others by hand, and see what each of its memory tools does.',
  },
  'AGENT_INTEGRATION.md': {
    name: 'Agent integration',
    title: 'Give your AI coding agents a memory | traz',
    description:
      'How Claude Code, Codex, Grok Build, GitHub Copilot and others use traz: rules for your agent, checkpoints between chats, subagents, and spending fewer tokens.',
  },
  'ARCHITECTURE.md': {
    name: 'Architecture',
    title: 'Architecture: a local-first memory layer in Rust | traz',
    description:
      'How traz works inside: a local SQLite timeline with full-text and semantic search, git hooks that record commits, and an MCP server written in Rust.',
  },
  'PERFORMANCE.md': {
    name: 'Performance',
    title: 'Performance: how fast traz searches 10,000 events | traz',
    description:
      'Measured on Linux, macOS and Windows: how long traz takes to start and to search 10,000 events, from the command line and over MCP, with median and p95.',
  },
}

/** The clean address of a page, as in the sitemap. */
function address(relativePath) {
  return `${site}/${relativePath.replace(/(^|\/)index\.md$/, '$1').replace(/\.md$/, '')}`
}

function structuredData(relativePath, url) {
  if (relativePath === 'index.md') {
    return [
      { '@type': 'WebSite', name: 'traz', url },
      {
        '@type': 'SoftwareApplication',
        name: 'traz',
        description: home.description,
        url,
        image,
        applicationCategory: 'DeveloperApplication',
        operatingSystem: 'Windows, macOS, Linux',
        license: `${repository}/blob/main/LICENSE`,
        downloadUrl: `${repository}/releases/latest`,
        author: { '@type': 'Person', name: 'Mithil Girish', url: 'https://github.com/mithilgirish' },
        sameAs: [repository, 'https://www.npmjs.com/package/@traz-dev/traz'],
        offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' },
      },
    ]
  }
  const name = pages[relativePath]?.name
  if (!name) return []
  return [
    {
      '@type': 'BreadcrumbList',
      itemListElement: [
        { '@type': 'ListItem', position: 1, name: 'traz', item: `${site}/` },
        { '@type': 'ListItem', position: 2, name, item: url },
      ],
    },
  ]
}

/** VitePress hook: give each page its own title, description and tags. */
export function transformPageData(pageData) {
  if (pageData.isNotFound) return
  const { relativePath } = pageData
  const { title = pageData.title, description = home.description } = pages[relativePath] ?? {}
  const url = address(relativePath)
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
  const graph = structuredData(relativePath, url)
  if (graph.length) {
    const json = JSON.stringify({ '@context': 'https://schema.org', '@graph': graph })
    head.push(['script', { type: 'application/ld+json' }, json])
  }
  pageData.frontmatter.head = [...(pageData.frontmatter.head ?? []), ...head]
}
