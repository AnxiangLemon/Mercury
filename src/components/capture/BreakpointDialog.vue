<template>
  <el-dialog
    v-model="breakpointDialogOpen"
    :title="`断点 · ${pausedFlows.length} 个等待处理`"
    width="860px"
    class="workbench-dialog breakpoint-dialog"
    append-to-body
    :close-on-click-modal="false"
  >
    <div class="bp-layout">
      <ul class="bp-list" aria-label="暂停的请求">
        <li v-for="flow in pausedFlows" :key="flow.id">
          <button type="button" class="bp-item" :class="{ active: flow.id === draft?.id }" @click="select(flow)">
            <span class="bp-phase">{{ flow.phase === 'request' ? '请求' : '响应' }}</span>
            <span class="bp-url" :title="flow.url">{{ flow.method }} {{ shortUrl(flow.url) }}</span>
            <span class="bp-left">{{ remaining(flow) }}</span>
          </button>
        </li>
      </ul>
      <div v-if="draft" class="bp-editor">
        <div v-if="draft.phase === 'request'" class="bp-line">
          <el-input v-model="draft.method" size="small" class="bp-method mono" aria-label="方法" />
          <el-input v-model="draft.url" size="small" class="mono" aria-label="URL" />
        </div>
        <div v-else class="bp-line">
          <span class="sniff-hint">状态码</span>
          <el-input-number v-model="draft.statusCode" size="small" :min="200" :max="599" :controls="false" class="bp-status" aria-label="状态码" />
          <span class="sniff-hint bp-url" :title="draft.url">{{ draft.url }}</span>
        </div>
        <el-input v-model="headerText" type="textarea" :rows="7" class="mono" aria-label="Header" placeholder="Name: value" />
        <p v-if="draft.bodyOmitted" class="sniff-hint">正文超过 1 MB 或无法解码，将原样转发。</p>
        <template v-else>
          <span class="sniff-hint">正文（{{ draft.bodyKind === 'hex' ? 'Hex' : 'Text' }}）</span>
          <el-input v-model="draft.body" type="textarea" :rows="11" class="mono" aria-label="正文" />
        </template>
      </div>
    </div>
    <template #footer>
      <el-button class="bp-all" @click="releaseAll">全部放行</el-button>
      <el-button type="danger" plain :disabled="!draft" @click="resolve(true, false)">终止</el-button>
      <el-button :disabled="!draft" @click="resolve(false, false)">原样放行</el-button>
      <el-button type="primary" :disabled="!draft" @click="resolve(false, true)">按修改放行</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { onBeforeUnmount, ref, watch } from 'vue'
import * as GoApp from '@/desktop/api'
import { breakpointDialogOpen, pausedFlows } from '@/composables/useSniffSettings'
import { toastError } from '@/utils/notification'

const draft = ref(null)
const headerText = ref('')
const now = ref(Date.now())
let timer = 0

function select(flow) {
  draft.value = flow ? JSON.parse(JSON.stringify(flow)) : null
  headerText.value = (flow?.headers || []).map((field) => `${field.name}: ${field.value}`).join('\n')
}

watch(pausedFlows, (list) => {
  if (!list.some((flow) => flow.id === draft.value?.id)) select(list[0])
}, { immediate: true })
watch(breakpointDialogOpen, (open) => {
  clearInterval(timer)
  now.value = Date.now()
  if (open) timer = setInterval(() => { now.value = Date.now() }, 1000)
}, { immediate: true })
onBeforeUnmount(() => clearInterval(timer))

function shortUrl(url) {
  return String(url).replace(/^https?:\/\//, '')
}
function remaining(flow) {
  const seconds = Math.max(0, Math.ceil((flow.deadline - now.value) / 1000))
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`
}

async function resolve(abort, modified) {
  const flow = draft.value
  const headers = headerText.value.split('\n').filter((line) => line.trim()).map((line) => {
    const at = line.indexOf(':')
    return at < 0 ? { name: line.trim(), value: '' } : { name: line.slice(0, at).trim(), value: line.slice(at + 1).trim() }
  })
  try {
    await GoApp.ResolveBreakpoint(flow.id, abort, modified, { ...flow, headers })
  } catch (e) {
    toastError(e?.message || String(e))
  }
}

async function releaseAll() {
  try {
    await GoApp.ReleaseBreakpoints()
  } catch (e) {
    toastError(e?.message || String(e))
  }
}
</script>

<style scoped>
.bp-layout { display: grid; grid-template-columns: 260px 1fr; gap: 16px; min-height: 400px; }
.bp-list { margin: 0; padding: 0; list-style: none; overflow: auto; max-height: 480px; }
.bp-item { width: 100%; display: flex; align-items: center; gap: 8px; height: 32px; padding: 0 8px; border: 0; border-radius: 4px; background: none; color: var(--text-color); font-size: 12px; text-align: left; cursor: pointer; }
.bp-item:hover, .bp-item.active { background: var(--tree-hover); }
.bp-phase, .bp-left { flex-shrink: 0; color: var(--secondary-text); }
.bp-left { font-variant-numeric: tabular-nums; }
.bp-url { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.bp-editor { min-width: 0; display: flex; flex-direction: column; gap: 8px; }
.bp-line { display: flex; align-items: center; gap: 8px; min-width: 0; }
.bp-method { width: 90px; flex-shrink: 0; }
.bp-status { width: 80px; flex-shrink: 0; }
.bp-all { margin-right: auto !important; }
.mono :deep(input), .mono :deep(textarea) { font-family: var(--font-mono); font-size: 12px; }
@media (max-width: 720px) { .bp-layout { grid-template-columns: 1fr; } .bp-list { max-height: 120px; } }
</style>
