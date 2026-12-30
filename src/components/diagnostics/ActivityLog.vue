<template>
  <div class="activity diagnostics-stack">
    <div class="diag-tools">
      <el-radio-group v-model="protocol" size="small" aria-label="协议">
        <el-radio-button v-for="item in ['全部','WS','SSE','gRPC']" :key="item" :value="item">{{ item }}</el-radio-button>
      </el-radio-group>
      <el-select v-model="stage" size="small" style="width:112px" placeholder="所有事件" aria-label="事件类型">
        <el-option label="所有事件" value="" />
        <el-option v-for="(label,key) in eventNames" :key="key" :value="key" :label="label" />
      </el-select>
      <div class="spacer" />
      <el-button size="small" :type="paused ? 'primary' : 'default'" @click="paused = !paused">{{ paused ? '继续记录' : '暂停记录' }}</el-button>
      <el-button size="small" :disabled="!events.length" @click="clear">清空</el-button>
      <el-button size="small" :disabled="!filtered.length" @click="saveReport('client-activity.json',activityReport(filtered))">导出摘要</el-button>
    </div>
    <div class="diag-metrics">
      <div><span>发送消息</span><strong>{{ quantity(summary.sent) }}</strong></div>
      <div><span>接收消息</span><strong>{{ quantity(summary.received) }}</strong></div>
      <div><span>已统计的消息大小</span><strong>{{ size(summary.bytes) }}</strong></div>
      <div><span>错误事件</span><strong :class="{danger:summary.faults}">{{ summary.faults }}</strong></div>
    </div>
    <div v-if="!filtered.length" class="diag-empty">
      <el-icon :size="34"><Connection /></el-icon>
      <strong>{{ paused ? '记录已暂停' : events.length ? '没有符合筛选条件的事件' : '等待 Client 的连接事件' }}</strong>
      <p>在 Client 使用 WebSocket、SSE 或 gRPC 后，可在这里查看时间、状态和消息大小。<br>只记录应用内的事件，不保存连接地址、请求头或消息内容。</p>
      <el-button v-if="!events.length && !paused" size="small" type="primary" @click="$emit('client')">打开 Client</el-button>
      <el-button v-if="events.length" size="small" @click="protocol='全部'; stage=''">重置筛选</el-button>
    </div>
    <div v-else class="event-table diag-box">
      <div class="event-grid diag-head"><span>时间</span><span>协议</span><span>事件</span><span>状态码</span><span>数量</span><span>消息大小</span><span>耗时</span></div>
      <div class="event-scroll">
        <div v-for="row in visible" :key="row.id" class="event-grid event-row">
          <span>{{ formatClock(row.at) }}.{{ String(row.at%1000).padStart(3,'0') }}</span>
          <b>{{ row.kind }}</b>
          <span :class="{danger:row.stage==='error',accent:row.stage==='receive'}">{{ eventNames[row.stage] }}</span>
          <span>{{ row.status ?? '—' }}</span>
          <span>{{ row.count }}</span>
          <span>{{ size(row.bytes) }}</span>
          <span>{{ row.durationMs == null ? '—' : formatDuration(row.durationMs) }}</span>
        </div>
      </div>
      <el-pagination v-if="filtered.length>pageSize" v-model:current-page="page" size="small" :page-size="pageSize" :total="filtered.length" layout="prev, pager, next" />
    </div>
    <div class="diag-tools subtle">
      <span :class="{accent:!paused}">{{ paused ? '已暂停' : '正在记录' }}</span>
      <span>{{ filtered.length }} 条，退出自动清除</span>
      <span v-if="evicted">已移出 {{ evicted }} 条较早记录</span>
      <div class="spacer" />
      <span>保留最近</span>
      <el-select :model-value="eventLimit" size="small" style="width:106px" aria-label="保留事件数" @change="setEventLimit">
        <el-option v-for="v in [500,2000,10000]" :key="v" :value="v" :label="quantity(v)+' 条'" />
      </el-select>
    </div>
    <p class="diag-hint">收发消息按实际业务数据计量；高频事件会合并。状态码依次使用连接时的 HTTP 状态、gRPC 结束状态或 WebSocket 关闭码。导出仅含相对时间和统计字段。</p>
  </div>
</template>

<script setup>
import { ref, computed, watch } from 'vue'
import { Connection } from '@element-plus/icons-vue'
import { events, paused, eventLimit, evicted, clearActivityLog, setEventLimit, saveReport } from '@/composables/useDiagnostics'
import { eventNames, activityReport, summarizeEvents, quantity, size } from '@/utils/diagnostics'
import { formatClock, formatDuration } from '@/utils/sniff'
import { confirmDelete } from '@/utils/confirm'
defineEmits(['client'])
const protocol = ref('全部'), stage = ref(''), page = ref(1), pageSize = 150
const filtered = computed(()=>events.value.filter(r=>(protocol.value==='全部'||protocol.value===r.kind) && (!stage.value||stage.value===r.stage)))
const summary = computed(()=>summarizeEvents(filtered.value))
const visible = computed(()=>filtered.value.slice((page.value-1)*pageSize,page.value*pageSize))
watch([protocol,stage,eventLimit],()=>{ page.value=1 })
// New events of another kind can evict the final visible item from a filtered page.
watch(()=>filtered.value.length,total=>{
  page.value=Math.max(1,Math.min(page.value,Math.ceil(total/pageSize)))
})
async function clear() {
  try { await confirmDelete('将移除当前运行期间的全部连接事件，Client 的 HTTP 请求历史会保留。','清空连接事件',{confirmButtonText:'清空'}) }
  catch { return }
  clearActivityLog()
  page.value=1
}
</script>
<style scoped>
.event-table{display:flex;flex:1;min-height:0;flex-direction:column}
.event-grid{display:grid;grid-template-columns:1.35fr 1fr 1fr 1fr .8fr 1.25fr 1fr;padding:0 14px;gap:10px;align-items:center;min-height:32px;font-variant-numeric:tabular-nums}
.event-row{border-bottom:1px solid var(--border-color)}
.event-row:hover{background:var(--tree-hover)}
.event-scroll{overflow:auto;flex:1;min-height:0}
</style>
