// The releases of traz, read from CHANGELOG.md, so that no change is written down twice.
import { readFileSync } from 'node:fs'
import { highlights } from './highlights.mjs'
import { repository } from './links.mjs'

const read = (path) =>
  readFileSync(new URL(`../../${path}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n')

/** The part of the changelog about one release, or nothing for "Unreleased" and the start. */
function release(section) {
  const [, version, date, text] =
    section.match(/^## \[(\d+\.\d+\.\d+)\] — (\d{4}-\d{2}-\d{2})\n(.*)$/s) ?? []
  if (!version) return []
  const released = new Date(date)
  if (!highlights[version]) throw new Error(`highlights.mjs has nothing about v${version}`)
  const [intro, ...changes] = text.replace(/\n---\s*$/, '').split(/^(?=### )/m)
  return {
    version,
    name: `v${version}`,
    released,
    date: released.toLocaleDateString('en-US', { dateStyle: 'long', timeZone: 'UTC' }),
    intro: intro.trim(),
    changes: changes.join(''),
    highlights: highlights[version],
  }
}

/** Newest first. */
export const releases = read('CHANGELOG.md').split(/^(?=## )/m).flatMap(release)
export const latest = releases[0]

/** `(#85)` as a link. GitHub sends the number of an issue on to its pull request. */
const withLinks = (text) =>
  text.replace(/(?<=[( ])#(\d+)(?=[,;)])/g, `[#$1](${repository}/issues/$1)`)

const highlight = ({ title, text, link, screen }) => `### ${title}

${text} [Read more](${link})

${screen ? `<TerminalScreen name="${screen}" />\n` : ''}`

/** The page of one release, in Markdown. */
export const page = ({ name, date, intro, changes, highlights }) => `# traz ${name}

Released on ${date}. [See it on GitHub](${repository}/releases/tag/${name}), or go to [all releases](/releases).

${intro}

## Highlights

${highlights.map(highlight).join('\n')}
## All changes

${withLinks(changes)}`

/** The ways to install traz: the first group of code blocks in the quickstart. */
export function installs() {
  const file = 'docs/QUICKSTART.md'
  const [group] = read(file).match(/^::: code-group\n.*?^:::$/ms)
  for (const from of [file, 'README.md']) {
    if (!read(from).includes(`--tag ${latest.name} `)) {
      throw new Error(`${from} should install traz ${latest.name}`)
    }
  }
  const blocks = group.matchAll(/^```\w+ \[(.+?)\]\n(.*?)^```$/gms)
  return [...blocks].map(([, label, code]) => ({
    id: label.toLowerCase().replaceAll(' ', '-'),
    label,
    command: code.replace(/^#.*\n/gm, '').trim(),
  }))
}
