<template>
  <section class="offline-diagnostics" data-har-drop>
    <header class="diagnostics-top diag-tools">
      <nav aria-label="诊断来源" class="source-tabs">
        <button v-for="item in tabs" :key="item.id" type="button" :aria-pressed="source===item.id" :aria-label="item.label"
          :data-source="item.id" @click="selectSource(item.id)">
          {{ item.label }}<i v-if="item.id==='events' && events.length && !paused" aria-hidden="true" title="有活动记录" />
        </button>
      </nav>
      <div class="spacer" />
      <el-button size="small" :icon="FolderOpened" :loading="loading" @click="openFile()">打开文件</el-button>
      <el-button size="small" :icon="QuestionFilled" @click="guide=true">如何记录</el-button>
    </header>
    <KeepAlive :max="3">
      <TrafficTable v-if="['client','file','sniff'].includes(source)" :key="source" :items="items"
        ref="table" :archive="source==='file'" :file-name="fileName" :file-format="format"
        :capture="source==='sniff'" :busy="busy" :more="hasMore" :notice="notice"
        @client="openClient" @refresh="refreshTable" @earlier="load({earlier:true})"
        @sniff="openSniff" @sample="example('har')" @open="openFile()" @close="clearFile" />
    </KeepAlive>
    <ActivityLog v-if="source==='events'" @client="openClient" />
    <NetworkUsage v-show="source==='usage'" :visible="source==='usage'" />
    <OfflineStats v-if="source==='stats'" :trace="trace" @open="openFile()" @sample="example('pcap')" @close="trace=null" />
    <el-dialog v-model="guide" class="workbench-dialog diag-guide" title="抓包与诊断清单" append-to-body destroy-on-close
      width="min(610px,calc(100vw - 40px))">
      <div class="guide-list">
        <section>
          <h3>网页上的一次操作为什么慢？</h3>
          <p>在自己网页的开发者工具中打开 Network，清空列表后复现一次。跨页面时勾选 Preserve log。点击 Export HAR (sanitized)，将文件拖到 Diagnostics 页查看。</p>
          <el-button size="small" @click="guide=false;example('har')">用 HAR 示例试试</el-button>
        </section>
        <section>
          <h3>检查自己发送的请求</h3>
          <p>用 Client 在测试环境发送请求。在 Client 查看正文和计时，在“连接事件”查看 WebSocket、SSE、gRPC 的收发。比较参数变化时，复制自己编写的请求，每次只改一项。</p>
          <el-button size="small" @click="guide=false;openClient()">打开 Client</el-button>
        </section>
        <section>
          <h3>分析已有的 Sniff 会话</h3>
          <p>查看最近 500 条抓包摘要，点“加载更早”扩大范围。筛选和导出只覆盖已加载的记录。点“在 Sniff 中查看”可回到原会话。</p>
          <el-button size="small" @click="guide=false;selectSource('sniff')">分析抓包摘要</el-button>
        </section>
        <section>
          <h3>自己维护的桌面程序或手机应用</h3>
          <p>在测试版的请求完成回调里，记录时间、请求方法、匿名路径、状态码和耗时。可用 Mercury v3 JSON 批量导入，勾选两条记录后点击“对比两条”。</p>
          <el-button size="small" @click="guide=false;example('json')">查看应用日志示例</el-button>
        </section>
        <section>
          <h3>查看本机网络用量或已有 PCAP</h3>
          <p>“网卡用量”读取 Windows 接口计数。“PCAP 统计”分析已获授权的离线文件，只使用时间和长度等记录信息。两者都不读取报文内容。</p>
          <el-button size="small" @click="guide=false;source='usage'">查看网卡用量</el-button>
          <el-button size="small" @click="guide=false;example('pcap')">查看 PCAP 示例</el-button>
        </section>
        <p>Sniff 摘要省略了参数、请求头和正文，仍显示站点和路径。浏览器导出的 HAR 可能含业务数据，分享前请检查整份文件。</p>
      </div>
    </el-dialog>
  </section>
</template>

<script setup>
import { ref, shallowRef, computed, onActivated, onDeactivated, onMounted, onUnmounted, nextTick } from 'vue'
import { FolderOpened, QuestionFilled } from '@element-plus/icons-vue'
import { ListRequestHistory, SelectHarFile, LoadTrafficExample } from '@/desktop/api'
import { Events } from '@/desktop/runtime'
import { registerFileDropHandler } from '@/composables/useAppFileDrop'
import { requestCommandTarget, useCommandTarget } from '@/composables/useCommandPalette'
import { useSniffDiagnostics } from '@/composables/useSniffDiagnostics'
import { sniffSessionKey } from '@/utils/sniffTraffic'
import { events, paused } from '@/composables/useDiagnostics'
import { COMPONENTS } from '@/constants'
import { record } from '@/utils/traffic'
import { toastError, toastSuccess } from '@/utils/notification'
import ActivityLog from './ActivityLog.vue'
import TrafficTable from './TrafficTable.vue'
import OfflineStats from './OfflineStats.vue'
import NetworkUsage from './NetworkUsage.vue'

const emit = defineEmits(['navigate'])
const tabs = [
  {id:'client',label:'Client 记录'}, {id:'sniff',label:'Sniff 抓包'}, {id:'events',label:'连接事件'}, {id:'usage',label:'网卡用量'},
  {id:'file',label:'离线 HAR / JSON'}, {id:'stats',label:'PCAP 统计'},
]
const client = shallowRef([]), archive = shallowRef([]), trace = shallowRef(null)
const fileName = ref(''), format = ref(''), source = ref('client')
const loading=ref(false), guide=ref(false), table=ref(null)
const openClient=()=>emit('navigate',COMPONENTS.REQUEST)
const { records, busy, hasMore, notice, clear, load } = useSniffDiagnostics()
const items = computed(()=>source.value==='sniff' ? records.value : source.value==='file' ? archive.value : client.value)

function refreshTable() {
  if (source.value === 'sniff') void load()
  else void refresh()
}

async function selectSource(name, target = null) {
  source.value = name
  if (name !== 'sniff') return
  const id = await load({ target })
  if (!id || source.value !== 'sniff') return
  await nextTick()
  await table.value?.reveal(id)
}

function openSniff(row) {
  requestCommandTarget(COMPONENTS.CAPTURE, { session: row ? sniffSessionKey(row) : null })
  emit('navigate',COMPONENTS.CAPTURE)
}

onDeactivated(clear)
onActivated(()=>{
  if (source.value==='sniff' && !busy.value && !records.value.length) void load()
})

let loadId=0
async function refresh() {
  const id=++loadId
  try {
    const data=await ListRequestHistory()
    if (id===loadId) client.value = data.map(record)
  } catch(e) { if (id===loadId) toastError(String(e)) }
}

async function ingest(load) {
  if (loading.value) return
  loading.value=true
  try {
    const result=await load()
    if (!result) return
    if (['PCAP','PCAPNG'].includes(result.format)) {
      trace.value = result
      source.value='stats'
      toastSuccess('已统计 '+result.packets+' 个离线记录')
    } else {
      archive.value=result.entries.map(record)
      fileName.value=result.name
      format.value=result.format
      source.value='file'
      await nextTick()
      table.value?.reset()
      toastSuccess('已读取 '+archive.value.length+' 条离线摘要')
    }
  } catch(e) {toastError(String(e))}
  finally {loading.value=false}
}
function clearFile() {
  archive.value=[]
  fileName.value=''
  format.value=''
  table.value?.reset()
}
const openFile=(path='')=>ingest(()=>SelectHarFile(path))
const example=kind=>ingest(()=>LoadTrafficExample(kind))
const stop = Events.On('mercury:history-changed', refresh)
const drop = registerFileDropHandler((x,y,paths)=>{
  if (!document.elementFromPoint(x,y)?.closest('[data-har-drop]')) return false
  void openFile(paths[0])
  return true
})

onMounted(refresh)
onUnmounted(()=>{loadId++;stop();drop()})
useCommandTarget(COMPONENTS.DIAGNOSTICS,async ({ search, source: target, session, openFile: open, guide: help })=>{
  if (help) guide.value=true
  if (tabs.some(t=>t.id===target)) await selectSource(target, session)
  if (open) await openFile()
  if (search) {
    if (!['client','file','sniff'].includes(source.value)) source.value='client'
    await nextTick()
    table.value?.focus()
  }
})
</script>

<style>
.offline-diagnostics{gap:12px;font-size:12px;color:var(--text-color);min-width:0}
.offline-diagnostics .diag-tools{display:flex;align-items:center;gap:10px;flex-wrap:wrap;min-width:0}
.offline-diagnostics .diag-tools>.el-button{margin:0}
.diagnostics-top{border-bottom:1px solid var(--border-color);padding-bottom:9px}
.offline-diagnostics .spacer{flex:1}
.offline-diagnostics .subtle,.offline-diagnostics .diag-hint{color:var(--secondary-text)}
.offline-diagnostics .danger{color:var(--status-error-fg)}
.offline-diagnostics .accent{color:var(--el-color-primary)}
.offline-diagnostics .diag-hint{line-height:1.7;margin:0;font-size:12px}
.offline-diagnostics .source-tabs{display:flex;gap:4px;align-items:center;flex-wrap:wrap}
.offline-diagnostics .source-tabs button{font:inherit;font-size:13px;color:var(--secondary-text);background:none;border:0;border-radius:5px;padding:7px 12px;cursor:pointer;display:flex;align-items:center;gap:6px}
.offline-diagnostics .source-tabs button:hover{background:var(--tree-hover);color:var(--text-color)}
.offline-diagnostics .source-tabs button[aria-pressed=true]{background:var(--primary-muted-bg);font-weight:600;color:var(--primary-text-color)}
.offline-diagnostics .source-tabs button i{border-radius:50%;width:6px;height:6px;background:var(--status-success-fg)}
.offline-diagnostics .diagnostics-stack{flex:1;display:flex;flex-direction:column;gap:12px;min-width:0;min-height:0}
.offline-diagnostics .diag-empty,.offline-diagnostics .diag-box{border:1px solid var(--border-color);border-radius:8px;overflow:hidden}
.offline-diagnostics .diag-empty{flex:1;display:flex;align-items:center;justify-content:center;gap:14px;flex-direction:column;color:var(--secondary-text);text-align:center;overflow:auto;line-height:1.6}
.offline-diagnostics .diag-empty strong{color:var(--text-color);font-size:16px}
.offline-diagnostics .diag-empty p{margin:0 0 5px;line-height:1.9}
.offline-diagnostics .diag-head{background:var(--tree-hover);color:var(--secondary-text);border-bottom:1px solid var(--border-color)}
.offline-diagnostics .diag-metrics{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));border:1px solid var(--border-color);border-radius:8px;padding:14px 0;flex-shrink:0}
.offline-diagnostics .diag-metrics>div{display:flex;flex-direction:column;gap:6px;padding:0 18px;border-right:1px solid var(--border-color)}
.offline-diagnostics .diag-metrics>div:last-child{border:none}
.offline-diagnostics .diag-metrics span{color:var(--secondary-text)}
.offline-diagnostics .diag-metrics strong{font-size:clamp(16px,1.7vw,22px);font-variant-numeric:tabular-nums;font-weight:600;overflow-wrap:anywhere}
.diag-guide .guide-list{display:flex;flex-direction:column;gap:14px;color:var(--secondary-text);font-size:13px;line-height:1.7;max-height:65vh;overflow:auto}
.diag-guide .guide-list section{border-bottom:1px solid var(--border-color);padding-bottom:14px}
.diag-guide .guide-list h3{font-size:14px;color:var(--text-color);margin:0}
.diag-guide .guide-list p{margin:5px 0 9px}
@media(max-width:940px){
  .offline-diagnostics .source-tabs button{padding:6px 8px;font-size:12px}
  .offline-diagnostics .diag-tools{gap:7px}
  .offline-diagnostics .diag-metrics>div{padding:0 12px}
  .offline-diagnostics .diagnostics-stack,.offline-diagnostics{gap:9px}
}
</style>
