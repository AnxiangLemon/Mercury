<script setup>
import { computed, nextTick, onUnmounted, ref, shallowRef, watch } from 'vue'
import { Search, CopyDocument, Switch, Close, ArrowUp, ArrowDown, MagicStick, WarningFilled, InfoFilled } from '@element-plus/icons-vue'
import { highlightJson } from '@/utils/jsonEditor'
import { buildBodyModel, isTruncatedBody, visibleBodyLines } from '@/utils/httpBodyModel'
import { copyText } from '@/utils/cryptUtils'
import { formatBytes } from '@/utils/sniff'
import { bodySearchRanges } from '@/utils/sniffSearch'
import SearchMarkedText from './SearchMarkedText.vue'

const props = defineProps({
  text: { type: String, default: '' },
  mode: { type: String, default: 'text' },
  hex: { type: String, default: '' },
  loading: Boolean,
  dormant: Boolean,
  note: { type: String, default: '' },
  truncated: Boolean,
  /** 当前 text 只是预览，剩余已保留的字节需要按需加载 */
  preview: Boolean,
  bodySize: { type: Number, default: 0 },
  searchRange: { type: Object, default: null },
})
const emit = defineEmits(['update:mode', 'load'])
const AUTO_FORMAT_LIMIT = 256 * 1024
const presentation = ref('raw')
const wrap = ref(true)
const query = ref('')
const searchVisible = ref(false)
const searchRef = ref(null)
const matchIndex = ref(-1)
const scrollRef = ref(null)
const busy = ref(false)
const model = shallowRef({ lines: [], json: false, error: '' })
const collapsed = shallowRef(new Set())
let worker
let generation = 0
let savedPosition = null

function stopWorker() {
  worker?.terminate()
  worker = null
  busy.value = false
}

function processBody() {
  const current = ++generation
  stopWorker()
  if (props.dormant) {
    model.value = { lines: [], json: false, error: '' }
    return
  }
  if (!savedPosition) {
    collapsed.value = new Set()
    matchIndex.value = -1
  }
  if (presentation.value === 'raw') {
    model.value = buildBodyModel(props.text)
    return
  }
  busy.value = true
  model.value = { lines: [], json: false, error: '' }
  try {
    worker = new Worker(new URL('../../utils/httpBody.worker.js', import.meta.url), { type: 'module' })
    worker.onmessage = ({ data }) => {
      if (current !== generation) return
      model.value = data
      stopWorker()
    }
    worker.onerror = () => {
      if (current !== generation) return
      model.value = { lines: [], json: false, error: '格式化失败，请切换原始视图' }
      stopWorker()
    }
    worker.postMessage({ text: props.text, format: true })
  } catch {
    model.value = { lines: [], json: false, error: '格式化不可用，请切换原始视图' }
    stopWorker()
  }
}

const captureTruncated = computed(() => props.truncated || isTruncatedBody(props.text))
const availableBody = computed(() => captureTruncated.value ? '已保留部分' : '完整正文')
const copyHint = computed(() => {
  if (props.mode === 'text' && props.preview) return `加载${availableBody.value}后可复制`
  if (captureTruncated.value) return '复制已保留部分'
  return props.mode === 'hex' ? '复制十六进制正文' : '复制正文'
})
watch([() => props.text, () => props.preview, () => props.dormant], ([text, preview, dormant]) => {
  if (dormant) {
    savedPosition ??= { top: scrollRef.value?.scrollTop || 0, left: scrollRef.value?.scrollLeft || 0 }
  } else if (!savedPosition) {
    query.value = ''
    presentation.value = !props.searchRange && !preview && !captureTruncated.value && text.length <= AUTO_FORMAT_LIMIT && /^\s*[\[{]/.test(text) ? 'formatted' : 'raw'
  }
  processBody()
}, { immediate: true })
watch(() => props.truncated, truncated => {
  if (truncated && presentation.value !== 'raw') presentation.value = 'raw'
})
watch(presentation, processBody)
watch([() => props.searchRange?.start, () => props.searchRange?.end], () => {
  if (props.searchRange) presentation.value = 'raw'
})
const highlighted = computed(() => bodySearchRanges(props.text, presentation.value === 'raw' ? props.searchRange : null))
const visible = computed(() => visibleBodyLines(model.value.lines, collapsed.value))
const matches = computed(() => {
  const term = query.value.toLocaleLowerCase()
  return term ? model.value.lines.filter(line => line.text.toLocaleLowerCase().includes(term)).map(line => line.number) : []
})
const currentMatch = computed(() => matches.value[matchIndex.value])
const canFormat = computed(() => !props.preview && !captureTruncated.value && /^\s*[\[{]/.test(props.text))

async function openSearch() {
  searchVisible.value = true
  await nextTick()
  searchRef.value?.focus()
}
function closeSearch() {
  searchVisible.value = false
  query.value = ''
}
function onReaderKeydown(event) {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f' && props.mode === 'text') {
    event.preventDefault()
    event.stopPropagation()
    void openSearch()
  }
  if (event.key === 'Escape' && searchVisible.value) {
    event.preventDefault()
    event.stopPropagation()
    closeSearch()
  }
}

function toggleFold(line) {
  const value = new Set(collapsed.value)
  const index = line.number - 1
  value.has(index) ? value.delete(index) : value.add(index)
  collapsed.value = value
}
async function findNext(delta = 1) {
  if (!matches.value.length) return
  matchIndex.value = (matchIndex.value + delta + matches.value.length) % matches.value.length
  collapsed.value = new Set()
  await nextTick()
  scrollRef.value?.querySelector('.body-line.is-match')?.scrollIntoView({ block: 'center' })
}
watch([query, () => model.value.lines], () => {
  if (savedPosition) return
  matchIndex.value = -1
  void findNext()
})
watch([() => props.dormant, () => props.loading, busy], () => {
  if (!savedPosition || props.dormant || props.loading || busy.value) return
  scrollRef.value?.scrollTo(savedPosition)
  savedPosition = null
}, { flush: 'post' })
onUnmounted(stopWorker)

</script>

<template>
  <section class="http-body-reader" tabindex="0" @keydown="onReaderKeydown">
    <div class="body-reader-toolbar">
      <div v-if="$slots.tabs" class="body-reader-tabs">
        <slot name="tabs" />
      </div>
      <el-radio-group
        :model-value="mode"
        size="small"
        class="body-mode-switch"
        aria-label="正文显示方式"
        @update:model-value="emit('update:mode', $event)"
      >
        <el-radio-button value="text">Text</el-radio-button>
        <el-radio-button value="hex">Hex</el-radio-button>
      </el-radio-group>
      <el-button
        v-if="canFormat && mode === 'text'"
        text
        size="small"
        class="body-format-toggle"
        :class="{ 'is-active': presentation === 'formatted' }"
        :aria-pressed="presentation === 'formatted'"
        :title="presentation === 'formatted' ? '查看原始正文' : '格式化 JSON'"
        @click="presentation = presentation === 'formatted' ? 'raw' : 'formatted'"
      >
        <el-icon><MagicStick /></el-icon>
        <span>格式化</span>
      </el-button>
      <div class="body-reader-actions">
        <button
          v-if="mode === 'text'"
          type="button"
          class="reader-icon-btn"
          :class="{ active: wrap }"
          :aria-pressed="wrap"
          aria-label="自动换行"
          title="自动换行"
          @click="wrap = !wrap"
        >
          <el-icon :size="14"><Switch /></el-icon>
        </button>
        <button
          v-if="mode === 'text'"
          type="button"
          class="reader-icon-btn"
          :class="{ active: searchVisible }"
          :aria-pressed="searchVisible"
          :disabled="preview"
          :aria-label="preview ? `加载${availableBody}后可搜索` : '搜索正文'"
          :title="preview ? `加载${availableBody}后可搜索` : '搜索正文（Ctrl+F）'"
          @click="searchVisible ? closeSearch() : openSearch()"
        >
          <el-icon :size="14"><Search /></el-icon>
        </button>
        <button
          type="button"
          class="reader-icon-btn"
          :disabled="mode === 'hex' ? !hex : (preview || !text)"
          :aria-label="copyHint"
          :title="copyHint"
          @click="copyText(mode === 'hex' ? hex : text)"
        >
          <el-icon :size="14"><CopyDocument /></el-icon>
        </button>
      </div>
    </div>
    <slot name="banner" />
    <div v-if="preview && mode === 'text'" class="body-reader-preview" role="status">
      <el-icon :size="13"><InfoFilled /></el-icon>
      <span>
        当前仅显示正文预览<template v-if="bodySize">（传输大小 {{ formatBytes(bodySize) }}）</template>。
      </span>
      <el-button text size="small" type="primary" :loading="loading" @click="emit('load')">
        加载{{ availableBody }}
      </el-button>
    </div>
    <div v-if="captureTruncated" class="body-reader-truncated" role="status">
      <el-icon :size="13"><WarningFilled /></el-icon>
      <span>正文未能完整捕获，仅显示已保留部分，无法完整格式化。</span>
    </div>
    <div class="body-reader-body">
      <div v-if="mode === 'text' && searchVisible" class="body-reader-search">
        <el-input
          ref="searchRef"
          v-model="query"
          :prefix-icon="Search"
          size="small"
          placeholder="搜索正文"
          clearable
          aria-label="搜索正文"
          @keydown.enter.prevent="findNext('shiftKey' in $event && $event.shiftKey ? -1 : 1)"
        />
        <span class="body-match-count">{{ matches.length ? matchIndex + 1 : 0 }}/{{ matches.length }}</span>
        <button
          type="button"
          class="reader-icon-btn"
          :disabled="!matches.length"
          aria-label="上一个匹配"
          title="上一个匹配（Shift+Enter）"
          @click="findNext(-1)"
        >
          <el-icon :size="13"><ArrowUp /></el-icon>
        </button>
        <button
          type="button"
          class="reader-icon-btn"
          :disabled="!matches.length"
          aria-label="下一个匹配"
          title="下一个匹配（Enter）"
          @click="findNext(1)"
        >
          <el-icon :size="13"><ArrowDown /></el-icon>
        </button>
        <button
          type="button"
          class="reader-icon-btn"
          aria-label="关闭搜索"
          title="关闭搜索（Esc）"
          @click="closeSearch"
        >
          <el-icon :size="13"><Close /></el-icon>
        </button>
      </div>
      <div v-if="model.error && mode === 'text'" class="body-reader-notice">{{ model.error }}</div>
      <div ref="scrollRef" class="body-reader-scroll" :class="{ 'is-wrap': wrap }">
        <template v-if="mode === 'hex'">
          <pre v-if="hex" class="body-hex-text"><SearchMarkedText :text="hex" :range="searchRange" /></pre>
          <div v-else class="body-reader-notice">{{ loading ? '加载中…' : '无 Hex 数据' }}</div>
          <div v-if="note" class="body-reader-notice">{{ note }}</div>
        </template>
        <div v-else-if="busy || (loading && !text)" class="body-reader-notice">{{ busy ? '正在格式化…' : '加载中…' }}</div>
        <template v-else>
          <div v-for="line in visible" :key="line.number" class="body-line" :class="{ 'is-match': line.number === currentMatch }">
            <span class="body-line-number">{{ line.number }}</span>
            <button v-if="line.end >= 0" class="body-fold" :title="collapsed.has(line.number - 1) ? '展开节点' : '折叠节点'"
              :aria-expanded="!collapsed.has(line.number - 1)" @click="toggleFold(line)">{{ collapsed.has(line.number - 1) ? '▸' : '▾' }}</button>
            <span v-else class="body-fold-space" />
            <!-- highlightJson escapes all captured content before adding fixed span tags. -->
            <code v-if="model.json" v-html="highlightJson(line.text).trimEnd()" />
            <code v-else-if="highlighted.has(line.number)"><SearchMarkedText :text="line.text" :range="highlighted.get(line.number)" /></code>
            <code v-else>{{ line.text }}</code>
            <span v-if="collapsed.has(line.number - 1)" class="body-fold-summary">… {{ line.end - line.number }} 行</span>
          </div>
        </template>
      </div>
    </div>
  </section>
</template>

<style scoped>
.http-body-reader {
  --body-gutter-bg: color-mix(in srgb, var(--input-bg) 55%, var(--bg-color));
  --body-segment-bg: color-mix(in srgb, var(--input-bg) 82%, var(--bg-color));
  --body-segment-active: color-mix(in srgb, var(--bg-color) 84%, var(--input-bg));
  position: relative;
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;
  overflow: hidden;
}

.body-reader-toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 3px 6px;
  min-height: 34px;
  padding: 3px 8px;
  border-bottom: 1px solid var(--border-color);
  flex-shrink: 0;
  min-width: 0;
}

.body-reader-tabs { display: flex; align-items: center; flex: 1 1 180px; min-width: 0; }

.body-mode-switch {
  display: inline-flex;
  gap: 2px;
  padding: 2px;
  border-radius: 6px;
  background: var(--body-segment-bg);
  flex-shrink: 0;
}
.body-mode-switch :deep(.el-radio-button__inner) {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 20px;
  padding: 0 8px;
  border: 0 !important;
  border-radius: 4px !important;
  background: transparent !important;
  box-shadow: none !important;
  color: var(--secondary-text);
  font-size: 12px;
  font-weight: 500;
  line-height: 20px;
}
.body-mode-switch :deep(.el-radio-button__original-radio:checked + .el-radio-button__inner) {
  background: var(--body-segment-active) !important;
  color: var(--primary-color);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(15, 23, 42, 0.12) !important;
}

.body-format-toggle {
  flex-shrink: 0;
  height: 24px;
  margin: 0 !important;
  padding: 0 8px !important;
  border-radius: 6px !important;
  color: var(--secondary-text) !important;
  font-size: 12px !important;
}
.body-format-toggle:hover {
  background: var(--btn-hover) !important;
  color: var(--editor-text-color) !important;
}
.body-format-toggle.is-active {
  background: var(--primary-muted-bg) !important;
  color: var(--primary-color) !important;
}

.body-reader-actions {
  display: inline-flex;
  align-items: center;
  gap: 1px;
  margin-left: auto;
  padding: 2px;
  border: 1px solid var(--border-color);
  border-radius: 7px;
  background: color-mix(in srgb, var(--bg-color) 72%, transparent);
  flex-shrink: 0;
}

.reader-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: var(--secondary-text);
  cursor: pointer;
  line-height: 1;
}
.reader-icon-btn:hover:not(:disabled) { color: var(--editor-text-color); background: var(--btn-hover); }
.reader-icon-btn.active { color: var(--primary-color); background: var(--primary-muted-bg); }
.reader-icon-btn:disabled { opacity: 0.4; cursor: default; }
.reader-icon-btn:focus-visible { outline: 2px solid var(--primary-color); outline-offset: 1px; }

.body-reader-truncated {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  padding: 6px 12px;
  border-bottom: 1px solid color-mix(in srgb, var(--el-color-warning) 30%, transparent);
  background: color-mix(in srgb, var(--el-color-warning) 12%, transparent);
  color: var(--el-color-warning-dark-2, #b88230);
  font-size: 12px;
  line-height: 1.4;
}

.body-reader-preview {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  padding: 4px 12px;
  border-bottom: 1px solid color-mix(in srgb, var(--el-color-primary) 24%, transparent);
  background: color-mix(in srgb, var(--el-color-primary) 8%, transparent);
  color: var(--secondary-text);
  font-size: 12px;
  line-height: 1.4;
}
.body-reader-preview .el-button {
  margin-left: auto;
  height: 22px;
  padding: 0 4px;
  font-size: 12px;
}

.body-reader-body {
  position: relative;
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;
}

.body-reader-search {
  position: absolute;
  top: 6px;
  right: 8px;
  z-index: 6;
  display: flex;
  align-items: center;
  gap: 1px;
  width: min(360px, calc(100% - 16px));
  min-height: 32px;
  padding: 3px 4px 3px 8px;
  border: 1px solid var(--border-color);
  border-radius: 8px;
  background: color-mix(in srgb, var(--bg-color) 94%, transparent);
  box-shadow: 0 12px 28px rgba(15, 23, 42, 0.16), 0 2px 6px rgba(15, 23, 42, 0.08);
  backdrop-filter: blur(10px);
}
.body-reader-search .el-input { flex: 1 1 auto; min-width: 60px; }
.body-reader-search :deep(.el-input__wrapper) { padding: 0 4px; background: transparent; box-shadow: none; }
.body-reader-search :deep(.el-input__inner) { font-size: 13px; }
.body-match-count {
  color: var(--secondary-text);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  padding: 0 2px;
}

.body-reader-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 6px 0 18px;
  scrollbar-width: thin;
  background: var(--bg-color);
}
.body-hex-text {
  margin: 0;
  padding: 4px 14px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font: 12.5px/1.65 var(--font-mono);
}
.body-reader-notice { color: var(--secondary-text); padding: 10px 14px; font-size: 13px; }

.body-line {
  display: flex;
  align-items: flex-start;
  width: max-content;
  min-width: 100%;
  min-height: 22px;
  font-family: var(--font-mono);
  font-size: 13px;
  line-height: 22px;
  box-sizing: border-box;
  padding-right: 14px;
}
.body-line:hover { background: color-mix(in srgb, var(--primary-color) 4%, transparent); }

.body-line-number {
  position: sticky;
  left: 0;
  z-index: 1;
  flex: 0 0 42px;
  padding: 0 9px 0 4px;
  background: var(--body-gutter-bg);
  border-right: 1px solid color-mix(in srgb, var(--border-color) 55%, transparent);
  color: color-mix(in srgb, var(--secondary-text) 78%, transparent);
  font-size: 12px;
  text-align: right;
  user-select: none;
  font-variant-numeric: tabular-nums;
}

.body-fold, .body-fold-space { flex: 0 0 16px; width: 16px; }
.body-fold {
  border: 0;
  padding: 0;
  background: transparent;
  color: var(--secondary-text);
  cursor: pointer;
  font: inherit;
  opacity: 0;
  transition: opacity 0.12s ease;
}
.body-line:hover .body-fold,
.body-fold[aria-expanded='false'] { opacity: 1; }
.body-fold:hover { color: var(--primary-color); }

.body-line code { padding-left: 8px; white-space: pre; font: inherit; }
.is-wrap .body-line { width: 100%; }
.is-wrap code { white-space: pre-wrap; overflow-wrap: anywhere; min-width: 0; }

.body-line.is-match {
  background: color-mix(in srgb, var(--el-color-warning) 18%, transparent);
  box-shadow: inset 2px 0 0 var(--el-color-warning);
}
.body-fold-summary { color: var(--secondary-text); white-space: nowrap; margin-left: 8px; }

:deep(.json-key) { color: var(--primary-color); }
:deep(.json-string) { color: color-mix(in srgb, var(--el-color-success) 80%, var(--editor-text-color)); }
:deep(.json-literal) { color: color-mix(in srgb, var(--el-color-warning) 84%, var(--editor-text-color)); }
</style>
