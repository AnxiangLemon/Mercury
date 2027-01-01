<template>
  <section class="diagnostics-stack traffic-list">
    <div class="diag-tools traffic-tools">
      <el-input ref="search" v-model="query" clearable size="small" :prefix-icon="Search" placeholder="搜索站点、路径、类型或状态" aria-label="搜索记录" />
      <el-select v-model="method" size="small" style="width:106px" aria-label="请求方法" placeholder="全部方法">
        <el-option value="" label="全部方法" /><el-option v-for="m in methods" :key="m" :value="m" :label="m" />
      </el-select>
      <el-select v-model="status" size="small" style="width:106px" aria-label="状态码">
        <el-option label="全部状态" value="all" />
        <el-option v-for="k in [1,2,3,4,5,0]" :key="k" :label="k ? k + 'xx' : '失败'" :value="String(k)" />
      </el-select>
      <el-select-v2 v-model="host" :options="hosts" size="small" class="host-select" clearable filterable placeholder="全部站点" aria-label="站点" />
      <el-button size="small" :icon="Download" :disabled="!rows.length" title="隐藏站点、路径和全部请求内容" @click="save">
        {{ selected.size ? '导出选中 ('+selected.size+')' : '导出脱敏摘要' }}
      </el-button>
    </div>
    <div class="diag-tools subtle traffic-meta">
      <span v-if="archive" class="file-name" :title="fileName">{{ fileName || '本地 HAR 或 Mercury v3 JSON' }}</span>
      <span v-else-if="capture" class="file-name" title="手动刷新抓包摘要，筛选与导出仅包含已读取的记录">Sniff 快照</span>
      <span v-else class="file-name">Client HTTP</span>
      <span v-if="archive && fileFormat" class="file-tag">{{ fileFormat }}</span>
      <span>{{ rows.length }}{{ rows.length!==items.length ? ' / '+items.length : '' }} 条</span>
      <template v-if="rows.length">
        <span>{{ stats.sites }} 个站点</span>
        <span v-if="stats.mean!=null">平均 {{ formatDuration(stats.mean) }}</span>
        <span v-if="stats.p95!=null" title="95% 请求的耗时不超过此值">P95 {{ formatDuration(stats.p95) }}</span>
        <span v-if="stats.errors" class="danger">{{ stats.errors }} 条异常</span>
      </template>
      <button v-if="selected.size===2" class="text-button" @click="compareOpen=true">对比两条</button>
      <button v-if="selected.size" class="text-button" @click="selected.clear()">取消选择</button>
      <div class="spacer" />
      <button v-if="hasFilters" class="text-button" @click="reset">重置筛选</button>
      <button v-if="archive && fileName" class="text-button" @click="$emit('close')">关闭文件</button>
      <button v-if="capture && more" class="text-button" :disabled="busy" @click="$emit('earlier')">加载更早</button>
      <button v-if="!archive" class="text-button" :disabled="capture && busy" @click="$emit('refresh')">
        {{ capture && busy ? '读取中…' : '刷新' }}
      </button>
    </div>
    <p v-if="capture && notice" role="alert" class="diag-hint">{{ notice }}</p>
    <div v-if="capture && busy && !items.length" role="status" class="empty diag-empty">正在读取抓包摘要…</div>
    <div v-else-if="!rows.length" class="empty diag-empty">
      <el-icon :size="36"><Document v-if="archive"/><Connection v-else/></el-icon>
      <strong>{{ emptyTitle }}</strong>
      <p v-if="items.length">换个关键词或清除筛选条件。</p>
      <p v-else-if="archive">打开或拖入 HAR 或 Mercury v3 会话 JSON 文件。<br>只在本地读取性能摘要，不显示请求头或正文。</p>
      <p v-else-if="capture">在 Sniff 抓包或导入历史会话后，刷新即可查看耗时和收发大小。</p>
      <p v-else>在 Client 发送 HTTP 请求后，可在这里筛选和对比耗时。<br>也可以拖入本地 HAR、JSON 或 PCAP 文件。</p>
      <el-button v-if="items.length" size="small" @click="reset">清除筛选</el-button>
      <div v-else class="diag-tools">
        <el-button v-if="archive" type="primary" size="small" @click="$emit('open')">选择文件</el-button>
        <el-button v-else-if="capture" type="primary" size="small" @click="$emit('sniff')">打开 Sniff</el-button>
        <el-button v-else type="primary" size="small" @click="$emit('client')">打开 Client</el-button>
        <el-button v-if="!capture" size="small" @click="$emit('sample')">查看 HAR 示例</el-button>
      </div>
    </div>
    <div v-else class="traffic-body diag-box">
      <div class="records">
        <div class="grid diag-head">
          <input type="checkbox" aria-label="选中当前页" :checked="pageAll" :indeterminate="pageSome && !pageAll" @change="togglePage" />
          <span>时间</span><span>方法</span><span>状态</span><span>站点与路径</span>
          <button class="sort-time" @click="sort=(sort+1)%3">耗时 {{ ['↕','↓','↑'][sort] }}</button>
        </div>
        <div ref="scroll" class="scroll">
          <div v-for="(row,idx) in pageRows" :key="row.id" class="grid line" :class="{chosen:row.id===current?.id}" @click="chosen=row.id">
            <input v-model="selected" type="checkbox" :value="row.id" :aria-label="'选择第 '+((page-1)*pageSize + Number(idx)+1)+' 条'" @click.stop />
            <span>{{ formatClock(row.at) }}</span>
            <b class="truncate">{{ row.method }}</b>
            <span :class="color(row)" :title="row.failed ? '传输异常' : undefined">{{ row.status || '失败' }}</span>
            <button type="button" class="truncate address-button" :title="row.url" @click="chosen=row.id">{{ row.host || '—' }}<span class="subtle">{{ row.path }}</span></button>
            <span class="duration" :style="{'--amount':100*(row.ms||0)/longest+'%'}">{{ formatDuration(row.ms) }}</span>
          </div>
        </div>
        <el-pagination v-if="rows.length>pageSize" v-model:current-page="page" size="small" layout="prev, pager, next" :page-size="pageSize" :total="rows.length" />
      </div>
      <aside v-if="current" class="detail selectable">
        <h3>请求概览<span v-if="capture"> · #{{ current.seq }}{{ current.streaming ? ' · 传输中' : '' }}</span></h3>
        <p class="address">{{ current.url || '无有效 URL' }}</p>
        <dl>
          <dt>请求方法</dt><dd>{{ current.method }}</dd>
          <dt>状态码</dt><dd :class="color(current)">{{ current.status || '失败' }}{{ current.failed && current.status ? ' · 传输异常' : '' }}</dd>
          <dt>请求时间</dt><dd>{{ current.at ? new Date(current.at).toLocaleString('zh-CN',{hour12:false}) : '—' }}</dd>
          <dt>耗时</dt><dd>{{ current.ms == null ? '—' : current.ms + ' ms' }}</dd>
          <template v-if="current.protocol"><dt>协议</dt><dd>{{ current.protocol }}</dd></template>
          <template v-if="current.contentType"><dt>类型</dt><dd>{{ current.contentType }}</dd></template>
          <template v-if="current.bytes!=null"><dt>{{ capture ? '收发合计' : '响应大小' }}</dt><dd>{{ size(current.bytes) }}</dd></template>
        </dl>
        <div v-if="phases.length" class="phases">
          <h3>耗时分布</h3>
          <div v-for="part in phases" :key="part.name"><span>{{ part.name }}</span><i><em :style="{width:part.share+'%'}"/></i><span>{{ part.ms }} ms</span></div>
          <p v-if="current.phases.ssl>=0 && current.phases.connect>=0" class="diag-hint">{{ capture ? '连接阶段已包含 TLS 时间。' : 'TLS 时间可能已计入连接阶段。' }}</p>
        </div>
        <div class="diag-tools">
          <el-button v-if="capture" size="small" type="primary" @click="$emit('sniff',current)">在 Sniff 中查看</el-button>
          <el-button size="small" @click="showPreview">预览脱敏摘要</el-button>
          <button v-if="current.host && !host" class="text-button" @click="host=current.host">只看此站</button>
        </div>
        <p class="subtle">省略了参数、请求头和正文。导出还会隐藏站点与路径。</p>
        <p v-if="capture" class="subtle">摘要按读取时的状态显示，筛选和导出只包含已加载的记录。</p>
      </aside>
    </div>
    <CompareRequests v-model="compareOpen" :rows="comparison" :archive="archive" :capture="capture" />
    <el-dialog v-model="previewOpen" title="本条记录的脱敏摘要" width="min(620px,calc(100vw - 40px))" append-to-body destroy-on-close class="workbench-dialog">
      <p class="diag-hint">站点已替换为临时编号。摘要仍包含时间、耗时和数值信息。</p>
      <el-input v-model="preview" type="textarea" readonly :rows="14" aria-label="脱敏预览" class="summary-preview" />
      <template #footer>
        <el-button @click="previewOpen=false">关闭</el-button>
        <el-button type="primary" @click="copySummary">复制摘要</el-button>
      </template>
    </el-dialog>
  </section>
</template>
<script setup>
import { ref, computed, watch, onDeactivated, nextTick } from 'vue'
import CompareRequests from './CompareRequests.vue'
import { Search, Download, Document, Connection } from '@element-plus/icons-vue'
import { anonymousHar, filterRows, statistics, phaseLabels } from '@/utils/traffic'
import { formatClock, formatDuration } from '@/utils/sniff'
import { size } from '@/utils/diagnostics'
import { saveReport } from '@/composables/useDiagnostics'
import { toastSuccess, toastError } from '@/utils/notification'
const props=defineProps({
  items:{type: /** @type {import('vue').PropType<Array<ReturnType<typeof import('@/utils/traffic').record> & {seq?:number,streaming?:boolean,failed?:boolean}>>} */ (Array), required:true},
  archive:Boolean, fileName:String, fileFormat:String, capture:Boolean, busy:Boolean, more:Boolean, notice:String,
})
defineEmits(['open','close','sample','refresh','client','sniff','earlier'])
const status=ref('all'),query=ref(''),method=ref(''),host=ref(''),sort=ref(0)
const chosen=ref(null),search=ref(null),scroll=ref(null),page=ref(1),pageSize=250
const selected=ref(new Set()),previewOpen=ref(false),preview=ref('')
const compareOpen=ref(false)
const comparison=computed(()=>{
  if (!compareOpen.value || selected.value.size!==2) return []
  return Array.from(selected.value, id=>props.items.find(row=>row.id===id)).filter(Boolean)
})
onDeactivated(()=>{previewOpen.value=false;compareOpen.value=false;preview.value=''})
const methods=computed(()=>[...new Set(props.items.map(r=>r.method))].sort())
const hosts=computed(()=>[...new Set(props.items.map(r=>r.host).filter(Boolean))].sort().map(value=>({value,label:value})))
const hasFilters=computed(()=>query.value || status.value!=='all' || method.value || host.value || sort.value!==0)
const rows=computed(()=>{
  const result=filterRows(props.items,query.value,status.value,method.value,host.value)
  if (sort.value) result.sort((a,b)=>{
    if(a.ms==null || b.ms==null) return Number(a.ms==null)-Number(b.ms==null)
    return sort.value===1 ? b.ms-a.ms : a.ms-b.ms
  })
  return result
})
const stats=computed(()=>statistics(rows.value))
const pageRows=computed(()=>rows.value.slice((page.value-1)*pageSize,page.value*pageSize))
const pageAll=computed(()=>pageRows.value.length>0 && pageRows.value.every(r=>selected.value.has(r.id)))
const pageSome=computed(()=>pageRows.value.some(r=>selected.value.has(r.id)))
function togglePage() {
  const remove=pageAll.value
  const copy=new Set(selected.value)
  for (const r of pageRows.value) remove ? copy.delete(r.id) : copy.add(r.id)
  selected.value=copy
}
const current=computed(()=>pageRows.value.find(r=>r.id===chosen.value) ?? pageRows.value[0])
const longest=computed(()=>rows.value.reduce((n,r)=>Math.max(n,r.ms||0),1))
const emptyTitle=computed(()=>props.items.length ? '没有匹配的记录' : props.archive ? (props.fileName?'文件中没有记录':'打开离线请求摘要') : props.capture ? '还没有抓包记录' : '还没有请求记录')

const phases=computed(()=>Object.entries(phaseLabels).flatMap(([key,name])=>{
  const v=current.value?.phases[key]
  if (!Number.isFinite(v) || v<0) return []
  return [{ name:key==='blocked' && props.archive ? '排队':name, ms:Math.round(v*100)/100, share:Math.min(100,100*v/(current.value.ms || 1)) }]
}))
const color=r=>r.failed || !r.status || r.status>=400 ? 'danger' : r.status>=300 ? 'warning' : 'ok'
function reset(){
  previewOpen.value=false;compareOpen.value=false;preview.value=''
  query.value='';status.value='all';method.value='';host.value='';sort.value=0
  selected.value.clear();page.value=1;chosen.value=null
}
watch([query,status,method,host],()=>{page.value=1;chosen.value=null;selected.value.clear()})
watch(sort,()=>{page.value=1;chosen.value=null})
watch([page,query,status,method,host,sort],()=>{if (scroll.value) scroll.value.scrollTop=0})
watch(()=>props.items,items=>{
  const valid=new Set(items.map(r=>r.id))
  selected.value=new Set([...selected.value].filter(id=>valid.has(id)))
  page.value=Math.max(1,Math.min(page.value,Math.ceil(rows.value.length/pageSize)))
})
function showPreview(){
  preview.value=JSON.stringify(anonymousHar([current.value]),null,2)
  previewOpen.value=true
}
async function copySummary(){
  try {await navigator.clipboard.writeText(preview.value);toastSuccess('已复制脱敏摘要')}
  catch(e){toastError(String(e))}
}
function save(){
  const chosenRows=selected.value.size ? rows.value.filter(r=>selected.value.has(r.id)) : rows.value
  if (chosenRows.length) void saveReport('mercury-summary.har',anonymousHar(chosenRows))
}
async function reveal(id) {
  reset()
  await nextTick()
  const index = rows.value.findIndex(row=>row.id===id)
  if (index < 0) return
  page.value = Math.floor(index/pageSize)+1
  chosen.value = id
  await nextTick()
  scroll.value?.querySelector('.chosen')?.scrollIntoView({ block:'nearest' })
}
defineExpose({reset,reveal,focus:()=>search.value?.focus()})
</script>
<style scoped>
.traffic-tools > :deep(.el-input){flex:1;min-width:140px}
.host-select{width:clamp(120px,18vw,270px)}
.traffic-meta{gap:14px;padding:0 3px}
.file-name{color:var(--text-color);font-weight:600;max-width:30%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.file-tag{font-size:11px;background:var(--tree-hover);padding:2px 5px;border-radius:3px}
button:not(.el-button){border:none;font:inherit;color:inherit;background:transparent;cursor:pointer;padding:0}
button.text-button:not(.el-button){color:var(--el-color-primary)}
.traffic-body{display:flex;flex:1;min-height:0}
.records{display:flex;flex-direction:column;flex:1;min-width:0}
.scroll{overflow:auto;flex:1;min-height:0;scrollbar-gutter:stable}
.grid{box-sizing:border-box;display:grid;grid-template-columns:16px 65px 64px 42px minmax(0,1fr) 78px;gap:7px;align-items:center;padding:0 10px;height:33px;border-bottom:1px solid var(--border-color);width:100%;text-align:left;font-variant-numeric:tabular-nums}
.grid input{margin:0;accent-color:var(--el-color-primary);width:13px;height:13px;cursor:pointer}
.grid .sort-time{text-align:right}
.diag-head{flex-shrink:0;padding-right:20px}
.line{cursor:pointer}
.line:hover{background:var(--tree-hover)}
.line.chosen{background:color-mix(in srgb,var(--el-color-primary) 12%,transparent);box-shadow:inset 2px 0 var(--el-color-primary)}
.truncate{text-overflow:ellipsis;white-space:nowrap;overflow:hidden;text-align:left}
.duration{background:linear-gradient(90deg,color-mix(in srgb,var(--el-color-primary) 18%,transparent) var(--amount),transparent var(--amount));text-align:right;padding:3px;border-radius:3px}
.detail{width:clamp(232px,30%,410px);border-left:1px solid var(--border-color);padding:16px;overflow:auto;line-height:1.6}
h3{font-size:13px;margin:0 0 10px}
.address{font-family:var(--font-mono);overflow-wrap:anywhere}
dl{display:grid;grid-template-columns:auto minmax(0,1fr);gap:7px 16px;margin:14px 0}
dt{color:var(--secondary-text)}
dd{margin:0;overflow-wrap:anywhere}
.ok{color:var(--status-success-fg)}.warning{color:var(--status-warning-fg)}
.phases{border-top:1px solid var(--border-color);padding:12px 0}
.phases div{display:grid;grid-template-columns:36px minmax(0,1fr) 71px;align-items:center;gap:6px}
.phases i{background:var(--tree-hover);height:5px;border-radius:4px}
.phases em{display:block;height:100%;background:var(--el-color-primary);border-radius:4px}
.phases div>:last-child{text-align:right;font-variant-numeric:tabular-nums}
.summary-preview{margin-top:10px}
@media(max-width:900px){.grid{grid-template-columns:14px 54px 51px 31px minmax(0,1fr) 63px;padding:0 6px;gap:5px}.detail{padding:10px}.diag-head{padding-right:16px}}
</style>
