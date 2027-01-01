<template>
  <el-dialog
    v-model="open"
    title="全局搜索"
    width="860px"
    class="workbench-dialog sniff-search-dialog"
    append-to-body
    @opened="focusSearch"
    @closed="cancel"
  >
    <div class="search-form">
      <el-input ref="inputRef" v-model="query" :placeholder="PLACEHOLDERS[mode]" class="mono" clearable @keydown.enter="search">
        <template #append>
          <el-button v-if="busy" @click="cancel">停止</el-button>
          <el-button v-else :disabled="!query" @click="search">搜索</el-button>
        </template>
      </el-input>
      <div class="search-options">
        <el-radio-group v-model="mode" size="small">
          <el-radio-button value="text">文本</el-radio-button>
          <el-radio-button value="regex">正则</el-radio-button>
          <el-radio-button value="hex">Hex</el-radio-button>
        </el-radio-group>
        <el-checkbox v-model="caseSensitive" size="small" :disabled="mode === 'hex'">区分大小写</el-checkbox>
        <el-checkbox-group v-model="scopes" size="small" class="search-scopes">
          <el-checkbox v-for="scope in SCOPES" :key="scope.value" :value="scope.value">{{ scope.label }}</el-checkbox>
        </el-checkbox-group>
      </div>
    </div>
    <p class="search-status sniff-hint" role="status">{{ status }}</p>
    <div class="search-results">
      <div v-for="hit in hits" :key="hit.id" class="search-hit">
        <button type="button" class="hit-head" @click="pick(hit, hit.matches[0], $event)">
          <span class="hit-seq">#{{ hit.seq }}</span>
          <span class="hit-method">{{ hit.method }}</span>
          <span class="hit-seq">{{ hit.statusCode || '-' }}</span>
          <span class="hit-url" :title="hit.url">{{ hit.url }}</span>
        </button>
        <button v-for="(match, index) in hit.matches" :key="index" type="button" class="hit-match"
          :data-scope="match.scope" :title="`定位到${scopeLabel(match)}，字节偏移 ${match.offset}`"
          @click="pick(hit, match, $event)">
          <span class="hit-scope">{{ scopeLabel(match) }}</span>
          <span class="hit-text">{{ match.before }}<mark>{{ match.match }}</mark>{{ match.after }}</span>
        </button>
      </div>
    </div>
  </el-dialog>
</template>

<script setup>
import { ref } from 'vue'
import * as GoApp from '@/desktop/api'
import { sniffSessionKey } from '@/utils/sniffTraffic'

const open = defineModel({ type: Boolean, default: false })
const emit = defineEmits(['select'])

const SCOPES = [
  { value: 'url', label: 'URL' },
  { value: 'reqHeader', label: '请求头' },
  { value: 'reqBody', label: '请求体' },
  { value: 'respHeader', label: '响应头' },
  { value: 'respBody', label: '响应体' },
  { value: 'ws', label: 'WS' },
]
const PLACEHOLDERS = { text: '搜索全部会话的 URL、Header 与正文', regex: '正则表达式（RE2 语法）', hex: 'Hex 字节，例如 08 96 01' }

const inputRef = ref(null)
const query = ref('')
const mode = ref('text')
const caseSensitive = ref(false)
const scopes = ref(SCOPES.map((scope) => scope.value))
const busy = ref(false)
const hits = ref([])
const status = ref('包含已存到磁盘的大正文')
let token = 0
let resultMode = 'text'
let previousButton

function focusSearch() {
  if (previousButton?.isConnected) previousButton.focus()
  else inputRef.value?.focus()
  previousButton = null
}

const scopeLabel = (match) => {
  const label = SCOPES.find((scope) => scope.value === match.scope)?.label
  return match.scope === 'ws' ? `${label} #${match.index || 0}` : label
}

async function search() {
  if (!query.value || busy.value) return
  if (!scopes.value.length) {
    status.value = '请至少选择一个范围'
    return
  }
  const current = ++token
  resultMode = mode.value
  busy.value = true
  hits.value = []
  status.value = '搜索中…'
  try {
    const result = await GoApp.SearchSniffSessions({ query: query.value, mode: resultMode, caseSensitive: caseSensitive.value, scopes: scopes.value, limit: 500 })
    if (current !== token) return
    hits.value = result.hits || []
    status.value = `命中 ${hits.value.length} 条，共扫描 ${result.scanned} 条`
    if (result.truncated) status.value += '，已达显示上限'
    if (result.failed) status.value += `，${result.failed} 条正文读取失败`
  } catch (e) {
    if (current === token) status.value = e?.message || String(e)
  } finally {
    if (current === token) busy.value = false
  }
}

function cancel() {
  if (!busy.value) return
  token++
  busy.value = false
  status.value = '已停止'
  void GoApp.CancelSniffSearch()
}

function pick(hit, match, event) {
  if (!match) return
  previousButton = event.currentTarget
  open.value = false
  emit('select', { ...sniffSessionKey(hit), mode: resultMode, match, label: scopeLabel(match) })
}
</script>

<style scoped>
.search-form { display: flex; flex-direction: column; gap: 10px; }
.search-options { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 16px; }
.search-options :deep(.el-checkbox) { margin-right: 12px; }
.search-scopes { display: flex; flex-wrap: wrap; }
.search-status { padding: 10px 0 6px; }
.search-results { height: min(440px, 50vh); overflow: auto; border-top: 1px solid var(--divider-color); }
.search-hit { padding: 5px 0; border-bottom: 1px solid var(--divider-color); content-visibility: auto; contain-intrinsic-size: auto 52px; }
.hit-head, .hit-match { display: flex; width: 100%; gap: 8px; min-width: 0; padding: 3px 6px; border: 0; background: none; color: var(--text-color); font-size: 12px; text-align: left; cursor: pointer; }
.hit-head:hover, .hit-match:hover, .hit-head:focus-visible, .hit-match:focus-visible { background: var(--tree-hover); }
.hit-seq, .hit-scope { flex-shrink: 0; color: var(--secondary-text); }
.hit-method { flex-shrink: 0; font-weight: 600; }
.hit-scope { min-width: 52px; }
.hit-url, .hit-text { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.hit-text { font-family: var(--font-mono); white-space: pre; }
.hit-text mark { background: var(--status-warning-bg); color: var(--status-warning-fg); }
.mono :deep(input) { font-family: var(--font-mono); }
</style>
