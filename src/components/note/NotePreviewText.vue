<template>
  <template v-for="(segment, index) in segments" :key="index">
    <a
      v-if="segment.href"
      :href="segment.href"
      :title="segment.href"
      class="note-url"
      @click.stop.prevent="openUrl(segment.href)"
    >
      <template v-for="(part, i) in segment.parts" :key="i">
        <mark v-if="part.match" class="note-search-match">{{ part.text }}</mark>
        <template v-else>{{ part.text }}</template>
      </template>
    </a>
    <template v-else>
      <template v-for="(part, i) in segment.parts" :key="i">
        <mark v-if="part.match" class="note-search-match">{{ part.text }}</mark>
        <template v-else>{{ part.text }}</template>
      </template>
    </template>
  </template>
</template>

<script setup>
import { computed } from 'vue'
import { Browser } from '../../desktop/runtime.js'
import { notePreviewSegments } from '@/utils/notePreview'

const props = defineProps({
  text: { type: String, default: '' },
  query: { type: String, default: '' },
  limit: { type: Number, default: 240 },
  links: { type: Boolean, default: true },
})
const segments = computed(() => notePreviewSegments(props.text, props.query, props.limit, props.links))

async function openUrl(href) {
  try { await Browser.OpenURL(href) }
  catch (error) { console.error('openUrl', error) }
}
</script>
