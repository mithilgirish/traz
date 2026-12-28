<script setup>
// Sends an old address such as /USER_GUIDE#safety-copies to the page that has the section now.
import { onMounted } from 'vue'
import { data as sections } from '../sections.data.mjs'

onMounted(() => {
  const id = decodeURIComponent(location.hash.slice(1))
  if (id && !document.getElementById(id) && sections[id]) location.replace(sections[id])
})
</script>

<template><span hidden></span></template>
