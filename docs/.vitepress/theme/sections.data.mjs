// Where each section of the guide is. All of them used to be on one page, /USER_GUIDE.
import { createContentLoader } from 'vitepress'

export default createContentLoader(['guide/*.md', '!guide/all-commands.md'], {
  render: true,
  transform: (pages) => {
    const sections = pages.flatMap(({ url, html }) =>
      [...html.matchAll(/ id="([^"]+)"/g)].map(([, id]) => [id, `${url}#${id}`]),
    )
    // The first one of a name wins.
    return Object.fromEntries(sections.reverse())
  },
})
