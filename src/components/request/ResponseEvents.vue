<template>
  <div ref="listRef" class="events selectable">
    <div v-for="event in events" :key="event.key" class="event-row">
      <span class="event-time">{{ formatTime(event.at) }}</span>
      <span class="event-name">{{ event.event || 'message' }}</span>
      <pre>{{ event.data }}</pre>
    </div>
    <p v-if="!events.length" class="event-empty">还没有收到事件</p>
  </div>
</template>

<script setup>
import { nextTick, ref, watch } from 'vue'

/** @typedef {{key: number, at: number, event: string, data: string}} ResponseEvent */
const props = defineProps({
  events: { type: /** @type {import('vue').PropType<ResponseEvent[]>} */ (Array), default: () => [] },
})
const listRef = ref(null)
const formatTime = (at) => new Date(at).toLocaleTimeString('zh-CN', { hour12: false })

// 停在底部时跟随新事件；用户往上翻则不打扰
watch(() => props.events[props.events.length - 1]?.key, async () => {
  const el = listRef.value
  if (!el || el.scrollHeight - el.scrollTop - el.clientHeight > 40) return
  await nextTick()
  el.scrollTop = el.scrollHeight
})
</script>

<style scoped>
.events { flex: 1; min-height: 0; overflow: auto; padding: 4px 14px; font-size: 12px; }
.event-row { display: flex; gap: 12px; padding: 5px 0; border-bottom: 1px solid var(--divider-color); }
.event-time, .event-name { flex-shrink: 0; color: var(--secondary-text); font-variant-numeric: tabular-nums; }
.event-row pre { flex: 1; min-width: 0; margin: 0; font-family: var(--font-mono); white-space: pre-wrap; overflow-wrap: anywhere; }
.event-empty { margin: 0; padding: 32px 0; text-align: center; color: var(--secondary-text); }
</style>
