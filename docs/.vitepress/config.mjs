import { defineConfig } from 'vitepress'
import { site, transformPageData } from './seo.mjs'

export default defineConfig({
  title: "traz",
  titleTemplate: false,
  description: "traz records your commits and your agents' work, keeps it on your machine, and hands it to whichever AI coding tool you open next.",
  // vercel.json serves /PAGE from PAGE.html. Its own `cleanUrls` would also redirect
  // public/google*.html, and Search Console wants that file without a redirect.
  cleanUrls: true,
  transformPageData,

  head: [
    ['link', { rel: 'icon', type: 'image/png', sizes: '96x96', href: '/favicon.png' }],
    ['link', { rel: 'apple-touch-icon', href: '/apple-touch-icon.png' }],
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/logo.svg' }],
    ['meta', { name: 'theme-color', media: '(prefers-color-scheme: light)', content: '#ffffff' }],
    ['meta', { name: 'theme-color', media: '(prefers-color-scheme: dark)', content: '#000000' }],
    // Optimize for AI agents browsing the docs
    ['link', { rel: 'alternate', type: 'text/plain', title: 'LLM-friendly text', href: '/llms.txt' }]
  ],

  sitemap: {
    hostname: site
  },

  themeConfig: {
    logo: '/logo.svg',
    
    nav: [
      { text: 'Quickstart', link: '/QUICKSTART' },
      { text: 'Guide', link: '/USER_GUIDE' },
      { text: 'Integrations', link: '/MCP_INTEGRATION' },
      {
        text: 'v0.1.1',
        items: [
          { text: 'v0.1.1 (Current)', link: '/' },
          { text: 'v0.1.0', link: 'https://github.com/mithilgirish/traz/releases/tag/v0.1.0' },
          { text: 'All releases', link: 'https://github.com/mithilgirish/traz/releases' },
          { text: 'Changelog', link: 'https://github.com/mithilgirish/traz/blob/main/CHANGELOG.md' }
        ]
      }
    ],

    sidebar: [
      {
        text: 'Getting Started',
        items: [
          { text: 'Quickstart', link: '/QUICKSTART' },
          { text: 'Shared Memory', link: '/SHARED_MEMORY' },
          { text: 'User Guide', link: '/USER_GUIDE' }
        ]
      },
      {
        text: 'Integration',
        items: [
          { text: 'MCP Integration', link: '/MCP_INTEGRATION' },
          { text: 'Agent Integration', link: '/AGENT_INTEGRATION' }
        ]
      },
      {
        text: 'Under the Hood',
        items: [
          { text: 'Architecture', link: '/ARCHITECTURE' },
          { text: 'Performance', link: '/PERFORMANCE' }
        ]
      }
    ],

    socialLinks: [
      { icon: 'github', link: 'https://github.com/mithilgirish/traz' }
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
