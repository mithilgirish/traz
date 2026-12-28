<script setup>
// A page of `traz tui`, drawn from what traz itself drew (crates/traz-tui/src/website.rs
// writes screens.json). It is an SVG, so it stays sharp and fits every width.
import { computed } from 'vue'
import screens from '../screens.json'

const props = defineProps({ name: { type: String, required: true } })

const alt = {
  timeline:
    'The timeline in traz tui: events of the last days with their number, type, title, author, branch and time.',
  notes: 'The internal notes in traz tui: a list of four notes, and the selected one with its checklist.',
  agents:
    'The coding agents in traz tui: Codex waits for the user, Claude Code is running, and Grok Build has completed its task.',
  cuby: 'Cuby’s room in traz tui: a shelf with books, a jar with fireflies, a plant, a board with notes, and Cuby at a laptop.',
}

// The size of a character. The font is 0.6 times as wide as it is high.
const W = 10
const H = 21
const FONT = W / 0.6

/** Characters made of boxes in their cell: x, y, width and height of each. */
const shapes = {
  '▀': [[0, 0, 1, 0.5]],
  '▌': [[0, 0, 0.5, 1]],
  '▍': [[0, 0, 0.375, 1]],
  '■': [[0.1, 0.28, 0.8, 0.44]],
  '├': [[0.44, 0, 0.12, 1], [0.44, 0.47, 0.56, 0.06]],
  '└': [[0.44, 0, 0.12, 0.53], [0.44, 0.47, 0.56, 0.06]],
}

function draw(id) {
  const { columns, rows } = screens[id]
  const color = (index) => screens.colors[index]
  const boxes = []
  const texts = []
  rows.forEach((row, line) => {
    let column = 0
    for (const [text, foreground, background, bold] of row) {
      const box = (x, y, width, height, fill) =>
        boxes.push({ x: x * W, y: (line + y) * H, width: width * W, height: height * H, fill })
      const front = foreground ? color(foreground) : '#cdd6f4'
      const length = [...text].length
      if (background) box(column, 0, length, 1, color(background))
      // Words, a row of half blocks, and single symbols, each in its place.
      for (const { 0: part, index } of text.matchAll(/[!-~]+(?: [!-~]+)*|▀+|\S/gu)) {
        const at = column + [...text.slice(0, index)].length
        const size = [...part].length
        const shape = shapes[part[0]]
        shape?.forEach(([x, y, width, height]) => box(at + x, y, width * size, height, front))
        if (!shape) texts.push({ x: at * W, y: (line + 0.74) * H, length: size * W, fill: front, bold, part })
      }
      column += length
    }
  })
  return { id, width: columns * W, height: rows.length * H, boxes, texts }
}

const sizes = computed(() => ['wide', 'narrow'].map((size) => ({ size, ...draw(`${props.name}-${size}`) })))
</script>

<template>
  <div class="terminal-screen">
    <svg
      v-for="{ size, id, width, height, boxes, texts } in sizes"
      :key="id"
      :class="size"
      :viewBox="`0 0 ${width} ${height}`"
      :font-size="FONT"
      role="img"
      :aria-label="alt[name]"
    >
      <g shape-rendering="crispEdges">
        <rect v-for="(box, n) in boxes" :key="n" v-bind="box" />
      </g>
      <text
        v-for="{ x, y, length, fill, bold, part } in texts"
        :key="`${x} ${y}`"
        :x="x"
        :y="y"
        :fill="fill"
        :font-weight="bold ? 600 : undefined"
        :textLength="length"
      >{{ part }}</text>
    </svg>
  </div>
</template>

<style scoped>
.terminal-screen {
  container-type: inline-size;
  margin: 20px 0;
  padding: 10px;
  border-radius: 14px;
  background: #11111b;
  box-shadow: 0 0 0 1px var(--traz-stage-border);
}
svg {
  display: block;
  width: 100%;
  height: auto;
  font-family: var(--vp-font-family-mono);
  white-space: pre;
}
.narrow {
  display: none;
}
@container (max-width: 560px) {
  .wide {
    display: none;
  }
  .narrow {
    display: block;
  }
}
</style>
