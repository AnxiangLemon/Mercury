<script setup>
import { ref, watch } from 'vue'

const props = defineProps({
  text: { type: String, required: true },
  range: { type: Object, default: null },
})
const mark = ref(null)
watch([mark, () => props.range?.start, () => props.range?.end], ([element]) => {
  if (element && !props.range?.continuation) element.scrollIntoView({ block: 'center', inline: 'center' })
}, { flush: 'post' })
</script>

<template>
  <template v-if="range">{{ text.slice(0, range.start) }}<mark ref="mark" class="sniff-search-mark">{{ text.slice(range.start, range.end) }}</mark>{{ text.slice(range.end) }}</template>
  <template v-else>{{ text }}</template>
</template>

<style scoped>
.sniff-search-mark {
  background: var(--status-warning-bg);
  color: var(--status-warning-fg);
  outline: 1px solid currentColor;
  border-radius: 2px;
}
.sniff-search-mark:empty { border-left: 2px solid currentColor; }
</style>
