// Where each section of the guide is. All of them used to be on one page, /USER_GUIDE.
import { createContentLoader } from 'vitepress'

export default createContentLoader('guide/*.md', {
  render: true,
  transform: (pages) => {
    const sections = pages
      // This page is new, and has some of the same headings.
      .filter(({ url }) => url !== '/guide/all-commands')
      .flatMap(({ url, html }) => [...html.matchAll(/ id="([^"]+)"/g)].map(([, id]) => [id, `${url}#${id}`]))
    // "Good to know" is on several pages, so its old address doesn't say which one is meant.
    const pagesWith = (name) => sections.filter(([id]) => id === name).length
    return Object.fromEntries(sections.filter(([id]) => pagesWith(id) === 1))
  },
})
