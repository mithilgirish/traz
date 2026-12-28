<script setup>
const props = defineProps({
  /** `{ id, label }` each. */
  items: { type: Array, required: true },
  /** What the tabs are for, and the start of their ids. */
  label: { type: String, required: true },
  name: { type: String, required: true },
})
const selected = defineModel({ type: String, required: true })

function onKey(event, index) {
  const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key]
  if (!step) return
  event.preventDefault()
  const next = props.items[(index + step + props.items.length) % props.items.length]
  selected.value = next.id
  document.getElementById(`${props.name}-tab-${next.id}`)?.focus()
}
</script>

<template>
  <div>
    <div class="tabs" role="tablist" :aria-label="label">
      <button
        v-for="(item, index) in items"
        :id="`${name}-tab-${item.id}`"
        :key="item.id"
        role="tab"
        type="button"
        :aria-selected="selected === item.id"
        :aria-controls="`${name}-panel`"
        :tabindex="selected === item.id ? 0 : -1"
        @click="selected = item.id"
        @keydown="onKey($event, index)"
      >
        {{ item.label }}
      </button>
    </div>
    <div :id="`${name}-panel`" role="tabpanel" :aria-labelledby="`${name}-tab-${selected}`">
      <slot />
    </div>
  </div>
</template>

<style scoped>
.tabs {
  display: inline-flex;
  gap: 4px;
  padding: 4px;
  border-radius: 999px;
  background: var(--traz-segment-bg);
}
button {
  padding: 7px 16px;
  border-radius: 999px;
  font-size: 14px;
  font-weight: 500;
  color: var(--vp-c-text-2);
  transition: background-color 0.15s ease, color 0.15s ease;
}
button:hover {
  color: var(--vp-c-text-1);
}
button[aria-selected='true'] {
  color: var(--vp-c-text-1);
  background: var(--vp-c-bg);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.08), 0 0 0 0.5px rgba(0, 0, 0, 0.06);
}
button:focus-visible {
  outline: 2px solid var(--vp-c-brand-1);
  outline-offset: 2px;
}
@media (max-width: 760px) {
  .tabs {
    display: flex;
    max-width: 100%;
    overflow-x: auto;
    scrollbar-width: none;
  }
  button {
    flex: none;
  }
}
</style>
