<template>
  <section class="sniff-waterfall" aria-label="请求阶段耗时">
    <div class="timing-summary">
      <span>{{ session.streaming ? '已用时' : '总耗时' }} <strong>{{ ms(chart.total) }}</strong></span>
      <span>{{ state }}</span>
    </div>
    <div v-if="!chart.rows.length" class="timing-empty">
      {{ loading ? '正在读取阶段耗时…' : '本次会话没有完整的阶段耗时记录。' }}
    </div>
    <template v-else>
      <div class="timing-meta">
        <span>上游协议 {{ session.timings.upstreamVersion || '未记录' }}</span>
        <span>{{ connection }}</span>
      </div>
      <div class="timing-grid">
        <div class="timing-row timing-axis" aria-hidden="true">
          <span>阶段</span>
          <div><span>0</span><span>{{ ms(chart.total) }}</span></div>
          <span>用时</span>
        </div>
        <div
          v-for="row in chart.rows" :key="row.key" class="timing-row"
          :data-phase="row.key" :title="row.hint"
        >
          <span>{{ row.label }}</span>
          <div class="timing-track" aria-hidden="true">
            <i v-if="row.ms !== null" :style="bar(row)" />
          </div>
          <span>{{ ms(row.ms) }}</span>
        </div>
      </div>
      <div class="timing-meta timing-markers">
        <span>响应头到达 <b>{{ ms(chart.headers) }}</b></span>
        <span>首段正文 <b>{{ ms(chart.firstBody) }}</b></span>
      </div>
      <p>到达时间从请求开始计算。— 表示无需此阶段或未记录，0 ms 表示计时结果为零。</p>
    </template>
    <el-button size="small" link type="primary" class="sniff-analyze" @click="$emit('analyze')">
      在 Diagnostics 中分析
    </el-button>
  </section>
</template>

<script setup>
import { computed } from 'vue'
import { sniffWaterfall } from '@/utils/sniffTiming.js'

const props = defineProps({ session: { type: Object, required: true }, loading: Boolean })
defineEmits(['analyze'])
const chart = computed(() => sniffWaterfall(props.session))
const ms = n => n == null ? '—' : n + ' ms'
const state = computed(() => {
  const row = props.session
  if (row.error) return '发生错误'
  if (row.streaming) return '传输中'
  if (row.tunneled) return '隧道转发'
  if (row.statusCode === 101) return '协议升级'
  return row.statusCode ? '已完成' : '未记录结束状态'
})
const connection = computed(() => {
  const reused = props.session.timings?.reused
  return reused == null ? '连接复用情况未记录' : reused ? '复用连接' : '新建连接'
})
function bar(row) {
  const scale = 100 / (chart.value.total || 1)
  return { left: 'min(' + row.start * scale + '%, 100% - 1px)', width: row.ms * scale + '%' }
}
</script>

<style scoped>
.sniff-waterfall {
  overflow: auto;
  padding: 14px;
  color: var(--editor-text-color);
  font-size: var(--sniff-fs-sm, 13px);
  font-variant-numeric: tabular-nums;
}
.timing-summary, .timing-meta {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 6px 16px;
}
.timing-summary { justify-content: space-between; }
.sniff-analyze { margin-top: 12px; }
.timing-summary strong { margin-left: 6px; font-size: 1.3em; }
.timing-meta, .timing-empty, .timing-axis, p { color: var(--secondary-text); }
.timing-meta, .timing-empty { margin-top: 10px; }
.timing-grid {
  display: grid;
  grid-template-columns: max-content minmax(48px, 1fr) max-content;
  gap: 0 12px;
  padding: 14px 0;
  margin-top: 12px;
  border-block: 1px solid var(--border-color);
}
.timing-row { display: grid; grid-template-columns: subgrid; grid-column: 1 / -1; align-items: center; min-height: 32px; }
.timing-row > :last-child { text-align: right; }
.timing-axis { font-size: .92em; }
.timing-axis div { display: flex; justify-content: space-between; gap: 4px; }
.timing-track {
  height: 10px;
  position: relative;
  overflow: hidden;
  background: color-mix(in srgb, var(--secondary-text) 10%, transparent);
  border-radius: 2px;
}
.timing-track i { position: absolute; height: 100%; min-width: 1px; background: var(--primary-color); border-radius: 2px; }
[data-phase="wait"] i { background: var(--status-warning-fg, #bc7c14); }
[data-phase="receive"] i { background: var(--status-success-fg, #25866b); }
.timing-markers b { font-weight: 500; color: var(--editor-text-color); }
p { font-size: .92em; line-height: 1.65; margin: 8px 0 0; }
</style>
