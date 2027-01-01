<template>
  <el-dialog
    v-model="open"
    title="抓包诊断"
    width="720px"
    class="workbench-dialog sniff-health-panel"
    append-to-body
    destroy-on-close
  >
    <el-tabs v-model="tab" class="health-tabs">
      <el-tab-pane label="状态检查" name="health">
        <div class="health-content" :aria-busy="loading">
          <p v-if="!report" role="status">正在读取本机抓包状态…</p>
          <p v-else-if="report.unavailable" class="health-note" role="alert">
            暂时无法读取抓包状态，请稍后刷新。当前抓包和系统设置未更改。
          </p>
          <template v-else>
            <div class="health-summary" role="status">
              <strong>{{ report.running ? '正在抓包' : report.draining ? '正在保存记录' : '监听已停止' }}</strong>
              <span v-for="(label, state) in healthLabels" :key="state" class="health-badge" :class="state">
                {{ label }} {{ counts[state] }}
              </span>
            </div>
            <p v-if="report.partial" class="health-note" role="alert">
              只能读取基础状态，部分检查结果未知。请刷新重试。
            </p>
            <section v-for="group in groups" :key="group.title">
              <h3>{{ group.title }}</h3>
              <ul>
                <li v-for="row in group.rows" :key="row.label">
                  <span class="health-label">{{ row.label }}</span>
                  <span class="health-badge" :class="row.state">{{ healthLabels[row.state] }}</span>
                  <span class="health-detail">{{ row.detail }}</span>
                </li>
              </ul>
            </section>
          </template>
        </div>
      </el-tab-pane>
      <el-tab-pane label="性能与存储" name="monitor">
        <section class="capture-monitor health-content" :aria-busy="monitorBusy" aria-label="性能与存储">
          <p v-if="!monitor" role="status">正在读取监控数据…</p>
          <p v-else-if="monitor.unavailable" class="health-note" role="alert">
            暂时无法读取监控数据，将自动重试。当前抓包不受影响。
          </p>
          <template v-else>
            <div class="health-summary">
              <strong>抓包性能</strong>
              <span class="health-badge" :class="monitor.running ? 'ok' : 'off'">{{ monitor.status }}</span>
            </div>
            <dl class="monitor-rates">
              <div v-for="[label, value] in monitor.rates" :key="label">
                <dt>{{ label }}</dt><dd>{{ value }}</dd>
              </div>
            </dl>
            <dl class="monitor-counters">
              <div v-for="[label, value] in monitor.counters" :key="label">
                <dt>{{ label }}</dt><dd>{{ value }}</dd>
              </div>
            </dl>
            <p class="monitor-hint">上下行包含协议开销。记录和丢弃次数从每次启动抓包时算起，不含导入的历史。</p>
            <p v-if="monitor.warnings.length" class="health-note" role="status">{{ monitor.warnings.join(' ') }}</p>
            <section v-for="[label, gauges] in [['暂存与排队', monitor.pressure], ['普通历史', monitor.storage]]" :key="label">
              <h3>{{ label }}</h3>
              <div class="monitor-gauges">
                <div v-for="gauge in gauges" :key="gauge.key" :data-metric="gauge.key">
                  <span>{{ gauge.label }}</span><b>{{ gauge.text }}</b>
                  <progress v-if="gauge.valid" :aria-label="gauge.label" :value="gauge.value" :max="gauge.limit" />
                </div>
              </div>
            </section>
            <p class="monitor-hint">{{ monitor.retention }}</p>
            <div class="monitor-disk">
              <span>数据库及 WAL <b>{{ monitor.database }}</b></span>
              <span>数据盘可用 <b>{{ monitor.available }}</b></span>
            </div>
            <p class="monitor-hint">历史额度按保留内容估算。数据库大小不含外部正文文件。</p>
          </template>
        </section>
      </el-tab-pane>
    </el-tabs>
    <template #footer>
      <template v-if="tab === 'monitor'">
        <span class="health-stamp">约每 2 秒更新{{ monitorStamp ? ' · 更新于 ' + monitorStamp : '' }}</span>
        <el-button :disabled="monitorBusy" :icon="Refresh" @click="refreshMonitor">刷新</el-button>
      </template>
      <template v-else>
        <span class="health-stamp">仅检查本机状态{{ stamp ? ' · 更新于 ' + stamp : '' }}</span>
        <el-button :loading="loading" :icon="Refresh" @click="refresh">刷新</el-button>
      </template>
      <el-button type="primary" @click="open = false">关闭</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, onActivated, onDeactivated, ref, watch } from 'vue'
import { Refresh } from '@element-plus/icons-vue'
import * as api from '@/desktop/api'
import { useCaptureMonitor } from '@/composables/useCaptureMonitor'
import { captureHealthGroups, healthLabels, readCaptureHealth } from '@/utils/captureHealth'

const open = defineModel({ type: Boolean, default: false })
const props = defineProps({ port: Number, configuredSsl: Boolean })
const tab = ref('health'), active = ref(true)
onActivated(() => { active.value = true })
onDeactivated(() => { active.value = false })
const monitorVisible = computed(() => open.value && tab.value === 'monitor' && active.value)
const { report: monitor, busy: monitorBusy, stamp: monitorStamp, refresh: refreshMonitor } =
  useCaptureMonitor(monitorVisible, api)
const report = ref(null)
const loading = ref(false)
const stamp = ref('')
const groups = computed(() => report.value && !report.value.unavailable
  ? captureHealthGroups(report.value, props.configuredSsl) : [])
const counts = computed(() => {
  const totals = { ok: 0, error: 0, off: 0, unknown: 0 }
  for (const { rows } of groups.value) {
    for (const row of rows) totals[row.state]++
  }
  return totals
})

let revision = 0
async function refresh() {
  const id = ++revision
  loading.value = true
  const result = await readCaptureHealth(api, props.port)
  if (id !== revision) return
  report.value = result
  stamp.value = result.unavailable ? '' : new Date().toLocaleTimeString('zh-CN', { hour12: false })
  loading.value = false
}

watch(open, (visible, _, onCleanup) => {
  tab.value = 'health'
  if (!visible) return
  report.value = null
  stamp.value = ''
  onCleanup(() => { revision++ })
  void refresh()
}, { immediate: true })
</script>

<style scoped>
.health-tabs { margin-top: -10px; }
.health-content { color: var(--text-color); font-size: 13px; line-height: 1.5; }
.health-summary { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.health-summary strong { margin-right: auto; font-size: 15px; }
.health-note { padding: 8px 12px; border-radius: 6px; background: var(--status-warning-bg); color: var(--status-warning-fg); }
h3 { margin: 18px 0 6px; font-size: 13px; }
ul { list-style: none; padding: 0; margin: 0; border: 1px solid var(--divider-color); border-radius: 8px; }
li { display: grid; grid-template-columns: 84px 54px minmax(0, 1fr); align-items: baseline; gap: 10px; padding: 8px 12px; }
li + li { border-top: 1px solid var(--divider-color); }
.health-label { font-weight: 500; }
.health-badge { font-size: 12px; line-height: 20px; padding: 0 8px; border-radius: 5px; text-align: center; white-space: nowrap; }
.ok { background: var(--status-success-bg); color: var(--status-success-fg); }
.error { background: var(--status-error-bg); color: var(--status-error-fg); }
.off { background: var(--status-idle-bg); color: var(--status-idle-fg); }
.unknown { background: var(--status-warning-bg); color: var(--status-warning-fg); }
.health-detail { color: var(--secondary-text); overflow-wrap: anywhere; }
.health-stamp { margin-right: auto; align-self: center; color: var(--secondary-text); font-size: 12px; }
.capture-monitor { font-variant-numeric: tabular-nums; }
.monitor-rates, .monitor-counters { display: grid; gap: 10px; margin: 12px 0 0; }
.monitor-rates { grid-template-columns: repeat(3, minmax(0, 1fr)); }
.monitor-rates div { padding: 10px 12px; border: 1px solid var(--divider-color); border-radius: 8px; }
.monitor-counters { grid-template-columns: repeat(5, auto); }
dt, .monitor-hint { color: var(--secondary-text); font-size: 12px; }
dd { font-weight: 600; margin: 2px 0 0; overflow-wrap: anywhere; font-size: 15px; }
.monitor-rates dd { font-size: 18px; }
.monitor-hint { margin: 8px 0 0; }
.monitor-gauges, .monitor-disk { display: grid; grid-template-columns: 1fr 1fr; gap: 8px 24px; }
.monitor-gauges div, .monitor-disk span { display: flex; gap: 4px 8px; flex-wrap: wrap; align-items: baseline; }
.capture-monitor b { margin-left: auto; font-weight: 500; }
.monitor-gauges progress { width: 100%; height: 6px; accent-color: var(--el-color-primary); appearance: none; }
.monitor-gauges progress::-webkit-progress-bar { border-radius: 4px; background: var(--divider-color); }
.monitor-gauges progress::-webkit-progress-value { border-radius: 4px; background: var(--el-color-primary); }
.monitor-disk { margin-top: 12px; border-top: 1px solid var(--divider-color); padding-top: 12px; }

@media (min-width: 561px) and (max-height: 700px) {
  .health-tabs :deep(.el-tabs__header) { margin-bottom: 8px; }
  .monitor-rates, .monitor-counters { margin-top: 6px; }
  .monitor-rates div { display: flex; align-items: baseline; justify-content: space-between; padding: 5px 8px; gap: 4px; }
  .monitor-rates dd { margin: 0; font-size: 15px; }
  .capture-monitor h3 { margin: 8px 0 3px; }
  .monitor-hint { margin-top: 4px; }
  .monitor-disk { margin-top: 6px; padding-top: 6px; }
}

@media (max-width: 560px) {
  .monitor-counters { grid-template-columns: repeat(2, 1fr); }
  .monitor-rates, .monitor-disk, .monitor-gauges { grid-template-columns: 1fr; }
  .monitor-rates div { display: flex; justify-content: space-between; align-items: baseline; }
  .monitor-rates dd { font-size: 15px; }
  .health-summary strong, .health-stamp { flex-basis: 100%; text-align: left; }
  li { grid-template-columns: 1fr 54px; gap: 4px; }
  .health-detail { grid-column: 1 / -1; }
}
</style>
