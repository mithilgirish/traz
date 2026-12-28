// When each page last changed: for its last line, its structured data and the sitemap.
import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { repository } from './links.mjs'
import { latest, releases } from './releases.mjs'

const docs = fileURLToPath(new URL('..', import.meta.url))
const git = (...args) => execFileSync('git', args, { cwd: docs, encoding: 'utf8' }).trim()
const isShallow = () => git('rev-parse', '--is-shallow-repository') === 'true'

/**
 * Whether Git can tell the dates. Vercel clones only the newest commits, and without
 * the others an old page would look new. A wrong date is worse than none.
 */
function knowsAllCommits() {
  try {
    if (process.env.VERCEL && isShallow()) git('fetch', '--quiet', '--unshallow', repository)
    return !isShallow()
  } catch (error) {
    console.warn(`The pages get no dates from Git: ${error.message}`)
    return false
  }
}

/** Pages that show more than their own file. */
const sources = { 'index.md': ['index.md', '.vitepress/theme/components/Home.vue'] }

const dates = new Map([
  ['releases.md', latest.released],
  ...releases.map(({ name, released }) => [`releases/${name}.md`, released]),
])
const useGit = knowsAllCommits()

/** The date of the last change to a page, or nothing if it is not known. */
export function lastChange(relativePath) {
  if (!dates.has(relativePath)) {
    const date = useGit && git('log', '-1', '--format=%cI', '--', ...(sources[relativePath] ?? [relativePath]))
    dates.set(relativePath, date ? new Date(date) : undefined)
  }
  return dates.get(relativePath)
}

/** VitePress hook: the dates in the sitemap. */
export const withDates = (items) =>
  items.map((item) => ({ ...item, lastmod: lastChange(`${item.url || 'index'}.md`) }))
