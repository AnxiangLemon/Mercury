<template>
  <div class="timings selectable">
    <dl v-if="rows.length" class="timing-list">
      <template v-for="row in rows" :key="row.label">
        <dt>{{ row.label }}</dt>
        <dd>
          <span class="timing-track"><span :style="{ marginLeft: `${row.start}%`, width: `${row.width}%` }" /></span>
          <span class="timing-value">{{ row.ms.toFixed(1) }} ms</span>
        </dd>
      </template>
    </dl>
    <dl class="timing-meta">
      <template v-for="[label, value] in meta" :key="label"><dt>{{ label }}</dt><dd>{{ value }}</dd></template>
    </dl>
    <p class="timing-note">
      发送与等待计至收到响应头，读取响应包含正文处理。
      <template v-if="response.timings?.connectMayIncludeProxy">连接时间包含适用的代理协商和 TLS 握手。</template>
      <template v-else-if="response.timings?.connectIncludesTls">TCP 建连与 TLS 握手合并计时。</template>
    </p>
    <template v-if="response.redirects?.length">
      <h4>重定向</h4>
      <ol class="timing-redirects">
        <li v-for="(hop, index) in response.redirects" :key="index">
          <strong>{{ hop.statusCode }}</strong> {{ hop.url }}
          <span v-if="Number.isFinite(hop.durationMs)" class="timing-hop"> · {{ hop.durationMs.toFixed(1) }} ms · {{ hop.reused ? '复用' : '新建' }}</span>
        </li>
        <li v-if="response.finalUrl"><strong>{{ response.statusCode || '失败' }}</strong> {{ response.finalUrl }}</li>
      </ol>
    </template>
  </div>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({ response: { type: Object, required: true } })
const rows = computed(() => {
  const timings = props.response.timings
  if (!timings) return []
  const connect = timings.connectMayIncludeProxy ? '连接含代理' : timings.connectIncludesTls ? 'TCP 与 TLS' : 'TCP 连接'
  const phases = [['prepare', '本地准备'], ['dns', 'DNS'], ['connect', connect], ['tls', 'TLS 握手'], ['ttfb', '发送与等待'], ['download', '读取响应']]
  const total = phases.reduce((sum, [key]) => sum + (timings[key] || 0), 0) || 1
  let offset = 0
  return phases.filter(([key]) => Number.isFinite(timings[key])).map(([key, label]) => {
    const ms = timings[key] || 0
    const row = { label, ms, start: (offset / total) * 100, width: (ms / total) * 100 }
    offset += ms
    return row
  })
})
const meta = computed(() => {
  const { timings, protocol, remoteAddr } = props.response
  return [
    ['总耗时', timings && `${timings.total.toFixed(1)} ms`],
    ['协议', protocol],
    ['远端地址', remoteAddr],
    ['最终连接', typeof timings?.reused === 'boolean' && (timings.reused ? '复用' : '新建')],
  ].filter(([, value]) => value)
})
</script>

<style scoped>
.timings { flex: 1; min-height: 0; overflow: auto; padding: 12px 16px; font-size: 12px; }
.timings h4 { margin: 14px 0 6px; font-size: 12px; color: var(--secondary-text); }
dl { display: grid; grid-template-columns: 84px 1fr; gap: 6px 10px; max-width: 640px; margin: 0; }
dt { color: var(--secondary-text); }
dd { display: flex; align-items: center; gap: 10px; min-width: 0; margin: 0; overflow-wrap: anywhere; }
.timing-meta { margin-top: 14px; }
.timing-track { flex: 1; height: 6px; overflow: hidden; border-radius: 3px; background: var(--tree-hover); }
.timing-track > span { display: block; min-width: 1px; height: 100%; border-radius: 3px; background: var(--primary-color); }
.timing-value { width: 76px; text-align: right; font-variant-numeric: tabular-nums; }
.timing-hop, .timing-note { color: var(--secondary-text); }
.timing-note { line-height: 1.6; margin: 10px 0 0; }
.timing-redirects { margin: 0; padding-left: 20px; line-height: 1.8; overflow-wrap: anywhere; font-family: var(--font-mono); }
</style>
