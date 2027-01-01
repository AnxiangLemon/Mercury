<script setup>
import { computed, ref } from 'vue';
import { formatDuration } from '@/utils/sniff';
import { meanSseGap } from '@/utils/sseTimeline';
import DetailRows from './DetailRows.vue';

const props = defineProps({
  session: { type: Object, required: true },
  stats: Object,
  events: { type: /** @type {import('vue').PropType<import('@/utils/sseTimeline').SseRow[]>} */ (Array), required: true },
  count: Number,
  discarded: Number,
  loading: Boolean,
  error: String,
});
const paused = defineModel('paused', { type: Boolean, default: false });
const list = ref(null);
const target = ref(null);
const status = computed(() => props.session.streaming ? '接收中' : props.session.error ? '已中断' : '已结束');
const ms = value => value == null ? '—' : formatDuration(value);
const metrics = computed(() => {
  const s = props.stats;
  return [
    ['响应头', ms(s?.headersMs)],
    ['首个正文块', ms(s?.firstByteMs)],
    ['首个事件', ms(s?.firstEventMs)],
    ['首次非空数据', ms(s?.firstDataMs)],
    ['平均间隔', ms(meanSseGap(s))],
    ['心跳注释', !s || s.encoded ? '—' : s.heartbeatCount],
  ];
});
const peakIndex = computed(() => props.stats?.maxGapEvent == null
  ? -1 : props.events.findIndex(row => row.number === props.stats.maxGapEvent));
function jumpToGap() {
  target.value = props.stats.maxGapEvent;
  list.value?.scrollToIndex(peakIndex.value);
}
</script>

<template>
  <section class="sse-timeline" aria-label="SSE 事件时间轴">
    <header class="sse-overview">
      <div class="sse-toolbar">
        <strong>事件时间轴</strong>
        <span :class="{ live: session.streaming }">{{ status }}</span>
        <span v-if="!stats?.encoded || session.responseBodyDecoded">{{ count }} 个事件</span>
        <button v-if="session.streaming || paused" type="button" class="sse-pause"
          :aria-pressed="paused" title="暂停阅读期间，代理继续接收和转发" @click="paused = !paused">
          {{ paused ? '继续阅读' : '暂停阅读' }}
        </button>
      </div>
      <dl class="sse-metrics" title="时间从请求开始计算。以空行结束的 data 块计为事件，冒号开头的注释行计为心跳。">
        <div v-for="[label, value] in metrics" :key="label">
          <dt>{{ label }}</dt>
          <dd>{{ value }}</dd>
        </div>
      </dl>
      <div class="sse-toolbar">
        <button type="button" class="sse-jump" :disabled="peakIndex < 0" @click="jumpToGap">
          最大停顿 {{ ms(stats?.maxGapMs) }}<template v-if="stats?.maxGapEvent"> → #{{ stats.maxGapEvent }}</template>
        </button>
        <span v-if="stats?.lastActivityMs != null">最近接收 +{{ ms(stats.lastActivityMs) }}</span>
        <span v-if="stats?.lastHeartbeatMs != null">最近心跳 +{{ ms(stats.lastHeartbeatMs) }}</span>
      </div>
      <div v-if="paused" class="sse-notice">阅读已暂停，继续后会补读新事件。</div>
      <div v-if="!stats && !loading && !error" class="sse-notice">此记录没有接收时间，事件数按保留正文统计。</div>
      <div v-else-if="stats?.encoded" class="sse-notice">压缩流仅测量传输时间，解码成功后按正文展示事件。</div>
      <div v-if="discarded" class="sse-notice">已折叠较早的 {{ discarded }} 条记录，可在响应页查看保留正文。</div>
      <div v-if="session.responseBodyTruncated" class="sse-notice">正文已截断，缺少内容的事件仅显示时间。</div>
      <div v-if="error || session.error" class="sse-error">{{ error || session.error }}</div>
    </header>

    <DetailRows ref="list" class="sse-events" :count="events.length" :row-height="74" dynamic>
      <template #default="{ index }">
        <div class="sse-event" :class="{ 'is-target': target != null && events[index].number === target }"
          :data-event-number="events[index].number">
          <div class="sse-event-head">
            <span v-if="events[index].number">#{{ events[index].number }}</span>
            <span v-else>{{ events[index].partial ? '未完成' : '控制字段' }}</span>
            <span v-if="events[index].at != null" class="sse-time">+{{ ms(events[index].at) }}</span>
            <span v-if="events[index].gap != null">间隔 {{ ms(events[index].gap) }}</span>
            <span v-if="events[index].event" class="sse-event-name">{{ events[index].event }}</span>
            <span v-if="events[index].id" class="sse-event-id">id: {{ events[index].id }}</span>
          </div>
          <span v-if="events[index].metadataOnly" class="sse-notice">仅保留时间</span>
          <pre v-else-if="events[index].hasData" class="code-block">{{ events[index].data }}</pre>
        </div>
      </template>
      <template #empty>
        <div class="hex-flow-note">{{ loading ? '正在加载 SSE 数据…' : '暂无 SSE 事件' }}</div>
      </template>
    </DetailRows>
  </section>
</template>

<style scoped>
.sse-timeline {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}
.sse-overview {
  max-height: 48%;
  overflow: auto;
  padding: 8px 12px;
  color: var(--secondary-text);
  border-bottom: 1px solid var(--border-color);
}
.sse-toolbar, .sse-metrics { display: flex; flex-wrap: wrap; gap: 6px 14px; align-items: center; }
.sse-toolbar strong, dd { color: var(--editor-text-color); }
.sse-toolbar .live { color: var(--el-color-success); }
.sse-metrics { margin: 8px 0; }
.sse-metrics > div { flex: 1 0 80px; }
dd { margin: 2px 0 0; font-weight: 600; }
button {
  border: 0;
  background: transparent;
  font: inherit;
  padding: 2px 0;
  cursor: pointer;
  color: var(--el-color-primary);
}
button:disabled { cursor: default; color: inherit; }
button:hover:not(:disabled) { text-decoration: underline; }
.sse-pause { margin-left: auto; }
.sse-notice, .sse-error { margin-top: 4px; color: var(--secondary-text); overflow-wrap: anywhere; }
.sse-error { color: var(--el-color-danger); }
.sse-event { position: relative; margin-left: 5px; padding-left: 12px; border-left: 1px solid var(--border-color); }
.sse-event::before {
  content: '';
  position: absolute;
  top: 12px;
  left: -4px;
  width: 7px;
  height: 7px;
  background: var(--el-color-primary);
  border-radius: 50%;
}
.sse-event-head { flex-wrap: wrap; overflow-wrap: anywhere; }
.sse-event.is-target { background: var(--primary-muted-bg-strong); border-left-color: var(--el-color-primary); }
.sse-time { color: var(--editor-text-color); }
</style>
