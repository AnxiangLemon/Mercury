<template>
  <section
    class="request-response-area"
    :class="{ collapsed: responseCollapsed, 'is-sending': sending }"
    :style="panelStyle"
    :aria-busy="sending"
  >
    <div
      class="request-response-resizer"
      title="拖动调整高度 · 双击展开/收起"
      @mousedown.prevent="startResize"
      @dblclick.prevent="toggleCollapse"
    >
      <span class="response-resizer-grip" aria-hidden="true" />
    </div>
    <div
      v-show="!responseCollapsed"
      class="request-response-head"
    >
      <div class="response-head-left">
        <div class="response-head-tabs">
          <button
            type="button"
            class="response-head-tab"
            :class="{ active: responseTab === 'body' }"
            @click="$emit('update:responseTab', 'body')"
          >
            Body
          </button>
          <button
            type="button"
            class="response-head-tab"
            :class="{ active: responseTab === 'headers' }"
            @click="$emit('update:responseTab', 'headers')"
          >
            Headers
            <span v-if="headerCount" class="response-tab-count">{{ headerCount }}</span>
          </button>
          <button
            v-for="tab in extraTabs"
            :key="tab.name"
            type="button"
            class="response-head-tab"
            :class="{ active: responseTab === tab.name }"
            @click="$emit('update:responseTab', tab.name)"
          >
            {{ tab.label }}
            <span v-if="tab.count" class="response-tab-count">{{ tab.count }}</span>
          </button>
        </div>
        <div v-if="response && !response.error" class="request-response-meta">
          <span class="response-status" :class="statusClass(response.statusCode)">
            {{ formatStatusLabel(response) }}
          </span>
          <template v-if="!response.live">
            <span class="response-meta-item">{{ response.durationMs }} ms</span>
            <span class="response-meta-dot" aria-hidden="true">·</span>
            <span class="response-meta-item">{{ formatBytes(response.size) }}</span>
          </template>
          <span
            v-if="response.charset && response.charset !== 'utf-8'"
            class="response-charset"
            :title="`响应按 ${response.charset.toUpperCase()} 解码`"
          >{{ response.charset.toUpperCase() }}</span>
          <span
            v-if="response.truncated || response.decompressedTruncated"
            class="response-truncated"
            title="响应体超过大小上限，已截断"
          >已截断</span>
          <span v-if="sending" class="response-sending-chip" role="status">
            <span class="response-spinner" aria-hidden="true" />
            {{ response.live ? '接收中' : '发送中' }}
          </span>
        </div>
        <span v-else-if="sending" class="response-sending-chip" role="status">
          <span class="response-spinner" aria-hidden="true" />
          发送中
        </span>
      </div>
      <div class="response-head-toolbar">
        <template v-if="response && !response.error && responseTab === 'body'">
          <div class="response-search-bar">
            <el-input
              ref="searchInputRef"
              v-model="searchQuery"
              size="small"
              class="response-search-input"
              placeholder="搜索..."
              clearable
              @input="onSearchInput"
              @clear="onSearchClear"
              @keydown.enter.exact="findNext"
              @keydown.shift.enter="findPrev"
            />
            <template v-if="debouncedSearch && searchMatchCount">
              <span class="response-search-count">
                {{ searchMatchIndex + 1 }}/{{ searchMatchCount }}{{ searchMatchCapped ? '+' : '' }}
              </span>
              <button type="button" class="response-search-nav" title="上一个" @click="findPrev">↑</button>
              <button type="button" class="response-search-nav" title="下一个" @click="findNext">↓</button>
            </template>
          </div>
        </template>
        <div v-if="response && !response.error" class="response-toolbar-actions">
          <button
            v-if="responseTab === 'body' || responseTab === 'headers'"
            type="button"
            class="response-icon-btn"
            :title="responseTab === 'headers' ? '复制全部响应头' : '复制响应体'"
            :aria-label="responseTab === 'headers' ? '复制全部响应头' : '复制响应体'"
            @click="copyCurrent"
          >
            <el-icon><CopyDocument /></el-icon>
          </button>
          <button
            v-if="responseTab === 'body'"
            type="button"
            class="response-icon-btn"
            title="下载响应体"
            aria-label="下载响应体"
            @click="downloadBody"
          >
            <el-icon><Download /></el-icon>
          </button>
          <el-dropdown
            v-if="responseTab === 'body'"
            trigger="click"
            popper-class="response-diff-popover"
            @command="sendDiff"
          >
            <button type="button" class="response-diff-btn" title="把响应发送到 Diff">
              Diff
              <el-icon><ArrowDown /></el-icon>
            </button>
            <template #dropdown>
              <el-dropdown-menu>
                <el-dropdown-item command="left">发送到 Diff 左侧</el-dropdown-item>
                <el-dropdown-item command="right">发送到 Diff 右侧</el-dropdown-item>
              </el-dropdown-menu>
            </template>
          </el-dropdown>
        </div>
        <el-radio-group
          v-if="response && !response.error && responseTab === 'body'"
          :model-value="responseViewMode"
          size="small"
          class="response-view-mode"
          @update:model-value="$emit('update:responseViewMode', $event)"
        >
          <el-radio-button value="text">Text</el-radio-button>
          <el-radio-button value="hex">Hex</el-radio-button>
        </el-radio-group>
        <button
          type="button"
          class="response-collapse-btn"
          title="收起响应"
          @click="toggleCollapse"
        >
          <el-icon><ArrowDown /></el-icon>
        </button>
      </div>
    </div>
    <button
      v-if="responseCollapsed"
      type="button"
      class="response-expand-bar"
      title="展开响应"
      @click="toggleCollapse"
    >
      <el-icon><ArrowUp /></el-icon>
      <span>响应</span>
      <template v-if="response && !response.error">
        <span class="response-status" :class="statusClass(response.statusCode)">
          {{ formatStatusLabel(response) }}
        </span>
        <span class="response-meta-item">{{ response.durationMs }} ms</span>
        <span class="response-meta-item">{{ formatBytes(response.size) }}</span>
      </template>
      <span v-if="sending" class="response-collapsed-sending">发送中…</span>
    </button>
    <div v-show="!responseCollapsed" ref="bodyWrapRef" class="request-response-body-wrap selectable" tabindex="0">
      <div v-if="sending" class="response-sending-bar" aria-hidden="true"><span /></div>
      <template v-if="!response">
        <div class="request-response-empty">
          <span class="response-empty-icon" aria-hidden="true">⇢</span>
          <span>{{ sending ? '正在发送请求…' : '点击「发送」查看响应' }}</span>
          <span class="response-empty-hint">Ctrl + Enter 发送 · 拖动上边分隔条调整高度</span>
        </div>
      </template>
      <template v-else-if="response.error && responseTab !== 'timing'">
        <div class="request-response-error-box">
          <span class="response-error-title">请求失败</span>
          <pre class="request-response-body request-response-error selectable">{{ response.error }}</pre>
        </div>
      </template>
      <template v-else-if="responseTab === 'headers'">
        <div class="request-response-headers-scroll selectable">
          <table class="request-kv-table response-headers-table selectable">
            <tbody>
              <tr v-for="(row, idx) in headerRows" :key="idx">
                <td class="hdr-key">{{ row.key }}</td>
                <td>{{ row.value }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </template>
      <ResponseTimings v-else-if="responseTab === 'timing' && response.timings" :response="response" />
      <ResponseEvents v-else-if="responseTab === 'events' && response.stream" :events="response.events" />
      <template v-else>
        <div
          v-if="response.truncated || response.decompressedTruncated"
          class="response-body-notice"
        >
          {{ response.truncated ? '响应体超过大小上限，仅显示已接收部分。' : '' }}
          {{ response.decompressedTruncated ? '解压后超过 10 MB，仅显示前 10 MB。' : '' }}
        </div>
        <pre v-if="searchSnippet" class="request-response-body response-search-snippet selectable">
          <span v-if="searchSnippet.hasPrefix" class="response-snippet-ellipsis">…</span>{{ searchSnippet.before }}<mark class="response-search-hit active">{{ searchSnippet.match }}</mark>{{ searchSnippet.after }}<span v-if="searchSnippet.hasSuffix" class="response-snippet-ellipsis">…</span>
        </pre>
        <pre v-else-if="debouncedSearch && searchMatchCount === 0" class="request-response-body response-search-empty">未找到「{{ debouncedSearch }}」</pre>
        <pre
          v-else-if="highlightedBody"
          class="request-response-body response-body-json selectable"
          v-html="highlightedBody"
        ></pre>
        <pre v-else class="request-response-body selectable">{{ visibleBodyText }}</pre>
        <div v-if="hasMoreBody && !debouncedSearch" class="response-load-more">
          <span class="response-load-more-hint">
            已显示 {{ formatBytes(visibleBodyText.length) }} / {{ formatBytes(fullBodyText.length) }}
          </span>
          <el-button size="small" link type="primary" @click="loadMore">加载更多</el-button>
          <el-button size="small" link @click="loadAll">全部加载</el-button>
        </div>
      </template>
    </div>
  </section>
</template>

<script setup>
import { ref, computed, watch, nextTick, shallowRef, onBeforeUnmount, onActivated, onDeactivated } from 'vue'
import { ArrowDown, ArrowUp, CopyDocument, Download } from '@element-plus/icons-vue'
import ResponseEvents from './ResponseEvents.vue'
import ResponseTimings from './ResponseTimings.vue'
import * as Native from '../../desktop/api.js'
import { wrapHexForDisplay } from '@/utils/sniff'
import { bytesToHex, responseBase64, responseBytes, responseFilename } from '@/utils/responseFormat'
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'
import { highlightJson } from '@/utils/jsonEditor'
import { copyText } from '@/utils/cryptUtils'
import { safeFilename } from '@/utils/objectUtils'
import { toastSuccess, toastError, toastWarning } from '@/utils/notification'
import {
  RESPONSE_LAZY_CHUNK,
  RESPONSE_PANEL_MIN,
  RESPONSE_RESIZER_HEIGHT,
  countMatches,
  buildSearchSnippet,
} from '@/utils/responseDisplay'

const HIGHLIGHT_LIMIT = 160000

const props = defineProps({
  response: { type: Object, default: null },
  responseTab: { type: String, default: 'body' },
  responseViewMode: { type: String, default: 'text' },
  sending: { type: Boolean, default: false },
  requestName: { type: String, default: '' },
  formatStatusLabel: { type: Function, required: true },
  statusClass: { type: Function, required: true },
  formatBytes: { type: Function, required: true },
  mainRef: { type: Object, default: null },
})

const emit = defineEmits(['update:responseTab', 'update:responseViewMode', 'send-diff'])

const bodyWrapRef = ref(null)
const searchInputRef = ref(null)
const panelHeight = ref(RESPONSE_PANEL_MIN)
const responseCollapsed = ref(false)
const visibleLength = ref(RESPONSE_LAZY_CHUNK)
const searchQuery = ref('')
const debouncedSearch = ref('')
const searchMatchIndex = ref(0)
const searchMatchCount = ref(0)
const searchMatchCapped = ref(false)
const searchSnippet = shallowRef(null)
let searchDebounceTimer = null

function loadStoredHeight() {
  try {
    const n = parseInt(getPrefSection('request')?.responsePanelHeight ?? '', 10)
    if (n >= RESPONSE_PANEL_MIN) return n
  } catch {
    /* ignore */
  }
  return 380
}

panelHeight.value = loadStoredHeight()

// 原始响应由父组件保留，只回收可重建的 Hex、展开区域和查询片段。
const released = ref(false)
let releaseTimer
onDeactivated(() => {
  clearTimeout(releaseTimer)
  releaseTimer = setTimeout(() => {
    released.value = true
    visibleLength.value = RESPONSE_LAZY_CHUNK
    searchSnippet.value = null
  }, 120000)
})
onActivated(() => {
  clearTimeout(releaseTimer)
  released.value = false
})
onBeforeUnmount(() => clearTimeout(releaseTimer))

const fullBodyText = computed(() => {
  if (released.value || !props.response || props.response.error) return ''
  if (props.responseViewMode === 'hex') {
    return wrapHexForDisplay(bytesToHex(responseBytes(props.response)))
  }
  return props.response.bodyPretty ?? props.response.body ?? ''
})

const visibleBodyText = computed(() => {
  const full = fullBodyText.value
  if (full.length <= visibleLength.value) return full
  return `${full.slice(0, visibleLength.value)}\n\n… (还有 ${formatSize(full.length - visibleLength.value)} 未显示，点击下方加载)`
})

const hasMoreBody = computed(() => !debouncedSearch.value && fullBodyText.value.length > visibleLength.value)

const highlightedBody = computed(() => {
  if (props.responseTab !== 'body' || props.responseViewMode !== 'text') return ''
  if (!props.response?.bodyIsJson || debouncedSearch.value || hasMoreBody.value) return ''
  if (fullBodyText.value.length > HIGHLIGHT_LIMIT) return ''
  return highlightJson(fullBodyText.value)
})

const headerRows = computed(() => {
  const rows = Object.entries(props.response?.headers || {}).map(([key, value]) => ({ key, value }))
  for (const cookie of props.response?.setCookies || []) {
    rows.push({ key: 'Set-Cookie', value: cookie })
  }
  return rows
})

const headerCount = computed(() => headerRows.value.length)
const extraTabs = computed(() => [
  ...(props.response?.stream ? [{ name: 'events', label: 'Events', count: props.response.events?.length }] : []),
  ...(props.response?.timings ? [{ name: 'timing', label: 'Timing' }] : []),
])
// 事件流开始时直接看事件；其它响应没有该页签时退回 Body
watch(() => [props.response?.live, extraTabs.value.map((tab) => tab.name).join()], ([live]) => {
  if (live && props.responseTab !== 'headers' && props.responseTab !== 'events') emit('update:responseTab', 'events')
  else if (props.response && !props.response.live && !['body', 'headers'].includes(props.responseTab) && !extraTabs.value.some((tab) => tab.name === props.responseTab)) emit('update:responseTab', 'body')
})

function runSearch(query) {
  debouncedSearch.value = query
  if (!query) {
    searchMatchCount.value = 0
    searchMatchCapped.value = false
    searchMatchIndex.value = 0
    searchSnippet.value = null
    return
  }
  const text = fullBodyText.value
  const { count, capped } = countMatches(text, query)
  searchMatchCount.value = count
  searchMatchCapped.value = capped
  searchMatchIndex.value = 0
  searchSnippet.value = count > 0 ? buildSearchSnippet(text, query, 0) : null
}

function onSearchInput() {
  clearTimeout(searchDebounceTimer)
  if (!searchQuery.value.trim()) {
    runSearch('')
    return
  }
  searchDebounceTimer = setTimeout(() => {
    runSearch(searchQuery.value.trim())
  }, 280)
}

function onSearchClear() {
  clearTimeout(searchDebounceTimer)
  runSearch('')
}

function refreshSearchSnippet() {
  if (!debouncedSearch.value || !searchMatchCount.value) {
    searchSnippet.value = null
    return
  }
  searchSnippet.value = buildSearchSnippet(
    fullBodyText.value,
    debouncedSearch.value,
    searchMatchIndex.value,
  )
}

const panelStyle = computed(() => {
  if (responseCollapsed.value) {
    // 分隔条 + 收起后的展开条
    return { height: `${RESPONSE_RESIZER_HEIGHT + 28}px`, minHeight: '0', flex: '0 0 auto' }
  }
  return { height: `${panelHeight.value}px` }
})

function formatSize(n) {
  return props.formatBytes(n)
}

function getMaxHeight() {
  const mainH = props.mainRef?.clientHeight ?? 0
  return mainH > 0 ? Math.max(RESPONSE_PANEL_MIN, mainH - 152) : 520
}

onBeforeUnmount(() => clearTimeout(searchDebounceTimer))

function toggleCollapse() {
  if (responseCollapsed.value) {
    responseCollapsed.value = false
  } else {
    responseCollapsed.value = true
  }
}

function startResize(e) {
  const wasCollapsed = responseCollapsed.value
  if (responseCollapsed.value) {
    responseCollapsed.value = false
  }
  const startY = e.clientY
  const startH = wasCollapsed ? panelHeight.value
    : parseFloat(getComputedStyle(e.currentTarget.closest('.request-response-area')).height)

  const onMove = (ev) => {
    const maxH = getMaxHeight()
    const next = startH + (startY - ev.clientY)
    panelHeight.value = Math.min(maxH, Math.max(RESPONSE_PANEL_MIN, next))
  }

  const onUp = () => {
    patchPrefSection('request', {
      responsePanelHeight: panelHeight.value,
    })
    document.removeEventListener('mousemove', onMove)
    document.removeEventListener('mouseup', onUp)
    document.body.style.cursor = ''
    document.body.style.userSelect = ''
  }

  document.body.style.cursor = 'ns-resize'
  document.body.style.userSelect = 'none'
  document.addEventListener('mousemove', onMove)
  document.addEventListener('mouseup', onUp)
}

function loadMore() {
  visibleLength.value += RESPONSE_LAZY_CHUNK
}

function loadAll() {
  visibleLength.value = fullBodyText.value.length
}

function findNext() {
  if (!searchMatchCount.value) return
  searchMatchIndex.value = (searchMatchIndex.value + 1) % searchMatchCount.value
  refreshSearchSnippet()
  scrollToActiveMatch()
}

function findPrev() {
  if (!searchMatchCount.value) return
  searchMatchIndex.value = (searchMatchIndex.value - 1 + searchMatchCount.value) % searchMatchCount.value
  refreshSearchSnippet()
  scrollToActiveMatch()
}

function scrollToActiveMatch() {
  nextTick(() => {
    bodyWrapRef.value?.querySelector('.response-search-hit.active')?.scrollIntoView({ block: 'center' })
  })
}

async function copyCurrent() {
  const isHeaders = props.responseTab === 'headers'
  const text = isHeaders
    ? headerRows.value.map((row) => `${row.key}: ${row.value}`).join('\n')
    : fullBodyText.value
  if (!text) {
    toastWarning('没有可复制的内容')
    return
  }
  const ok = await copyText(text)
  if (ok) toastSuccess(isHeaders ? '已复制响应头' : '已复制响应体')
  else toastError('复制失败')
}

async function downloadBody() {
  if (!props.response || props.response.error) return
  const name = responseFilename(props.response, safeFilename(props.requestName || 'response', 'response'))
  try {
    const path = await Native.SelectExportFile(name)
    if (!path) return
    await Native.WriteExportBytes(path, responseBase64(props.response))
    toastSuccess('响应体已保存')
  } catch (e) {
    toastError(e?.message || String(e))
  }
}

function sendDiff(side) {
  const text = props.response?.bodyPretty ?? props.response?.body ?? ''
  if (!text) {
    toastWarning('当前没有可对比的响应体')
    return
  }
  emit('send-diff', side === 'right' ? 'right' : 'left', text)
}

function focusSearch() {
  if (props.responseTab !== 'body') emit('update:responseTab', 'body')
  nextTick(() => searchInputRef.value?.focus())
}

defineExpose({ focusSearch })

watch(
  () => props.response,
  () => {
    visibleLength.value = RESPONSE_LAZY_CHUNK
    searchQuery.value = ''
    debouncedSearch.value = ''
    searchMatchCount.value = 0
    searchMatchCapped.value = false
    searchMatchIndex.value = 0
    searchSnippet.value = null
    clearTimeout(searchDebounceTimer)
  },
)

watch([fullBodyText, () => props.responseViewMode], () => {
  if (!released.value && debouncedSearch.value) runSearch(debouncedSearch.value)
})

</script>

<style scoped>
.request-response-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px 14px;
  padding: 4px 10px 4px 14px;
  min-height: 40px;
  flex-wrap: nowrap;
  overflow: hidden;
  background: color-mix(in srgb, var(--input-bg) 45%, transparent);
}

.response-head-left {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
  flex: 1 0 auto;
}

.response-head-tabs {
  display: flex;
  align-items: center;
  gap: 2px;
  flex-shrink: 0;
}

.response-head-tab {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 5px 9px;
  border: none;
  border-radius: 0;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--secondary-text);
  font-size: 13px;
  font-weight: 500;
  cursor: pointer;
  line-height: 1.4;
  white-space: nowrap;
  transition: color 0.12s;
}

.response-head-tab:hover {
  color: var(--editor-text-color);
  background: transparent;
}

.response-head-tab.active {
  color: var(--primary-color);
  background: transparent;
  border-bottom-color: var(--primary-color);
  font-weight: 600;
}

.response-tab-count {
  min-width: 16px;
  height: 16px;
  padding: 0 5px;
  border-radius: 8px;
  background: var(--primary-muted-bg);
  color: var(--primary-color);
  font-size: 10px;
  font-weight: 700;
  line-height: 16px;
  text-align: center;
}

.response-head-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex: 0 1 auto;
  min-width: 0;
  justify-content: flex-end;
  flex-wrap: nowrap;
}

.response-toolbar-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border: 1px solid var(--divider-color);
  border-radius: 6px;
  background: color-mix(in srgb, var(--bg-color) 70%, transparent);
  flex-shrink: 0;
}

.response-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  padding: 0;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--secondary-text);
  cursor: pointer;
}

.response-icon-btn:hover {
  color: var(--editor-text-color);
  background: var(--tree-hover);
}

.response-diff-btn {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 24px;
  padding: 0 6px;
  border: none;
  border-left: 1px solid var(--divider-color);
  background: transparent;
  color: var(--secondary-text);
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
}

.response-diff-btn:hover {
  color: var(--primary-color);
  background: var(--tree-hover);
}

.response-search-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 1;
  min-width: 0;
}

.response-search-input {
  width: 128px;
  max-width: 180px;
  flex-shrink: 1;
  min-width: 56px;
  transition: width 0.15s ease;
}

.response-search-input:focus-within {
  width: 180px;
}

.response-search-input :deep(.el-input__wrapper) {
  padding: 0 8px;
  background: var(--input-bg);
}

.response-search-count {
  font-size: 11px;
  color: var(--secondary-text);
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}

.response-search-nav {
  padding: 0 4px;
  border: none;
  background: transparent;
  color: var(--secondary-text);
  font-size: 12px;
  cursor: pointer;
  line-height: 1;
}

.response-search-nav:hover {
  color: var(--primary-color);
}

.response-view-mode {
  flex-shrink: 0;
}

.response-view-mode :deep(.el-radio-button__inner) {
  padding: 4px 8px;
  font-size: 12px;
}

.response-collapse-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  padding: 0;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--secondary-text);
  cursor: pointer;
  flex-shrink: 0;
}

.response-collapse-btn:hover {
  color: var(--editor-text-color);
  background: var(--tree-hover);
}

.response-expand-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  height: 28px;
  padding: 0 12px;
  border: none;
  border-top: 1px solid var(--border-color);
  background: var(--input-bg);
  color: var(--secondary-text);
  font-size: 12px;
  cursor: pointer;
}

.response-expand-bar:hover {
  color: var(--editor-text-color);
  background: var(--tree-hover);
}

.response-expand-bar .response-meta-item {
  font-size: 12px;
  color: var(--secondary-text);
}

.response-collapsed-sending {
  margin-left: auto;
  color: var(--primary-color);
  font-size: 11px;
}

.response-resizer-grip {
  display: block;
  width: 28px;
  height: 3px;
  margin: 2px auto 0;
  border-radius: 2px;
  background: color-mix(in srgb, var(--border-color) 80%, transparent);
  opacity: 0;
  transition: opacity 0.12s, background 0.12s;
}

.request-response-resizer:hover .response-resizer-grip {
  opacity: 1;
  background: var(--primary-color);
}

.request-response-meta {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-shrink: 1;
  min-width: 0;
  font-size: 12px;
  white-space: nowrap;
  overflow: hidden;
}

.response-status {
  font-weight: 700;
  padding: 2px 7px;
  border-radius: 5px;
  font-size: 11px;
  font-variant-numeric: tabular-nums;
}

.response-meta-item {
  color: var(--secondary-text);
  font-variant-numeric: tabular-nums;
}

.response-meta-dot {
  color: var(--border-color);
}

.response-charset,
.response-truncated {
  padding: 1px 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--secondary-text) 12%, transparent);
  color: var(--secondary-text);
  font-size: 10px;
  font-weight: 600;
  letter-spacing: 0.02em;
}

.response-truncated {
  color: var(--status-warning-fg);
  background: var(--status-warning-bg);
}

.request-response-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 7px;
  height: 100%;
  color: var(--secondary-text);
  font-size: 13px;
}

.response-empty-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 34px;
  height: 34px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--primary-color) 9%, transparent);
  color: var(--primary-color);
  font-size: 19px;
}

.response-empty-hint {
  font-size: 11px;
  opacity: 0.72;
}

.response-load-more {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border-top: 1px solid var(--border-color);
  font-size: 12px;
}

.response-load-more-hint {
  color: var(--secondary-text);
}

.request-response-area.collapsed .request-response-body-wrap {
  display: none;
}

.request-response-area.collapsed {
  min-height: 0 !important;
  max-height: none;
  flex: 0 0 auto;
  border-top: none;
}

.request-response-area.collapsed .request-response-resizer {
  border-top: 1px solid var(--border-color);
}

:deep(.response-search-hit.active) {
  background: color-mix(in srgb, var(--primary-color) 55%, transparent);
  outline: 1px solid var(--primary-color);
  color: inherit;
  padding: 0;
}

.response-search-snippet {
  white-space: pre-wrap;
  word-break: break-word;
}

.response-snippet-ellipsis,
.response-search-empty {
  color: var(--secondary-text);
}

.request-response-error-box {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 12px 14px;
}

.response-error-title {
  color: var(--danger-text);
  font-size: 12px;
  font-weight: 700;
}

.request-response-body-wrap .request-response-error {
  padding: 0;
  color: var(--danger-text);
}

.response-sending-bar {
  position: sticky;
  top: 0;
  left: 0;
  z-index: 3;
  height: 2px;
  overflow: hidden;
  background: color-mix(in srgb, var(--primary-color) 14%, transparent);
}

.response-sending-bar span {
  display: block;
  width: 36%;
  height: 100%;
  border-radius: 2px;
  background: var(--primary-color);
  animation: response-sending-slide 1.1s ease-in-out infinite;
}

@keyframes response-sending-slide {
  0% { transform: translateX(-110%); }
  100% { transform: translateX(310%); }
}

.response-sending-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  padding: 2px 8px;
  border: 1px solid color-mix(in srgb, var(--primary-color) 22%, var(--divider-color));
  border-radius: 999px;
  background: color-mix(in srgb, var(--primary-color) 7%, transparent);
  color: var(--primary-color);
  font-size: 11px;
  white-space: nowrap;
  pointer-events: none;
}

.response-spinner {
  width: 10px;
  height: 10px;
  border: 1.5px solid color-mix(in srgb, var(--primary-color) 28%, transparent);
  border-top-color: var(--primary-color);
  border-radius: 50%;
  animation: response-spin 0.8s linear infinite;
}

@keyframes response-spin {
  to { transform: rotate(360deg); }
}

.response-body-notice {
  margin: 8px 12px 0;
  padding: 6px 10px;
  border: 1px solid var(--status-warning-bg);
  border-radius: 5px;
  background: color-mix(in srgb, var(--status-warning-bg) 55%, transparent);
  color: var(--status-warning-fg);
  font-size: 11px;
  line-height: 1.5;
}

.request-response-body-wrap .response-body-json {
  word-break: break-word;
  tab-size: 2;
}

.response-body-json :deep(.json-key) {
  color: var(--primary-color);
}

.response-body-json :deep(.json-string) {
  color: var(--status-success-fg);
}

.response-body-json :deep(.json-literal) {
  color: var(--status-warning-fg);
}

.request-response-area {
  container-type: inline-size;
}

/* 面板较窄时工具栏换到第二行，避免盖住状态码 */
@container (max-width: 640px) {
  .request-response-head {
    flex-wrap: wrap;
    row-gap: 4px;
  }

  .response-head-toolbar {
    margin-left: auto;
  }
}
</style>

<style>
.response-diff-popover.el-popper {
  background: var(--menu-bg) !important;
  border-color: var(--menu-border) !important;
}

.response-diff-popover .el-dropdown-menu {
  background: var(--menu-bg);
}

.response-diff-popover .el-dropdown-menu__item {
  font-size: 13px;
  color: var(--editor-text-color);
}

.response-diff-popover .el-dropdown-menu__item:hover {
  background: var(--menu-hover-bg);
  color: var(--primary-color);
}
</style>
