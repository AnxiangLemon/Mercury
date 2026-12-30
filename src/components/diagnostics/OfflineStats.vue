<template>
  <section class="trace-stats diagnostics-stack">
    <div v-if="!trace" class="diag-empty">
      <el-icon :size="36"><Histogram /></el-icon>
      <strong>查看离线流量分布</strong>
      <p>打开或拖入本机 PCAP / PCAPNG 文件，按时间查看包数、字节和截短记录。<br>只读取文件结构、长度和时间，不解析地址、端口或报文内容。</p>
      <div class="diag-tools">
        <el-button type="primary" size="small" @click="$emit('open')">选择 PCAP 文件</el-button>
        <el-button size="small" @click="$emit('sample')">查看统计示例</el-button>
      </div>
    </div>
    <template v-else>
      <div class="diag-tools">
        <b class="source-name" :title="trace.name">{{ trace.name }}</b><span class="subtle">{{ trace.format }}</span>
        <div class="spacer" />
        <el-button size="small" @click="saveReport('traffic-stats.json',traceReport(trace))">导出统计</el-button>
        <el-button size="small" @click="$emit('close')">关闭文件</el-button>
      </div>
      <div class="diag-metrics">
        <div><span>总包数</span><strong data-total-packets>{{ quantity(trace.packets) }}</strong></div>
        <div><span>原始字节量</span><strong>{{ size(trace.bytes) }}</strong></div>
        <div><span>文件留存字节量</span><strong>{{ size(trace.capturedBytes) }}</strong></div>
        <div><span>有时间记录的跨度</span><strong>{{ duration == null ? '—' : formatDuration(duration) }}</strong></div>
      </div>
      <div class="trace-detail">
        <div class="diag-box chart">
          <div class="diag-tools">
            <b>时间分布</b><div class="spacer" />
            <el-radio-group v-model="metric" size="small" aria-label="统计指标">
              <el-radio-button value="bytes">字节</el-radio-button>
              <el-radio-button value="packets">包数</el-radio-button>
            </el-radio-group>
          </div>
          <template v-if="trace.bins.length">
            <div class="chart-value">
              <span>区间 {{ index+1 }} / {{ trace.bins.length }}</span>
              <b>{{ timeLabel(active) }}</b>
              <span>{{ quantity(active.packets) }} 包</span><span>{{ size(active.bytes) }}</span>
            </div>
            <div class="bins" aria-label="分时区间">
              <button v-for="(bin,i) in trace.bins" :key="bin.startMs" type="button" :class="{selected:index===Number(i)}"
                :aria-label="timeLabel(bin)+'，'+bin.packets+' 包，'+size(bin.bytes)" :aria-pressed="index===Number(i)"
                :tabindex="index===Number(i) ? 0 : -1" @click="index=Number(i)" @mouseenter="index=Number(i)"
                @keydown.left.prevent="step(-1)" @keydown.right.prevent="step(1)">
                <i :style="{height:100*bin[metric]/(maximum || 1)+'%'}" />
              </button>
            </div>
            <div class="diag-tools subtle"><span>{{ formatClock(trace.firstMs) }}</span><div class="spacer"/><span>峰值 {{ metric==='bytes' ? size(maximum) : quantity(maximum)+' 包' }}</span><div class="spacer"/><span>{{ formatClock(trace.lastMs) }}</span></div>
          </template>
          <div v-else class="no-time">没有带时间戳的记录，无法生成时间分布。</div>
        </div>
        <div class="diag-box link-list">
          <b>记录明细</b>
          <div class="stat-row"><span>截短记录</span><b>{{ quantity(trace.truncated) }}</b></div>
          <div class="stat-row"><span>无时间戳</span><b>{{ quantity(trace.untimed) }}</b></div>
          <div class="subtle grouped">链路类型</div>
          <div v-for="link in trace.links" :key="link.type" class="stat-row">
            <span>{{ link.type }}</span><span>{{ quantity(link.packets) }} 包 · {{ size(link.bytes) }}</span>
          </div>
        </div>
      </div>
      <p class="diag-hint">柱形表示每个时间段的总量。无时间戳记录只计入总数。截短表示文件未保存该包的全部字节，不代表网络丢包。导出会移除文件名和绝对时间。</p>
    </template>
  </section>
</template>

<script setup>
import { ref, computed, watch, nextTick } from 'vue'
import { Histogram } from '@element-plus/icons-vue'
import { formatClock, formatDuration } from '@/utils/sniff'
import { traceReport, quantity, size } from '@/utils/diagnostics'
import { saveReport } from '@/composables/useDiagnostics'
const props = defineProps({trace:Object})
defineEmits(['open','sample','close'])
const index = ref(0), metric=ref('bytes')
const duration = computed(()=>props.trace?.lastMs == null || props.trace?.firstMs == null ? null : Math.round((props.trace.lastMs-props.trace.firstMs)*100)/100)
const active = computed(()=>props.trace?.bins[index.value])
const maximum = computed(()=>Math.max(0,...(props.trace?.bins || []).map(b=>b[metric.value])))
watch([()=>props.trace,metric],()=>{
  const bins = props.trace?.bins ?? []
  index.value = Math.max(0,bins.findIndex(b=>b[metric.value]===maximum.value))
},{immediate:true})
const timeLabel = ({startMs,endMs})=>formatClock(startMs)+'.'+String(((startMs%1000)+1000)%1000).padStart(3,'0')+' · '+quantity(endMs-startMs)+' ms'
async function step(offset) {
  index.value=Math.max(0, Math.min(index.value+offset, props.trace.bins.length-1))
  await nextTick()
  const el=document.querySelector('.trace-stats .bins button.selected')
  if (el instanceof HTMLElement) el.focus()
}
</script>
<style scoped>
.trace-stats {overflow:auto}
.source-name{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;max-width:50%}
.trace-detail{display:grid;grid-template-columns:minmax(0,1fr) minmax(222px,27%);gap:12px;min-height:230px;flex:1}
.chart,.link-list{padding:16px;display:flex;flex-direction:column;min-width:0}
.link-list{overflow:auto;gap:14px}
.chart-value{display:flex;align-items:center;gap:18px;flex-wrap:wrap;color:var(--secondary-text);margin:14px 0}
.chart-value b{color:var(--text-color)}
.bins{display:flex;flex:1;gap:2px;min-height:86px;border-bottom:1px solid var(--border-color);margin:6px 0 12px;background:repeating-linear-gradient(to top, transparent 0,transparent calc(25% - 1px),var(--border-color) calc(25% - 1px),var(--border-color) 25%)}
.bins button{display:flex;flex:1;align-items:end;height:100%;min-width:0;background:none;border:none;padding:0;cursor:pointer}
.bins i{display:block;width:100%;background:var(--el-color-primary);opacity:.45;border-radius:2px 2px 0 0;min-height:1px}
.bins button.selected{background:var(--tree-hover)}
.bins button.selected i{opacity:1}
.stat-row{display:flex;gap:10px;justify-content:space-between;font-variant-numeric:tabular-nums}
.grouped{border-top:1px solid var(--border-color);padding-top:14px}
.no-time{margin:auto;color:var(--secondary-text)}
</style>
