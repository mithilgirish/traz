import { page, releases } from '../.vitepress/releases.mjs'

export default {
  paths: () => releases.map((release) => ({ params: { version: release.name }, content: page(release) })),
}
