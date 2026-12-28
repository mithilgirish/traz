import { defineConfig } from 'vitepress'
import { withDates } from './history.mjs'
import { repository, site } from './links.mjs'
import { latest, releases } from './releases.mjs'
import { pages, transformPageData } from './seo.mjs'

/** A page in the sidebar, under its name in seo.mjs. */
const page = (path) => ({ text: pages[`${path}.md`].name, link: `/${path}` })
const guide = (name) => page(`guide/${name}`)

export default defineConfig({
  title: "traz",
  titleTemplate: false,
  description: "traz records your commits and your agents' work, keeps it on your machine, and hands it to whichever AI coding tool you open next.",
  // vercel.json serves /PAGE from PAGE.html. Its own `cleanUrls` would also redirect
  // public/google*.html, and Search Console wants that file without a redirect.
  cleanUrls: true,
  transformPageData,
  // VitePress would load its own font early, which this theme does not have.
  transformHead: ({ assets }) =>
    assets
      .filter((file) => /geist-latin-wght-normal\.[\w-]+\.woff2$/.test(file))
      .map((href) => ['link', { rel: 'preload', href, as: 'font', type: 'font/woff2', crossorigin: '' }]),

  head: [
    ['link', { rel: 'icon', type: 'image/png', sizes: '96x96', href: '/favicon.png' }],
    ['link', { rel: 'apple-touch-icon', href: '/apple-touch-icon.png' }],
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/logo.svg' }],
    ['meta', { name: 'theme-color', media: '(prefers-color-scheme: light)', content: '#ffffff' }],
    ['meta', { name: 'theme-color', media: '(prefers-color-scheme: dark)', content: '#000000' }],
    // Allow a large picture beside the search result.
    ['meta', { name: 'robots', content: 'max-image-preview:large' }],
    // Optimize for AI agents browsing the docs
    ['link', { rel: 'alternate', type: 'text/plain', title: 'LLM-friendly text', href: '/llms.txt' }]
  ],

  sitemap: {
    hostname: site,
    transformItems: withDates
  },

  themeConfig: {
    logo: { src: '/logo.svg', width: 24, height: 22 },
    lastUpdated: { formatOptions: { dateStyle: 'long', timeZone: 'UTC' } },
    
    nav: [
      { text: 'Quickstart', link: '/QUICKSTART' },
      { text: 'Docs', link: '/USER_GUIDE' },
      { text: 'Integrations', link: '/MCP_INTEGRATION' },
      { text: 'Why traz', link: '/why-traz' },
      {
        text: latest.name,
        items: [
          ...releases.map(({ name }) => ({ text: `What's new in ${name}`, link: `/releases/${name}` })),
          { text: 'All releases', link: '/releases' }
        ]
      }
    ],

    sidebar: [
      {
        text: 'Get started',
        items: [page('USER_GUIDE'), page('why-traz'), page('context-memory'), page('QUICKSTART'), page('SHARED_MEMORY')]
      },
      {
        text: 'Use traz',
        items: ['recording', 'commands', 'search', 'notes', 'prompts', 'agents', 'terminal-ui', 'cuby'].map(guide)
      },
      {
        text: 'Look after your memory',
        items: ['deleting', 'backups', 'privacy'].map(guide)
      },
      {
        text: 'Connect',
        items: [page('MCP_INTEGRATION'), page('AGENT_INTEGRATION'), guide('rest-api')]
      },
      {
        text: 'Look something up',
        items: [guide('all-commands'), guide('settings'), guide('troubleshooting'), page('releases')]
      },
      {
        text: 'Under the hood',
        items: [page('ARCHITECTURE'), page('PERFORMANCE')]
      }
    ],

    socialLinks: [
      { icon: 'github', link: repository }
    ],

    footer: {
      message: 'Released under the MIT License.',
      copyright: 'Copyright © 2026-present'
    },
    
    search: {
      provider: 'local'
    }
  },

  vite: {
    plugins: [
      {
        // The first page that somebody opens loads PAGE.lean.js. VitePress 1 adds these
        // files in a way that Vite 8 ignores, so each first visit began with a 404.
        name: 'traz:lean-pages',
        apply: 'build',
        enforce: 'post',
        generateBundle(options, bundle) {
          for (const { type, fileName, code } of Object.values(bundle)) {
            if (type === 'chunk' && /\.md\.[\w-]+\.js$/.test(fileName)) {
              this.emitFile({ type: 'asset', fileName: fileName.replace(/js$/, 'lean.js'), source: code })
            }
          }
        }
      },
      {
        // VitePress 1 resolves its search index only as `@localSearchIndex`,
        // but Vite 8's dev server looks it up as `/@localSearchIndex` when the
        // search box registers for hot reload, so opening search in
        // `docs:dev` failed. Builds are unaffected.
        name: 'traz:local-search-index-dev',
        apply: 'serve',
        enforce: 'pre',
        resolveId(id) {
          if (id.startsWith('/@localSearchIndex')) return id
        }
      }
    ]
  }
})
