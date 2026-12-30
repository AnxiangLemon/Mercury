<template>
  <section class="network-usage diagnostics-stack">
    <div class="diag-tools">
      <el-button size="small" :type="running ? 'default' : 'primary'" @click="running ? stop() : start()">
        {{ running ? '停止统计' : samples.length ? '继续统计' : '开始统计' }}
      </el-button>
      <el-button size="small" :disabled="!samples.length" @click="reset">清空</el-button>
      <span v-if="stateLabel" class="subtle" role="status">{{ stateLabel }}</span>
      <span v-if="running" class="live-label"><i />每秒更新</span>
      <div class="spacer" />
      <el-button size="small" :disabled="!samples.length" @click="saveReport('network-usage.json',usageReport(samples))">导出统计</el-button>
    </div>
    <p v-if="error" role="alert" class="danger">{{ error }}</p>
    <div class="diag-metrics">
      <div><span>接收速率</span><strong class="rx">{{ latest ? size(latest.rxRate) + '/s' : '—' }}</strong></div>
      <div><span>发送速率</span><strong class="tx">{{ latest ? size(latest.txRate) + '/s' : '—' }}</strong></div>
      <div><span>累计接收</span><strong>{{ size(total.received) }}</strong></div>
      <div><span>累计发送</span><strong>{{ size(total.sent) }}</strong></div>
    </div>
    <div class="usage-body">
      <div class="diag-box plot-card">
        <header><b>最近 60 次采样</b><span v-if="plot.length" class="subtle">峰值 {{ size(peak) }}/s</span>
          <div class="spacer"/><span class="rx">● 接收</span><span class="tx">● 发送</span>
        </header>
        <div class="plot" :data-samples="samples.length" role="img" aria-label="接收与发送速率趋势">
          <svg v-if="plot.length" viewBox="0 0 600 180" preserveAspectRatio="none">
            <line v-for="y in [0,45,90,135,180]" :key="y" :x1="0" :x2="600" :y1="y" :y2="y" stroke="var(--border-color)" />
            <path :d="area('rxRate')" class="rx" fill="currentColor" opacity=".11"/>
            <path :d="area('txRate')" class="tx" fill="currentColor" opacity=".09"/>
            <polyline :points="line('rxRate')" class="rx" fill="none" stroke="currentColor" stroke-width="2" vector-effect="non-scaling-stroke"/>
            <polyline :points="line('txRate')" class="tx" fill="none" stroke="currentColor" stroke-width="2" vector-effect="non-scaling-stroke"/>
          </svg>
          <div v-else class="plot-empty">
            <el-icon :size="32"><TrendCharts /></el-icon>
            <strong>{{ running ? '正在读取两次计数的差值…' : '查看这台电脑的网络用量' }}</strong>
            <span>只读取 Windows 收发计数，不读取报文、地址或应用内容。</span>
          </div>
        </div>
        <div class="diag-tools subtle"><span>{{ plot[0] ? formatClock(plot[0].at) : '开始' }}</span><div class="spacer" />{{ latest ? formatClock(latest.at) : '当前' }}</div>
      </div>
      <div class="diag-box usage-summary">
        <header><b>区间统计</b></header>
        <dl>
          <dt>统计时长</dt><dd>{{ quantity(total.durationMs/1000) }} 秒</dd>
          <dt>接收包数</dt><dd>{{ quantity(total.rxPackets) }}</dd>
          <dt>发送包数</dt><dd>{{ quantity(total.txPackets) }}</dd>
          <dt>本机丢弃</dt><dd>{{ quantity(total.discarded) }}</dd>
          <dt>接口错误</dt><dd>{{ quantity(total.errors) }}</dd>
          <dt>采样数</dt><dd>{{ quantity(samples.length) }}</dd>
        </dl>
        <p class="diag-hint">丢弃与错误是本机接口的计数，不能用于推断端到端丢包率。</p>
      </div>
    </div>
    <p class="diag-hint">合计当前已连接的硬件接口，不包含回环。没有硬件接口时使用其他活动接口，虚拟接口可能重复计量。休眠或接口变化会重置采样基准。保留最近 3,600 次采样，切换页面自动暂停。</p>
  </section>
</template>

<script setup>
import { computed, ref, shallowRef, onDeactivated, onUnmounted, watch } from 'vue'
import { TrendCharts } from '@element-plus/icons-vue'
import { NetworkTotals } from '@/desktop/api'
import { quantity, size, usageInterval, usageReport } from '@/utils/diagnostics'
import { saveReport } from '@/composables/useDiagnostics'
import { formatClock } from '@/utils/sniff'
const props = defineProps({visible:Boolean})
const running = ref(false), error = ref(''), stateLabel = ref('')
const samples = shallowRef([])
const plot = computed(()=>samples.value.slice(-60))
const latest = computed(()=>samples.value.at(-1))
const peak = computed(()=>plot.value.reduce((a,v)=>Math.max(a,v.rxRate,v.txRate),0))
const total = computed(()=>samples.value.reduce((a,p)=>{
  for (const key of Object.keys(a)) a[key]+=p[key]
  return a
},{ durationMs:0, received:0, sent:0, rxPackets:0, txPackets:0, discarded:0, errors:0 }))

const points = field => {
  const rows = plot.value
  const step = 600 / rows.length
  return rows.map((v,i)=>[(i+1)*step, 178 - (v[field]/(peak.value||1))*174])
}
function line(field) {
  const p = points(field)
  if (!p.length) return ''
  return [[0,p[0][1]], ...p].map(([x,y])=>x+','+y).join(' ')
}
function area(field) {
  const p = points(field)
  if (!p.length) return ''
  return 'M0,180 L'+line(field)+' L600,180Z'
}

let timer, generation = 0, last
function stop(){
  generation++
  clearTimeout(timer)
  running.value = false
  last = null
  if (stateLabel.value) stateLabel.value = '已暂停'
}
function reset(){
  stop()
  samples.value = []
  stateLabel.value = error.value = ''
}
function start() {
  if (!props.visible || running.value) return
  running.value = true
  error.value = ''
  void sample(++generation)
}
async function sample(session) {
  try {
    const current = await NetworkTotals()
    if (session !== generation) return
    const interval = usageInterval(last,current)
    if (interval) samples.value = [...samples.value.slice(-3599),{at:Date.now(),...interval}]
    stateLabel.value = !current.adapters ? '没有活动接口' : current.adapters+' 个'+(current.physical ? '硬件' : '逻辑')+'接口'
    last = current
    timer = setTimeout(()=>void sample(session),1000)
  } catch(e) {
    if (session === generation) {stop(); error.value=String(e)}
  }
}
watch(()=>props.visible, visible=>{ if (!visible) stop() })
onDeactivated(stop)
onUnmounted(stop)
</script>
<style scoped>
.network-usage {overflow:auto}
.usage-body{display:grid;grid-template-columns:minmax(0,1fr) minmax(202px,24%);gap:12px;flex:1;min-height:252px}
.plot-card,.usage-summary{padding:16px;display:flex;flex-direction:column}
.plot-card .plot{position:relative;flex:1;min-height:142px;margin:18px 0 8px}
.plot svg,.plot-empty{position:absolute;inset:0;height:100%;width:100%}
.plot-empty{display:flex;align-items:center;justify-content:center;flex-direction:column;gap:12px;color:var(--secondary-text);text-align:center;line-height:1.6}
.plot-empty strong{font-size:14px;color:var(--text-color)}
header{display:flex;gap:14px;align-items:center}
.rx{color:var(--status-success-fg)}
.tx{color:var(--el-color-primary)}
.live-label{color:var(--status-success-fg);display:inline-flex;gap:6px;align-items:center}
.live-label i{width:7px;height:7px;border-radius:50%;background:currentColor}
.usage-summary dl{display:grid;grid-template-columns:auto 1fr;gap:14px;margin:18px 0}
dt{color:var(--secondary-text)}
dd{margin:0;text-align:right;font-variant-numeric:tabular-nums}
.usage-summary p{margin-top:auto}
@media(max-height:650px){.usage-summary dl{gap:9px}.plot-card,.usage-summary{padding:11px}}
</style>
