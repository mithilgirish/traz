<script setup>
import { data as releases } from '../releases.data.mjs'
</script>

<template>
  <ol class="releases">
    <li v-for="(release, index) in releases" :key="release.name">
      <div class="when">
        <h2 :id="release.name" tabindex="-1">
          <a :href="release.link">{{ release.name }}</a>
        </h2>
        <p>{{ release.date }}</p>
        <p v-if="index === 0" class="latest">Latest</p>
      </div>
      <div>
        <ul>
          <li v-for="title in release.highlights" :key="title">{{ title }}</li>
        </ul>
        <p><a :href="release.link">Everything in {{ release.name }}</a></p>
      </div>
    </li>
  </ol>
</template>

<style scoped>
.releases {
  margin: 40px 0;
  padding: 0;
  list-style: none;
}
.releases > li {
  display: grid;
  grid-template-columns: 160px minmax(0, 1fr);
  gap: 24px;
  margin: 0;
  padding: 32px 0;
  border-top: 1px solid var(--vp-c-divider);
}
h2 {
  margin: 0;
}
.when p {
  margin: 4px 0 0;
  font-size: 14px;
  color: var(--vp-c-text-2);
}
.when .latest {
  width: fit-content;
  margin-top: 10px;
  padding: 0 10px;
  border-radius: 999px;
  font-size: 13px;
  font-weight: 500;
  color: var(--vp-c-brand-1);
  background: var(--vp-c-brand-soft);
}
ul {
  margin: 4px 0 0;
}
@media (max-width: 640px) {
  .releases > li {
    grid-template-columns: 1fr;
    gap: 12px;
  }
}
</style>
