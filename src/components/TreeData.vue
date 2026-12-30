<template>
  <div class="tree-page" @keydown="onTreeKeydown">
    <ModuleSubNav
      v-if="slotList.length"
      :model-value="activeId"
      :items="slotList"
      key-field="id"
      label-field="sourceTabLabel"
      variant="pills"
      wrap
      :get-title="(slot) => `${slot.sourceTabLabel} · ${formatTime(slot.updatedAt)}`"
      aria-label="Protobuf 缓存"
      @update:model-value="selectPbSlot"
    />

    <div v-if="activeId" class="pb-toolbar">
      <div v-if="pbSource.tabKey" class="pb-source-bar">
        <span class="pb-source-text">Data:</span>
        <button type="button" class="pb-source-link" @click="goToSource">
          {{ pbSource.tabLabel }}
        </button>
      </div>
      <div class="pb-actions">
        <button type="button" class="pb-action-btn" :disabled="!state.slots[activeId]?.hex" title="编辑字段并重新编码" @click="editTree">
          Edit
        </button>
        <button type="button" class="pb-action-btn" title="复制整树文本" @click="copyWholeTree">
          Copy
        </button>
        <button type="button" class="pb-action-btn" title="整树 → Diff 左" @click="sendTreeToDiff('left')">
          Diff ←
        </button>
        <button type="button" class="pb-action-btn" title="整树 → Diff 右" @click="sendTreeToDiff('right')">
          Diff →
        </button>
        <button
          type="button"
          class="pb-action-btn danger"
          title="删除当前解析缓存"
          :disabled="!activeId"
          @click="onRemoveSlot"
        >
          Del
        </button>
      </div>
    </div>

    <div class="tree-header">
      <el-input
        v-model="query"
        placeholder="过滤节点…"
        clearable
        :disabled="!activeNodes.length"
        @input="onQueryChanged"
      />
    </div>

    <div v-if="state.loadError" class="pb-load-error" role="alert">
      <span>{{ state.loadError }}</span>
      <el-button size="small" @click="loadCache">重新读取</el-button>
    </div>
    <EmptyState
      v-else-if="!activeNodes.length"
      title="暂无 Protobuf 解析结果"
      hint="在 Data 中选中 Hex 并执行 UnPB，结果会缓存到这里。点击 Copy 可复制整棵树。"
      icon="PB"
      size="page"
    />

    <div v-else class="tree-body selectable" tabindex="0" ref="treeBodyRef">
      <el-tree-v2
        :key="treeKey"
        ref="treeRef"
        :data="activeNodes"
        :props="treeProps"
        :default-expanded-keys="defaultExpandedKeys"
        :height="treeHeight"
        :item-size="treeItemSize"
        :filter-method="filterMethod"
        highlight-current
        @current-change="onCurrentChange"
        @node-contextmenu="onNodeContextMenu"
      />
    </div>

    <ContextMenu ref="contextMenuRef" :menu-items="contextMenuItems" @select="onMenuSelect" />
  </div>
</template>

<script setup>
import {
  ref,
  onMounted,
  onBeforeUnmount,
  onActivated,
  watch,
  nextTick,
  computed,
} from 'vue'
import { COMPONENTS } from '@/constants'
import { pbSource } from '@/composables/pbSource'
import { requestDataTab } from '@/composables/useDataNavigation'
import { requestDiffSide } from '@/composables/useDiffNavigation'
import {
  usePbTrees,
  formatNodesPlain,
} from '@/composables/usePbTrees'
import ContextMenu from './ContextMenu.vue'
import { openProtoEditor } from '@/composables/useProtoEditor'
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
import EmptyState from '@/components/ui/EmptyState.vue'
import { copyText } from '@/utils/cryptUtils'
import { toastSuccess, toastWarning } from '@/utils/notification'
import { setAppStatus, STATUS_TYPE } from '@/composables/appStatus'

const emit = defineEmits(['navigate'])

const {
  state,
  slotList,
  activeNodes,
  activeText,
  activeId,
  selectPbSlot,
  removePbSlot,
  initPbTrees,
} = usePbTrees()

const treeKey = ref(0)
const treeProps = ref({
  value: 'id',
  children: 'children',
  label: 'label',
})

const query = ref('')
const treeRef = ref(null)
const treeBodyRef = ref(null)
const contextMenuRef = ref(null)
const currentNode = ref(null)
const contextNode = ref(null)
const defaultExpandedKeys = ref([])
const treeHeight = ref(500)
const treeItemSize = ref(32)

const contextMenuItems = computed(() => [
  { label: 'Copy Node', action: 'copy-label', shortcut: 'Ctrl+C' },
  { label: 'Copy Subtree', action: 'copy-subtree' },
  { divider: true },
  { label: 'Diff ←', action: 'diff-left' },
  { label: 'Diff →', action: 'diff-right' },
])

function formatTime(ts) {
  if (!ts) return ''
  try {
    return new Date(ts).toLocaleString()
  } catch {
    return ''
  }
}

const getAllNodeIds = (nodes) => {
  const ids = []
  const traverse = (data) => {
    data.forEach((node) => {
      ids.push(node.id)
      if (Array.isArray(node.children)) traverse(node.children)
    })
  }
  traverse(nodes || [])
  return ids
}

let resizeObserver = null

const updateHeight = () => {
  const el = treeBodyRef.value
  if (!el) return
  // 虚拟列表按行高计算偏移；与全局控件行高保持一致，避免末行被裁切。
  treeItemSize.value = parseFloat(getComputedStyle(el).getPropertyValue('--ui-control-height')) || 32
  // el-tree-v2 虚拟列表必须用精确像素高度，取容器实际可视高度
  const h = Math.floor(el.getBoundingClientRect().height)
  if (h > 0 && h !== treeHeight.value) {
    treeHeight.value = h
  }
}

const unbindResizeObserver = () => {
  if (resizeObserver) {
    resizeObserver.disconnect()
    resizeObserver = null
  }
}

const bindResizeObserver = () => {
  unbindResizeObserver()
  const el = treeBodyRef.value
  if (!el || typeof ResizeObserver === 'undefined') return
  resizeObserver = new ResizeObserver(() => {
    updateHeight()
  })
  resizeObserver.observe(el)
  updateHeight()
}

watch(
  activeNodes,
  async (newData) => {
    if (newData && newData.length > 0) {
      const ids = getAllNodeIds(newData)
      defaultExpandedKeys.value = ids
      treeKey.value++
      currentNode.value = null
      await nextTick()
      bindResizeObserver()
      // 布局稳定后再量一次，避免 keep-alive / flex 首帧高度为 0
      requestAnimationFrame(() => {
        updateHeight()
        requestAnimationFrame(updateHeight)
      })
      if (treeRef.value) {
        treeRef.value.setExpandedKeys(ids)
        treeRef.value.filter('')
        query.value = ''
      }
    } else {
      defaultExpandedKeys.value = []
      treeKey.value++
      unbindResizeObserver()
    }
  },
  { immediate: true }
)

async function loadCache() {
  try { await initPbTrees() } catch { return }
  await nextTick()
  bindResizeObserver()
}

onMounted(() => {
  void loadCache()
  window.addEventListener('resize', updateHeight)
})

onActivated(async () => {
  await nextTick()
  bindResizeObserver()
  requestAnimationFrame(updateHeight)
})

onBeforeUnmount(() => {
  window.removeEventListener('resize', updateHeight)
  unbindResizeObserver()
})

const onQueryChanged = (queryValue) => {
  treeRef.value?.filter(queryValue)
}

const filterMethod = (queryValue, node) => {
  if (!queryValue) return true
  return node.label.toLowerCase().includes(queryValue.toLowerCase())
}

function goToSource() {
  if (!pbSource.tabKey) return
  requestDataTab(pbSource.tabKey)
  emit('navigate', COMPONENTS.DATA)
}

function onCurrentChange(data) {
  currentNode.value = data || null
}

function onNodeContextMenu(event, data) {
  contextNode.value = data || null
  if (data?.id != null) {
    treeRef.value?.setCurrentKey?.(data.id)
    currentNode.value = data
  }
  contextMenuRef.value?.open(event)
}

function formatSubtree(node, indent = 0) {
  if (!node) return ''
  const pad = '  '.repeat(indent)
  const lines = [`${pad}${node.label ?? ''}`]
  if (Array.isArray(node.children)) {
    for (const child of node.children) {
      lines.push(formatSubtree(child, indent + 1))
    }
  }
  return lines.join('\n')
}

async function copyNodeText(mode) {
  const node = contextNode.value || currentNode.value || treeRef.value?.getCurrentNode?.()
  if (!node) {
    toastWarning('Select a node')
    return
  }
  const text = mode === 'subtree' ? formatSubtree(node) : (node.label ?? '')
  const ok = await copyText(text)
  if (ok) toastSuccess(mode === 'subtree' ? 'Copied subtree' : 'Copied node')
  else toastWarning('Copy failed')
}

function editTree() {
  const slot = state.slots[activeId.value]
  if (slot?.hex) openProtoEditor({ hex: slot.hex, title: slot.sourceTabLabel })
}

async function copyWholeTree() {
  const text = activeText.value || formatNodesPlain(activeNodes.value)
  if (!text?.trim()) {
    toastWarning('Empty')
    return
  }
  const ok = await copyText(text)
  if (ok) toastSuccess('Copied tree')
  else toastWarning('Copy failed')
}

function sendTextToDiff(side, text) {
  if (!text?.trim()) {
    toastWarning('Empty')
    return
  }
  requestDiffSide(side, text)
  emit('navigate', COMPONENTS.DIFFHEX)
  setAppStatus({
    message: side === 'right' ? 'Sent → Diff Right' : 'Sent → Diff Left',
    type: STATUS_TYPE.SUCCESS,
  })
}

function sendTreeToDiff(side) {
  sendTextToDiff(side, activeText.value || formatNodesPlain(activeNodes.value))
}

function sendNodeToDiff(side) {
  const node = contextNode.value || currentNode.value || treeRef.value?.getCurrentNode?.()
  if (!node) {
    toastWarning('Select a node')
    return
  }
  sendTextToDiff(side, formatSubtree(node))
}

function onRemoveSlot() {
  if (!activeId.value) return
  removePbSlot(activeId.value)
  setAppStatus({ message: 'PB slot removed', type: STATUS_TYPE.INFO })
}

function onMenuSelect(action) {
  if (action === 'copy-label') copyNodeText('label')
  else if (action === 'copy-subtree') copyNodeText('subtree')
  else if (action === 'diff-left') sendNodeToDiff('left')
  else if (action === 'diff-right') sendNodeToDiff('right')
}

function onTreeKeydown(event) {
  const ctrl = event.ctrlKey || event.metaKey
  if (!ctrl || (event.key !== 'c' && event.key !== 'C')) return
  const tag = event.target?.tagName
  if (tag === 'INPUT' || tag === 'TEXTAREA' || event.target?.isContentEditable) return
  const sel = window.getSelection()
  if (sel && !sel.isCollapsed && String(sel).trim()) return
  event.preventDefault()
  contextNode.value = currentNode.value || treeRef.value?.getCurrentNode?.() || null
  copyNodeText('label')
}
</script>

<style scoped>
.tree-page {
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  flex: 1;
  width: 100%;
  min-height: 0;
  overflow: hidden;
  padding: var(--ui-page-padding);
}

.pb-load-error {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 12px 0;
  color: var(--status-error-fg);
  overflow-wrap: anywhere;
}

.pb-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
  flex-shrink: 0;
  padding-top: 8px;
  margin-bottom: 8px;
}

.pb-source-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  font-size: 13px;
}

.pb-source-text {
  color: var(--secondary-text);
}

.pb-source-link {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  padding: 0;
  border: none;
  background: none;
  color: var(--primary-color);
  font-size: 13px;
  font-weight: 600;
  cursor: pointer;
  text-decoration: underline;
  text-underline-offset: 2px;
}

.pb-source-link:hover {
  color: var(--primary-hover);
}

.pb-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}

.pb-action-btn {
  padding: 3px 10px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--btn-bg);
  color: var(--editor-text-color);
  font-size: 12px;
  font-family: var(--font-mono);
  cursor: pointer;
}

.pb-action-btn:hover:not(:disabled) {
  background: var(--btn-hover);
  border-color: var(--primary-muted-border);
}

.pb-action-btn:disabled {
  background: var(--btn-disabled-bg);
  border-color: var(--btn-disabled-border);
  color: var(--btn-disabled-text);
  cursor: not-allowed;
  opacity: 1;
}

.pb-action-btn.danger:hover:not(:disabled) {
  border-color: var(--status-error-border, #c45);
  color: var(--status-error-fg, #e66);
}

.tree-header {
  flex-shrink: 0;
  margin-bottom: 8px;
}

.tree-body {
  flex: 1 1 auto;
  min-height: 0;
  height: 0; /* 强制参与 flex 分配，避免 clientHeight 量成 0/错值 */
  overflow: hidden;
  outline: none;
  position: relative;
}

.tree-body :deep(.el-tree-v2) {
  height: 100%;
  --el-tree-node-hover-bg-color: var(--tree-hover);
}

.el-tree-node__content {
  padding: 8px 0;
  transition: background-color 0.2s ease;
}
</style>
