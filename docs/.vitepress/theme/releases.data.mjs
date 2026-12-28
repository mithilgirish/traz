import { releases } from '../releases.mjs'

export default {
  watch: ['../../../CHANGELOG.md'],
  load: () =>
    releases.map(({ name, date, highlights }) => ({
      name,
      date,
      link: `/releases/${name}`,
      highlights: highlights.map(({ title }) => title),
    })),
}
