<template>
  <el-dialog v-model="open" title="对比两条记录" width="min(690px,calc(100vw - 40px))" align-center
    append-to-body destroy-on-close class="workbench-dialog request-compare">
    <div v-if="pair.length===2" class="comparison-content">
      <div class="compare-records">
        <div v-for="(row,index) in pair" :key="row.id">
          <small>{{ index?'对照':'基准' }}{{ capture && row.seq ? ' #' + row.seq : '' }} · {{ row.at ? new Date(row.at).toLocaleString('zh-CN',{hour12:false}) : '时间未知' }}</small>
          <b>{{ row.method }} · {{ row.status || '无状态码' }} {{ row.protocol }}</b>
          <small v-if="capture && row.failed" class="danger">传输异常</small>
          <small v-if="capture && row.streaming">流式会话 · 读取时的快照</small>
          <span>{{ row.url || '无有效 URL' }}</span>
        </div>
      </div>
      <table>
        <thead><tr><th>指标</th><th>基准</th><th>对照</th><th>变化</th></tr></thead>
        <tbody>
          <tr v-for="row in metrics" :key="row.key" :data-metric="row.key">
            <th>{{ row.name }}</th>
            <td>{{ display(row.a,row.unit) }}</td>
            <td>{{ display(row.b,row.unit) }}</td>
            <td :class="{slower:row.unit==='ms'&&row.delta>0,faster:row.unit==='ms'&&row.delta<0}">
              {{ display(row.delta,row.unit,true) }}
            </td>
          </tr>
        </tbody>
      </table>
      <p>变化为对照值减去基准值。缺失的测量用“—”表示。各阶段可能重叠，不能直接相加。</p>
      <slot :reverse="reverse" />
    </div>
    <template #footer>
      <el-button @click="swap">交换基准</el-button>
      <el-button type="primary" @click="open=false">关闭</el-button>
    </template>
  </el-dialog>
</template>
<script setup>
import { computed, ref, watch } from 'vue'
import { compareMetrics } from '@/utils/traffic'
import { quantity } from '@/utils/diagnostics'
const props=defineProps({
  rows:{type: /** @type {import('vue').PropType<Array<ReturnType<typeof import('@/utils/traffic').record> & {seq?:number,streaming?:boolean,failed?:boolean}>>} */ (Array), required:true},
  archive:Boolean,
  capture:Boolean,
  totalBytes:Boolean,
})
const emit=defineEmits(['swap'])
const open=defineModel({type:Boolean, required:true})
const reverse=ref(false)
const pair=computed(()=>reverse.value ? [...props.rows].reverse() : props.rows)
const metrics=computed(()=>pair.value.length===2 ? compareMetrics(pair.value[0],pair.value[1],props.archive,props) : [])
watch(open,v=>{ if(v) reverse.value=false })
watch(pair,rows=>{ if(rows.length!==2) open.value=false })
function swap() {
  reverse.value=!reverse.value
  emit('swap')
}
function display(n,unit,delta=false) {
  if (n==null) return '—'
  return (delta && n>0 ? '+' : '') + quantity(n) + ' ' + unit
}
</script>
<style scoped>
.comparison-content{display:flex;flex-direction:column;gap:16px;max-height:65vh;overflow:auto;font-size:13px;color:var(--text-color);font-variant-numeric:tabular-nums}
.compare-records{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px}
.compare-records>div{display:flex;flex-direction:column;gap:7px;background:var(--tree-hover);padding:12px;border-radius:7px}
.compare-records span{overflow-wrap:anywhere;font:12px/1.6 var(--font-mono);max-height:62px;overflow:auto;user-select:text}
small,p,thead{color:var(--secondary-text);font-size:12px;line-height:1.6;margin:0}
table{width:100%;border-collapse:collapse;text-align:right}
th,td{border-bottom:1px solid var(--border-color);padding:8px 11px;font-weight:400}
th:first-child{text-align:left}
tbody tr:first-child{background:var(--primary-muted-bg);color:var(--primary-text-color)}
tbody tr:first-child :is(td,th){font-weight:600}
.slower{color:var(--status-error-fg)}
.faster{color:var(--status-success-fg)}
</style>
