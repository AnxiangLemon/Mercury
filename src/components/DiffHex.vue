<template>
  <div v-if="!ready" class="diff-page" :aria-busy="!loadError">
    <EmptyState v-if="loadError" title="比较组读取失败" :hint="loadError" icon="!" size="page">
      <template #actions>
        <el-button type="primary" @click="loadWorkspace">重新读取</el-button>
      </template>
    </EmptyState>
    <EmptyState v-else title="正在读取比较组…" hint="请稍候" icon="…" size="page" />
  </div>
  <div v-else class="diff-page">
    <ModuleSubNav
      ref="tabNavRef"
      keyboard-navigation
      :model-value="activeId"
      :items="slotList"
      key-field="id"
      addable
      :add-disabled="!canAdd"
      add-title="新建比较组"
      :editable-key="editingKey"
      :edit-value="editingLabel"
      :get-title="(slot) => `双击重命名 · ${slot.label}${formatTime(slot.updatedAt) ? ` · ${formatTime(slot.updatedAt)}` : ''}`"
      aria-label="Diff 比较组"
      @update:model-value="onSelectSlot"
      @update:edit-value="editingLabel = $event"
      @item-dblclick="startTabEdit"
      @edit-enter="saveTabEdit"
      @edit-blur="cancelTabEdit"
      @add="onAddSlot"
    />

    <div class="toolbar theme-toolbar">
      <div class="toolbar-left">
        <el-button v-if="!isDiffMode" type="primary" @click="runDiff">比较</el-button>
        <el-button
          v-else
          class="diff-icon-btn"
          circle
          size="small"
          title="返回编辑"
          @click="exitDiffMode"
        >
          <el-icon :size="14"><Back /></el-icon>
        </el-button>
        <el-button v-if="!isDiffMode" @click="swapInputs">交换左右</el-button>
      </div>
      <div class="toolbar-right">
        <div v-if="diffDisplayIndexes.length > 0" class="diff-nav">
          <el-button class="diff-icon-btn" circle size="small" title="上一处差异" @click="gotoPrevDiff">
            <el-icon :size="14"><ArrowUp /></el-icon>
          </el-button>
          <span class="diff-info">差异: {{ currentDiffIndex + 1 }}/{{ diffDisplayIndexes.length }}</span>
          <el-button class="diff-icon-btn" circle size="small" title="下一处差异" @click="gotoNextDiff">
            <el-icon :size="14"><ArrowDown /></el-icon>
          </el-button>
        </div>
        <span v-else-if="isDiffMode" class="diff-info success">完全相同</span>
        <button
          v-if="!isDiffMode"
          type="button"
          class="diff-action-btn danger"
          title="删除当前比较组"
          :disabled="!activeId"
          @click="onRemoveSlot"
        >
          删除比较组
        </button>
      </div>
    </div>

    <div class="diff-container">
      <div ref="rowProbe" class="diff-row-probe" aria-hidden="true" />
      <div class="diff-panel">
        <div class="diff-panel-head">原始数据</div>
        <el-input
          v-if="!isDiffMode"
          v-model="text1"
          type="textarea"
          placeholder="请输入第一组数据（左侧 / Original）"
          class="hex-box"
        />
        <div
          v-else
          ref="leftPanel"
          class="hex-box display-box"
          @scroll="onPanelScroll(leftPanel)"
        >
          <DiffRows side="left" v-bind="rowsView" @toggle-fold="toggleFold" />
        </div>
      </div>

      <div class="diff-panel">
        <div class="diff-panel-head">对比数据</div>
        <el-input
          v-if="!isDiffMode"
          v-model="text2"
          type="textarea"
          placeholder="请输入第二组数据（右侧 / Modified）"
          class="hex-box"
        />
        <div
          v-else
          ref="rightPanel"
          class="hex-box display-box"
          @scroll="onPanelScroll(rightPanel)"
        >
          <DiffRows side="right" v-bind="rowsView" @toggle-fold="toggleFold" />
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, shallowRef, computed, nextTick, watch, onMounted, onActivated, onDeactivated, onBeforeUnmount } from 'vue'
import { ArrowUp, ArrowDown, Back } from '@element-plus/icons-vue'
import EmptyState from '@/components/ui/EmptyState.vue'
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
import DiffRows from '@/components/diff/DiffRows.vue'
import * as Native from '../desktop/api.js'
import { setAppStatus, clearLoadingIfStuck, STATUS_TYPE } from '@/composables/appStatus'
import { showNotification, toastWarning, reportOperationError } from '@/utils/notification'
import { formatError } from '@/utils/errorMessage'
import { pendingDiff } from '@/composables/useDiffNavigation'
import {
  useDiffSessions,
  applyDiffSide,
} from '@/composables/useDiffSessions'
import { buildCollapsedRows, collectDiffIndexes, maxColumns, visibleRange } from '@/utils/diffRows'

const {
  slotList,
  activeId,
  activeSlot,
  ready,
  canAdd,
  initDiffSessions,
  selectDiffSlot,
  addDiffSlot,
  removeDiffSlot,
  renameDiffSlot,
  touchActiveSlot,
} = useDiffSessions()

const tabNavRef = ref(null)
const editingKey = ref(null)
const editingLabel = ref('')

const text1 = computed({
  get: () => activeSlot.value?.text1 ?? '',
  set: (v) => {
    if (!activeSlot.value) return
    activeSlot.value.text1 = v
    touchActiveSlot()
  },
})

const text2 = computed({
  get: () => activeSlot.value?.text2 ?? '',
  set: (v) => {
    if (!activeSlot.value) return
    activeSlot.value.text2 = v
    touchActiveSlot()
  },
})

/** Rust DiffPlain 返回的对照行；数据量大且只整体替换，不做深层响应式 */
const diffRows = shallowRef([])

function swapInputs() {
  const left = text1.value
  text1.value = text2.value
  text2.value = left
}

const isDiffMode = ref(false)
const currentDiffIndex = ref(-1)
const focusDisplayIdx = ref(-1)
/** @type {import('vue').Ref<Set<number>>} */
const expandedFolds = ref(new Set())

/** 各比较组的视图状态（仅内存，不落盘） */
/** @type {Record<string, { isDiffMode: boolean, diffRows: object[] | null, expandedFolds: number[], currentDiffIndex: number }>} */
const viewBySlot = Object.create(null)

const leftPanel = ref(null)
const rightPanel = ref(null)

const rowProbe = ref(null)
const rowHeight = ref(23)
const viewportHeight = ref(0)
const scrollTop = ref(0)

/** 刚被同步滚动的一侧及其位置；位置一致的 scroll 事件是回声，应忽略 */
let synced = null
let focusTimer = 0
let diffGeneration = 0

const displayRows = computed(() => buildCollapsedRows(diffRows.value, expandedFolds.value))
const diffDisplayIndexes = computed(() => collectDiffIndexes(displayRows.value))
const columns = computed(() => maxColumns(diffRows.value))

const rowsView = computed(() => {
  const total = displayRows.value.length
  const { start, end } = visibleRange(total, scrollTop.value, viewportHeight.value, rowHeight.value)
  return {
    rows: displayRows.value.slice(start, end),
    start,
    total,
    rowHeight: rowHeight.value,
    columns: columns.value,
    digits: String(diffRows.value.length).length,
    focusIndex: focusDisplayIdx.value,
  }
})

// 行高随界面字号变化，由探针元素实测；页面隐藏时高度为 0，忽略
const resizeObserver = new ResizeObserver(() => {
  const height = Math.ceil(rowProbe.value?.getBoundingClientRect().height || 0)
  if (height) rowHeight.value = height
  if (leftPanel.value?.clientHeight) viewportHeight.value = leftPanel.value.clientHeight
})
watch([rowProbe, leftPanel], (elements, previous) => {
  previous.forEach((el) => el && resizeObserver.unobserve(el))
  elements.forEach((el) => el && resizeObserver.observe(el))
}, { flush: 'post' })

function clearViewState() {
  diffGeneration++
  clearTimeout(focusTimer)
  focusDisplayIdx.value = -1
  isDiffMode.value = false
  diffRows.value = []
  scrollTop.value = 0
  currentDiffIndex.value = -1
  expandedFolds.value = new Set()
}

function snapshotView(id) {
  if (!id) return
  viewBySlot[id] = {
    isDiffMode: isDiffMode.value,
    diffRows: diffRows.value,
    expandedFolds: [...expandedFolds.value],
    currentDiffIndex: currentDiffIndex.value,
  }
}

async function restoreView(id) {
  const saved = id ? viewBySlot[id] : null
  if (!saved || !saved.isDiffMode) {
    clearViewState()
    return
  }
  clearTimeout(focusTimer)
  focusDisplayIdx.value = -1
  if (saved.diffRows === null) {
    clearViewState()
    if (hidden || !activeSlot.value) return
    const generation = ++diffGeneration
    const left = text1.value, right = text2.value
    try {
      const rows = await Native.DiffPlain(left, right)
      if (generation !== diffGeneration || activeId.value !== id || saved !== viewBySlot[id]) return
      if (left !== text1.value || right !== text2.value) {
        forgetView(id)
        return
      }
      saved.diffRows = rows || []
    } catch (error) {
      if (generation !== diffGeneration) return
      exitDiffMode()
      reportOperationError('恢复比较结果', error)
      return
    }
  }
  diffRows.value = saved.diffRows
  expandedFolds.value = new Set(saved.expandedFolds || [])
  currentDiffIndex.value = saved.currentDiffIndex ?? -1
  isDiffMode.value = true
  await nextTick()
  if (activeId.value !== id) return
  if (
    currentDiffIndex.value >= 0 &&
    currentDiffIndex.value < diffDisplayIndexes.value.length
  ) {
    scrollPanelsToDisplay(diffDisplayIndexes.value[currentDiffIndex.value])
  } else {
    setPanelScroll(0)
  }
}

function forgetView(id) {
  if (id) delete viewBySlot[id]
}

function formatTime(ts) {
  if (!ts) return ''
  try {
    return new Date(ts).toLocaleString()
  } catch {
    return ''
  }
}

function toggleFold(id) {
  const next = new Set(expandedFolds.value)
  if (next.has(id)) next.delete(id)
  else next.add(id)
  expandedFolds.value = next
}

function onPanelScroll(source) {
  const target = source === leftPanel.value ? rightPanel.value : leftPanel.value
  if (!source || !target) return
  // 由另一侧同步过来的滚动会再触发一次事件，不能反向写回
  const isEcho = synced?.panel === source
    && synced.top === source.scrollTop && synced.left === source.scrollLeft
  synced = null
  if (isEcho) return
  scrollTop.value = source.scrollTop
  target.scrollTop = source.scrollTop
  target.scrollLeft = source.scrollLeft
  synced = { panel: target, top: target.scrollTop, left: target.scrollLeft }
}

function setPanelScroll(top) {
  const panels = [leftPanel.value, rightPanel.value].filter(Boolean)
  for (const panel of panels) panel.scrollTop = top
  if (panels.length) scrollTop.value = panels[0].scrollTop
}

function scrollPanelsToDisplay(displayIdx) {
  const left = leftPanel.value
  if (!left) return
  setPanelScroll(Math.max(0, displayIdx * rowHeight.value - left.clientHeight / 3))

  focusDisplayIdx.value = displayIdx
  clearTimeout(focusTimer)
  focusTimer = window.setTimeout(() => {
    if (focusDisplayIdx.value === displayIdx) focusDisplayIdx.value = -1
  }, 1500)
}

function gotoDiffAt(navIndex) {
  const list = diffDisplayIndexes.value
  if (!list.length) return
  const len = list.length
  const idx = ((navIndex % len) + len) % len
  currentDiffIndex.value = idx
  scrollPanelsToDisplay(list[idx])
}

function gotoPrevDiff() {
  gotoDiffAt(currentDiffIndex.value <= 0 ? diffDisplayIndexes.value.length - 1 : currentDiffIndex.value - 1)
}

function gotoNextDiff() {
  gotoDiffAt(currentDiffIndex.value >= diffDisplayIndexes.value.length - 1 ? 0 : currentDiffIndex.value + 1)
}

function exitDiffMode() {
  clearViewState()
  forgetView(activeId.value)
}

function startTabEdit(slot) {
  editingKey.value = slot.id
  editingLabel.value = slot.label
  nextTick(() => tabNavRef.value?.focusEdit())
}

function saveTabEdit(slot) {
  const newLabel = editingLabel.value.trim()
  if (!newLabel || newLabel === slot.label) {
    cancelTabEdit()
    return
  }
  if (renameDiffSlot(slot.id, newLabel)) {
    showNotification({ title: '成功', message: '比较组已重命名', type: 'success' })
  }
  cancelTabEdit()
}

function cancelTabEdit() {
  editingKey.value = null
  editingLabel.value = ''
}

function onSelectSlot(id) {
  if (editingKey.value) return
  if (id === activeId.value) return
  selectDiffSlot(id)
}

function onAddSlot() {
  const slot = addDiffSlot()
  if (!slot) {
    toastWarning(`最多 ${slotList.value.length} 组比较`)
    return
  }
}

function onRemoveSlot() {
  if (!activeId.value) return
  const removing = activeId.value
  forgetView(removing)
  removeDiffSlot(removing)
}

// The active group can also change while this kept-alive page is hidden,
// for example when an analysis scheme creates a comparison.
watch(activeId, (id, previous) => {
  diffGeneration++
  if (slotList.value.some(slot => slot.id === previous) && viewBySlot[previous]?.diffRows !== null) snapshotView(previous)
  restoreView(id)
}, { flush: 'sync' })

const loadError = ref('')
async function loadWorkspace() {
  loadError.value = ''
  try {
    await initDiffSessions()
  } catch (error) {
    loadError.value = formatError(error) + '。读取成功前，编辑和自动保存已暂停。'
  }
}

// Only consume the latest request while the editor is visible and ready.
// A read that completes after switching away must not change a saved group.
function applyPendingDiff() {
  const payload = pendingDiff.value
  if (!payload || hidden || !ready.value || !activeSlot.value) return
  exitDiffMode()
  applyDiffSide(payload.side, payload.text)
  pendingDiff.value = null
  setAppStatus({
    message: payload.side === 'right' ? 'Diff Right updated' : 'Diff Left updated',
    type: STATUS_TYPE.SUCCESS,
  })
}

// 保留输入、折叠位置和导航索引。长时间离开工作台时仅释放可重新计算的结果。
let hidden = false
let disposed = false
let releaseTimer
watch([ready, pendingDiff], applyPendingDiff, { immediate: true })
function leaveWorkspace() {
  // 离开尚未加载的页面时取消本次填入，避免下次打开时覆盖新建的分析比较。
  if (!hidden && !ready.value) pendingDiff.value = null
  hidden = true
  clearTimeout(releaseTimer)
}
onDeactivated(() => {
  leaveWorkspace()
  // KeepAlive also fires deactivated after beforeUnmount on final close.
  if (disposed || !ready.value) return
  releaseTimer = setTimeout(() => {
    if (!hidden) return
    if (isDiffMode.value) snapshotView(activeId.value)
    for (const [id, saved] of Object.entries(viewBySlot)) {
      if (!saved.isDiffMode || !saved.diffRows) continue
      const slot = slotList.value.find(item => item.id === id)
      if (saved.diffRows.length < 2000 && (slot?.text1?.length || 0) + (slot?.text2?.length || 0) < 1024 * 1024) continue
      saved.diffRows = null
      if (id === activeId.value) {
        diffGeneration++
        diffRows.value = []
      }
    }
  }, 120000)
})
onActivated(() => {
  hidden = false
  clearTimeout(releaseTimer)
  if (!pendingDiff.value && viewBySlot[activeId.value]?.diffRows === null) void restoreView(activeId.value)
  // keep-alive 移出 DOM 时浏览器会清掉滚动位置，回来后需还原，否则视口与渲染窗口错位
  setPanelScroll(scrollTop.value)
  applyPendingDiff()
})
onMounted(loadWorkspace)
onBeforeUnmount(() => {
  disposed = true
  leaveWorkspace()
  diffGeneration++
  clearTimeout(focusTimer)
  resizeObserver.disconnect()
})

const runDiff = async () => {
  if (!text1.value && !text2.value) {
    setAppStatus({ message: '请输入待比较的数据', type: STATUS_TYPE.WARNING })
    return
  }

  setAppStatus({ message: '比较中…', type: STATUS_TYPE.LOADING })

  const generation = ++diffGeneration
  const slotId = activeId.value
  const left = text1.value, right = text2.value
  try {
    const rows = await Native.DiffPlain(left, right)
    if (generation !== diffGeneration || slotId !== activeId.value) return

    if (left !== text1.value || right !== text2.value) {
      setAppStatus({ message: '输入已变化，请重新比较', type: STATUS_TYPE.WARNING })
      return
    }
    diffRows.value = rows || []
    expandedFolds.value = new Set()
    currentDiffIndex.value = -1
    focusDisplayIdx.value = -1
    isDiffMode.value = true
    await nextTick()
    if (generation !== diffGeneration || slotId !== activeId.value) return

    if (diffDisplayIndexes.value.length > 0) {
      gotoDiffAt(0)
      setAppStatus({
        message: `比较完成 · ${diffDisplayIndexes.value.length} 处差异行`,
        type: STATUS_TYPE.WARNING,
      })
    } else {
      setAppStatus({
        message: '比较完成 · 数据完全相同',
        type: STATUS_TYPE.SUCCESS,
      })
    }
  } catch (err) {
    if (generation !== diffGeneration || slotId !== activeId.value) return
    console.error('比较失败:', err)
    reportOperationError('比较', err)
  } finally {
    if (generation === diffGeneration) clearLoadingIfStuck('比较未完成', STATUS_TYPE.ERROR)
  }
}
</script>

<style scoped>
.diff-page {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  box-sizing: border-box;
  gap: 8px;
}

.diff-page :deep(.ui-empty-hint) {
  overflow-wrap: anywhere;
}

.diff-action-btn {
  padding: 3px 10px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--btn-bg);
  color: var(--editor-text-color);
  font-size: 12px;
  font-family: var(--font-mono);
  cursor: pointer;
}

.diff-action-btn:hover:not(:disabled) {
  background: var(--btn-hover);
  border-color: var(--primary-muted-border);
}

.diff-action-btn:disabled {
  background: var(--btn-disabled-bg);
  border-color: var(--btn-disabled-border);
  color: var(--btn-disabled-text);
  cursor: not-allowed;
  opacity: 1;
}

.diff-action-btn.danger:hover:not(:disabled) {
  border-color: var(--status-error-border, #c45);
  color: var(--status-error-fg, #e66);
}

.toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 15px;
  padding: 0 16px;
}

.toolbar-left,
.toolbar-right {
  display: inline-flex;
  align-items: center;
  gap: 12px;
}

.diff-nav {
  display: inline-flex;
  align-items: center;
  gap: 10px;
}

.diff-icon-btn {
  width: 28px !important;
  height: 28px !important;
  min-height: 28px !important;
  padding: 0 !important;
  font-size: 14px;
}

.diff-info {
  font-size: 14px;
  color: var(--primary-color);
  font-weight: bold;
  min-width: 5.5em;
  text-align: center;
  user-select: none;
}
.diff-info.success {
  color: var(--primary-hover);
}

.diff-container {
  display: flex;
  flex: 1;
  gap: 10px;
  min-height: 0;
  box-sizing: border-box;
}

.diff-panel {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

.diff-panel-head {
  flex-shrink: 0;
  padding: 4px 10px;
  font-size: 12px;
  font-weight: 600;
  color: var(--secondary-text);
  background: color-mix(in srgb, var(--input-bg) 80%, var(--border-color));
  border: 1px solid var(--border-color);
  border-bottom: none;
  border-radius: 4px 4px 0 0;
}

.hex-box {
  flex: 1;
  min-height: 0;
  margin-bottom: 0;
  display: flex;
  flex-direction: column;
}

.hex-box :deep(.el-textarea) {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

.hex-box :deep(.el-textarea__inner) {
  flex: 1;
  min-height: 0;
  height: 100% !important;
  overflow: auto;
  white-space: pre;
  word-break: normal;
  background-color: var(--input-bg);
  color: var(--editor-text-color);
  font-size: var(--ui-base-font-size);
  line-height: 1.6;
  font-family: 'Fira Code Retina', 'JetBrains Mono', 'Cascadia Code', 'Consolas', 'Monaco', 'Inconsolata',
    'Source Code Pro', 'Courier New', 'Droid Sans Mono', system-ui;
  -webkit-font-smoothing: antialiased;
  text-rendering: optimizeLegibility;
  border: 1px solid var(--border-color);
  resize: none;
}

.display-box {
  position: relative;
  flex: 1;
  min-height: 0;
  overflow: auto;
  /* 虚拟列表自行控制位置，浏览器滚动锚定会造成跳动 */
  overflow-anchor: none;
  padding: 0;
  background-color: var(--input-bg);
  border: 1px solid var(--border-color);
  border-radius: 0 0 4px 4px;
  color: var(--editor-text-color);
  font-size: var(--ui-base-font-size);
  line-height: 1.6;
  font-family: 'Fira Code Retina', 'JetBrains Mono', 'Cascadia Code', 'Consolas', 'Monaco', 'Inconsolata',
    'Source Code Pro', 'Courier New', 'Droid Sans Mono', system-ui;
  -webkit-font-smoothing: antialiased;
  text-rendering: optimizeLegibility;
  white-space: pre;
}

.diff-row-probe {
  position: absolute;
  width: 0;
  height: 1.6em;
  font-size: var(--ui-base-font-size);
  visibility: hidden;
}

.diff-panel:not(:has(.diff-panel-head)) .display-box,
.diff-page:not(:has(.diff-panel-head)) .display-box {
  border-radius: 4px;
}
</style>
