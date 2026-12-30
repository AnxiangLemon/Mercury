<template>
  <div class="input-container" @keydown.capture="onFindKeydownCapture">
    <div v-if="readError" role="alert">{{ readError }} <el-button size="small" @click="loadTab">重试读取</el-button></div>
    <div v-if="findVisible" class="find-bar">
      <span class="find-label">查找 · Enter / F3 下一处</span>
      <input
        ref="findInputRef"
        v-model="findQuery"
        type="text"
        class="find-input themed-textarea"
        placeholder="输入要查找的内容"
        spellcheck="false"
        @keydown.f3.prevent="onFindF3"
        @keydown.esc.prevent="closeFind"
        @blur="onFindInputBlur"
      />
      <label class="find-case" title="勾选后区分大小写">
        <input v-model="findCaseSensitive" type="checkbox" />
        <span>区分大小写</span>
      </label>
      <button
        type="button"
        class="find-btn"
        title="下一个 (Enter / F3)"
        @mousedown.prevent
        @click="findNext"
      >
        ↓
      </button>
      <button
        type="button"
        class="find-btn"
        title="上一个 (Shift+Enter / Shift+F3)"
        @mousedown.prevent
        @click="findPrev"
      >
        ↑
      </button>
      <button
        type="button"
        class="find-btn find-close"
        title="关闭 (Esc)"
        @mousedown.prevent
        @click="closeFind"
      >
        ×
      </button>
    </div>

    <HexGrid v-if="gridText != null" :text="gridText" @close="closeGrid" />
    <textarea
      v-show="gridText == null"
      ref="textareaRef"
      :disabled="!loaded"
      class="full-textarea themed-textarea"
      placeholder=""
      spellcheck="false"
      @mouseup="onMouseUp"
      @select="onSelect"
      @keyup="updateSelectionHint"
      @contextmenu.prevent="onContextMenu"
      @beforeinput="onBeforeInput"
      @input="onUserInput"
      @blur="handleBlur"
      @keydown="onKeydown"
      @keydown.f3.prevent="onFindF3"
    ></textarea>

    <ContextMenu ref="contextMenu" :menuItems="contextMenuItems" @select="handleMenuSelect" />
    <HexInspectDialog
      v-model="inspectVisible"
      :title="inspectTitle"
      :subtitle="inspectSubtitle"
      :rows="inspectRows"
    />
  </div>
</template>

<script setup>
import { ref, onMounted, onUnmounted, nextTick, computed } from 'vue'
import ContextMenu from '../ContextMenu.vue'
import HexGrid from './HexGrid.vue'
import { openProtoEditor } from '@/composables/useProtoEditor'
import HexInspectDialog from './HexInspectDialog.vue'
import { triggerMenuEvent } from '@/services/menuHandler'
import { buildDataContextMenu, getDataMenuItem } from '@/services/dataMenuRegistry'
import { localExtensions } from '@/services/localExtensions'
import {
  setAppStatus,
  clearLoadingIfStuck,
  setSelectionHint,
  clearSelectionHint,
  STATUS_TYPE,
} from '@/composables/appStatus'
import { reportOperationError } from '@/utils/notification'
import { useTextUndo } from '@/composables/useTextUndo'
import { useDebouncedSave } from '@/composables/useDebouncedSave'
import { findTextMatch } from '@/composables/useHexFind'
import { registerDurableFlush } from '@/utils/durableFlush'
import { selectTextareaRange } from '@/utils/textareaCaret'
import * as Native from '../../desktop/api.js'

const textareaRef = ref(null)
const findInputRef = ref(null)
const loaded = ref(false)
const readError = ref('')
const inputValue = ref('')
const contextMenu = ref(null)
const selectionSnapshot = ref(null)
const contextMenuItems = computed(() =>
  buildDataContextMenu(localExtensions.value, !!selectionSnapshot.value?.text?.trim())
)
const findVisible = ref(false)
const findQuery = ref('')
const findCaseSensitive = ref(false)
const lastFindStart = ref(0)
const lastFindEnd = ref(0)
const inspectVisible = ref(false)
const inspectTitle = ref('')
const inspectSubtitle = ref('')
const inspectRows = ref([])

const emits = defineEmits(['updateTreeData', 'dirty-change'])
const lastSaved = ref('')
const { pushState, undo, redo, canUndo, canRedo } = useTextUndo()

const props = defineProps({
  fileName: {
    type: String,
    required: true,
  },
  tabKey: {
    type: String,
    required: true,
  },
  tabLabel: {
    type: String,
    required: true,
  },
})

const getTextarea = () => textareaRef.value

const readSelection = () => {
  const ta = getTextarea()
  if (!ta) return { start: 0, end: 0, text: '' }
  const start = Math.min(ta.selectionStart, ta.selectionEnd)
  const end = Math.max(ta.selectionStart, ta.selectionEnd)
  return { start, end, text: ta.value.substring(start, end) }
}

/** 选区起点在全文中的 hex 字节偏移（忽略空白/非 hex） */
const hexByteOffsetAt = (fullText, charIndex) => {
  const before = fullText.slice(0, charIndex).replace(/[^0-9a-fA-F]/gi, '')
  return Math.floor(before.length / 2)
}

/** 选区统计：字符数 + 字节数 + offset → 状态栏右侧 */
const updateSelectionHint = () => {
  const ta = getTextarea()
  if (!ta || document.activeElement !== ta) {
    return
  }
  const { start, text } = readSelection()
  if (!text) {
    clearSelectionHint()
    return
  }
  const charCount = text.length
  const offset = hexByteOffsetAt(ta.value, start)
  const offsetPart = ` · offset=0x${offset.toString(16).toUpperCase()}`
  const cleaned = text.replace(/\s+/g, '')
  if (!cleaned) {
    setSelectionHint(`已选择：${charCount} 个字符${offsetPart}`)
    return
  }
  if (!/^[0-9a-fA-F]+$/.test(cleaned)) {
    setSelectionHint(`已选择：${charCount} 个字符${offsetPart}`)
    return
  }
  if (cleaned.length % 2 !== 0) {
    setSelectionHint(`已选择：${charCount} 个字符 · Hex 奇数位${offsetPart}`)
    return
  }
  setSelectionHint(`已选择：${charCount} 个字符 / ${cleaned.length / 2} 字节${offsetPart}`)
}

const getCurrentValue = () => getTextarea()?.value ?? inputValue.value

function getAnalysisSnapshot() {
  const selection = readSelection()
  return {
    text: selection.text || getCurrentValue(),
    label: `Data · ${props.tabLabel} · ${selection.text ? `选区 ${selection.start}–${selection.end}` : '全文'}`,
  }
}

/** 非 null 时用 Hex 网格查看该内容 */
const gridText = ref(null)
function toggleGrid() {
  gridText.value = gridText.value == null ? getCurrentValue() : null
}
async function closeGrid(range) {
  gridText.value = null
  await nextTick()
  if (range) selectTextareaRange(getTextarea(), range[0], range[1])
}

defineExpose({ getAnalysisSnapshot, toggleGrid })

const { scheduleSave, flushSave } = useDebouncedSave(async () => {
  if (!loaded.value) return
  const value = getCurrentValue()
  if (value === lastSaved.value) {
    emits('dirty-change', false)
    return
  }
  await Native.SaveText(props.fileName, value)
  lastSaved.value = value
  emits('dirty-change', getCurrentValue() !== value)
}, { onError: e => reportOperationError('保存 Data', e) })

const unregisterDurableFlush = registerDurableFlush(() => flushSave())

const touchDirtyAndSave = () => {
  const value = getCurrentValue()
  emits('dirty-change', value !== lastSaved.value)
  scheduleSave()
}

const applyToTextarea = (value, selStart, selEnd) => {
  const ta = getTextarea()
  if (!ta) return
  ta.value = value
  inputValue.value = value
  touchDirtyAndSave()
  requestAnimationFrame(() => {
    selectTextareaRange(ta, selStart, selEnd)
  })
}

const captureCurrentState = () => {
  const ta = getTextarea()
  if (!ta) return { value: inputValue.value, selectionStart: 0, selectionEnd: 0 }
  return {
    value: ta.value,
    selectionStart: ta.selectionStart,
    selectionEnd: ta.selectionEnd,
  }
}

const replaceRange = (start, end, insertText, recordUndo = true) => {
  const ta = getTextarea()
  if (!ta) return { start: 0, end: 0 }

  if (recordUndo) {
    const cur = captureCurrentState()
    pushState(cur.value, cur.selectionStart, cur.selectionEnd)
  }

  const newValue = ta.value.slice(0, start) + insertText + ta.value.slice(end)
  const selEnd = start + insertText.length
  applyToTextarea(newValue, start, selEnd)
  return { start, end: selEnd }
}

const openFind = () => {
  findVisible.value = true
  const snap = readSelection()
  if (snap.text) {
    findQuery.value = snap.text.slice(0, 200)
  }
  nextTick(() => {
    findInputRef.value?.focus?.()
    findInputRef.value?.select?.()
  })
}

const closeFind = () => {
  findVisible.value = false
  getTextarea()?.focus()
}

const restoreFindSelection = () => {
  if (!findVisible.value) return
  const ta = getTextarea()
  if (!ta || lastFindEnd.value <= lastFindStart.value) return
  nextTick(() => {
    selectTextareaRange(ta, lastFindStart.value, lastFindEnd.value)
  })
}

const onFindInputBlur = (event) => {
  const ta = getTextarea()
  const next = event.relatedTarget
  if (next === ta) return
  // Clicking find controls: let findNext/Prev own selection + scroll.
  if (next?.closest?.('.find-bar')) return
  restoreFindSelection()
}

const selectMatch = (match) => {
  if (!match) {
    setAppStatus({ message: '未找到匹配', type: STATUS_TYPE.WARNING })
    return false
  }
  const ta = getTextarea()
  if (!ta) return false
  lastFindStart.value = match.start
  lastFindEnd.value = match.end
  // Defer focus/scroll — sync focus during find-input keydown is often reverted.
  selectTextareaRange(ta, match.start, match.end)
  setAppStatus({ message: '已定位匹配', type: STATUS_TYPE.INFO })
  setTimeout(updateSelectionHint, 0)
  return true
}

const isEnterKey = (event) =>
  event.key === 'Enter' || event.code === 'NumpadEnter' || event.code === 'Enter'

/** 捕获阶段拦截 Enter，避免编辑器用换行替换整段选中 hex */
const onFindKeydownCapture = (event) => {
  if (!findVisible.value || !isEnterKey(event)) return
  if (event.ctrlKey || event.metaKey || event.altKey) return

  event.preventDefault()
  event.stopPropagation()

  if (event.shiftKey) findPrev()
  else findNext()
}

const onFindF3 = (event) => {
  if (!findVisible.value) return
  event.preventDefault()
  if (event.shiftKey) findPrev()
  else findNext()
}

const findNext = () => {
  if (!String(findQuery.value ?? '').length) {
    setAppStatus({ message: '请输入查找内容', type: STATUS_TYPE.WARNING })
    return
  }
  const ta = getTextarea()
  if (!ta) return
  const from = lastFindEnd.value > 0 ? lastFindEnd.value : ta.selectionEnd
  const match = findTextMatch(ta.value, findQuery.value, from, 1, findCaseSensitive.value)
  selectMatch(match)
}

const findPrev = () => {
  if (!String(findQuery.value ?? '').length) {
    setAppStatus({ message: '请输入查找内容', type: STATUS_TYPE.WARNING })
    return
  }
  const ta = getTextarea()
  if (!ta) return
  const from = lastFindStart.value > 0 ? lastFindStart.value : ta.selectionStart
  const match = findTextMatch(ta.value, findQuery.value, from, -1, findCaseSensitive.value)
  selectMatch(match)
}

const onBeforeInput = (event) => {
  if (event?.isComposing) return
  const cur = captureCurrentState()
  pushState(cur.value, cur.selectionStart, cur.selectionEnd)
}

const onUserInput = () => {
  const ta = getTextarea()
  if (ta) {
    inputValue.value = ta.value
    touchDirtyAndSave()
  }
  updateSelectionHint()
}

const onMouseUp = (event) => {
  if (event.button === 2) {
    selectionSnapshot.value = readSelection()
  }
  updateSelectionHint()
}

const onSelect = () => {
  updateSelectionHint()
}

const onContextMenu = (event) => {
  if (!loaded.value) return
  selectionSnapshot.value = readSelection()
  updateSelectionHint()
  // 等 computed 菜单（含 disabled）刷新后再打开
  nextTick(() => contextMenu.value?.open(event))
}

const onKeydown = (event) => {
  if (findVisible.value && isEnterKey(event)) {
    return
  }

  const isCtrl = event.ctrlKey || event.metaKey
  if (isCtrl && (event.key === 'f' || event.key === 'F')) {
    event.preventDefault()
    if (findVisible.value) closeFind()
    else openFind()
    return
  }

  if (
    event.key === 'Tab' &&
    !event.shiftKey &&
    !isCtrl &&
    !event.altKey &&
    !event.isComposing
  ) {
    event.preventDefault()
    const ta = getTextarea()
    if (ta) {
      const start = ta.selectionStart ?? 0
      const end = ta.selectionEnd ?? start
      replaceRange(start, end, '\t', true)
    }
    return
  }

  requestAnimationFrame(updateSelectionHint)

  if (!isCtrl) return

  if (event.key === 'z' || event.key === 'Z') {
    if (event.shiftKey) {
      if (canRedo()) {
        event.preventDefault()
        doRedo()
      }
      return
    }
    if (canUndo()) {
      event.preventDefault()
      doUndo()
    }
    return
  }
  if (event.key === 'y' || event.key === 'Y') {
    if (canRedo()) {
      event.preventDefault()
      doRedo()
    }
  }
}

const doUndo = () => {
  if (!canUndo()) return
  const cur = captureCurrentState()
  const prev = undo(cur)
  if (prev) applyToTextarea(prev.value, prev.selectionStart, prev.selectionEnd)
}

const doRedo = () => {
  if (!canRedo()) return
  const cur = captureCurrentState()
  const next = redo(cur)
  if (next) applyToTextarea(next.value, next.selectionStart, next.selectionEnd)
}

async function loadTab() {
  readError.value = ''
  try {
    const text = await Native.ReadText(props.fileName)
    inputValue.value = text
    lastSaved.value = text
    emits('dirty-change', false)
    await nextTick()
    const ta = getTextarea()
    if (ta) ta.value = text
    loaded.value = true
  } catch (error) {
    readError.value = '读取失败，原文件已保留。' + String(error)
  }
}

onMounted(loadTab)

onUnmounted(() => {
  unregisterDurableFlush()
  clearSelectionHint()
  flushSave().catch((error) => console.error('保存失败:', error))
})

const handleBlur = () => {
  flushSave().catch((error) => console.error('保存失败:', error))
  clearSelectionHint()
}

const openInspectDialog = (payload) => {
  inspectTitle.value = payload?.title || '查看'
  inspectSubtitle.value = payload?.subtitle || ''
  inspectRows.value = Array.isArray(payload?.rows) ? payload.rows : []
  inspectVisible.value = true
}

const handleMenuSelect = async (action) => {
  const menuItem = getDataMenuItem(action, localExtensions.value)
  if (!menuItem) return
  const snap = selectionSnapshot.value ?? readSelection()

  if (menuItem?.result === 'clear') {
    if (!inputValue.value && !getTextarea()?.value) {
      setAppStatus({ message: '内容已为空', type: STATUS_TYPE.INFO })
      return
    }
    replaceRange(0, getTextarea()?.value?.length ?? inputValue.value.length, '', true)
    setAppStatus({ message: menuItem.successMessage || '内容已清空', type: STATUS_TYPE.SUCCESS })
    clearSelectionHint()
    return
  }

  if (menuItem?.requireSelection !== false && !snap.text) {
    setAppStatus({ message: '请先选中要处理的文本', type: STATUS_TYPE.WARNING })
    return
  }

  const inputData = snap.text
  if (menuItem.result === 'proto') {
    const original = getTextarea()?.value
    openProtoEditor({
      hex: snap.text,
      onApply: (hex) => {
        if (getTextarea()?.value !== original) {
          setAppStatus({ message: '原文已修改，未写回', type: STATUS_TYPE.WARNING })
          return false
        }
        replaceRange(snap.start, snap.end, hex, true)
        return true
      },
    })
    return
  }

  const actionLabel = menuItem.label
  const sourceText = menuItem.extensionID ? getTextarea()?.value : undefined
  setAppStatus({
    message: actionLabel ? `${actionLabel} 处理中…` : '处理中…',
    type: STATUS_TYPE.LOADING,
  })

  try {
    const result = await triggerMenuEvent(menuItem, inputData)
    if (menuItem.extensionID && getTextarea()?.value !== sourceText) {
      setAppStatus({ message: '内容已修改，扩展结果未写入', type: STATUS_TYPE.WARNING })
      return
    }

    if (menuItem?.result === 'tree') {
      const nodes = result?.nodes ?? result
      if (nodes) {
        emits('updateTreeData', {
          nodes,
          text: result?.text || '',
          hex: snap.text,
          source: { tabKey: props.tabKey, tabLabel: props.tabLabel },
        })
        if (result?.duration != null) {
          setAppStatus({
            message: `解析成功 · 耗时 ${result.duration}ms`,
            type: STATUS_TYPE.SUCCESS,
          })
        }
      } else {
        setAppStatus({ message: 'Protobuf 解析无结果', type: STATUS_TYPE.WARNING })
      }
      return
    }

    if (menuItem?.result === 'inspect') {
      if (result?.rows?.length) {
        openInspectDialog(result)
        setAppStatus({
          message: `${actionLabel || '查看'}完成 · ${result.rows.length} 项`,
          type: STATUS_TYPE.SUCCESS,
        })
      } else {
        setAppStatus({ message: '无解释结果', type: STATUS_TYPE.WARNING })
      }
      return
    }

    if (menuItem?.result === 'decompress') {
      if (result?.hex) {
        replaceRange(snap.start, snap.end, String(result.hex), true)
        setAppStatus({
          message: result.summary || menuItem.successMessage || '解压完成',
          type: STATUS_TYPE.SUCCESS,
        })
        updateSelectionHint()
      } else {
        setAppStatus({ message: '解压无有效结果', type: STATUS_TYPE.WARNING })
      }
      return
    }

    if (result !== undefined && result !== null && result !== '') {
      replaceRange(snap.start, snap.end, String(result), true)
      setAppStatus({
        message: menuItem?.successMessage || `${actionLabel || '操作'} 完成`,
        type: STATUS_TYPE.SUCCESS,
      })
      updateSelectionHint()
    } else {
      setAppStatus({
        message: actionLabel ? `${actionLabel} 无有效结果` : '操作无有效结果',
        type: STATUS_TYPE.WARNING,
      })
    }
  } catch (error) {
    console.error('handleMenu Error:', error)
    reportOperationError(actionLabel || '操作', error)
  } finally {
    clearLoadingIfStuck(
      actionLabel ? `${actionLabel} 未完成` : '操作未完成',
      STATUS_TYPE.WARNING
    )
  }
}
</script>

<style scoped>
.input-container {
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  padding: 10px;
  position: relative;
  box-sizing: border-box;
}

.find-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-bottom: 8px;
  padding: 6px 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
  flex-shrink: 0;
}

.find-label {
  font-size: 13px;
  color: var(--secondary-text);
  white-space: nowrap;
}

.find-case {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
  font-size: 12px;
  color: var(--secondary-text);
  white-space: nowrap;
  cursor: pointer;
  user-select: none;
}

.find-case input {
  margin: 0;
  cursor: pointer;
}

.find-input {
  flex: 1;
  min-width: 0;
  padding: 4px 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--bg-color);
  color: var(--editor-text-color);
  font-size: 14px;
  font-family: inherit;
  outline: none;
}

.find-input:focus {
  border-color: var(--border-color);
  outline: none;
}

.find-input::selection {
  background: var(--selection-bg);
  color: var(--selection-fg);
}

.find-input::-moz-selection {
  background: var(--selection-bg);
  color: var(--selection-fg);
}

.find-btn {
  padding: 2px 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--btn-bg);
  color: var(--editor-text-color);
  font-size: 14px;
  cursor: pointer;
  line-height: 1.4;
}

.find-btn:hover {
  background: var(--btn-hover);
  border-color: var(--primary-muted-border);
}

.find-close {
  font-size: 16px;
  padding: 2px 10px;
}

.full-textarea {
  flex: 1;
  width: 100%;
  min-height: 0;
  resize: none;
  padding: 8px 12px;
  box-sizing: border-box;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
  color: var(--editor-text-color);
  font-size: var(--ui-base-font-size);
  line-height: 1.6;
  font-family: 'Fira Code Retina', 'JetBrains Mono', 'Cascadia Code', 'Consolas', 'Monaco', 'Inconsolata',
    'Source Code Pro', 'Courier New', 'Droid Sans Mono', system-ui;
  -webkit-font-smoothing: antialiased;
  text-rendering: optimizeLegibility;
  outline: none;
  box-shadow: none;
  /* Explicit wrap so find scroll mirror matches visible layout (long hex lines). */
  white-space: pre-wrap;
  word-break: break-word;
  overflow-wrap: anywhere;
}

.full-textarea:focus {
  border-color: var(--border-color);
  outline: none;
  box-shadow: none;
}

.full-textarea::placeholder {
  color: var(--secondary-text);
  opacity: 0.75;
}
</style>
