<template>
  <el-dialog
    v-model="open"
    title="抓包诊断"
    width="720px"
    class="workbench-dialog sniff-health-panel"
    append-to-body
    destroy-on-close
  >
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
    <template #footer>
      <span class="health-stamp">仅检查本机状态{{ stamp ? ' · 更新于 ' + stamp : '' }}</span>
      <el-button :loading="loading" :icon="Refresh" @click="refresh">刷新</el-button>
      <el-button type="primary" @click="open = false">关闭</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, ref, watch } from 'vue'
import { Refresh } from '@element-plus/icons-vue'
import * as api from '@/desktop/api'
import { captureHealthGroups, healthLabels, readCaptureHealth } from '@/utils/captureHealth'

const open = defineModel({ type: Boolean, default: false })
const props = defineProps({ port: Number, configuredSsl: Boolean })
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
  if (!visible) return
  report.value = null
  stamp.value = ''
  onCleanup(() => { revision++ })
  void refresh()
}, { immediate: true })
</script>

<style scoped>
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

@media (max-width: 560px) {
  .health-summary strong, .health-stamp { flex-basis: 100%; text-align: left; }
  li { grid-template-columns: 1fr 54px; gap: 4px; }
  .health-detail { grid-column: 1 / -1; }
}
</style>
