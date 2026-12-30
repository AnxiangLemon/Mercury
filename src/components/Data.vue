<template>
  <div class="data-page">
    <ModuleSubNav
      ref="tabNavRef"
      :model-value="activeTab"
      :items="tabs"
      :editable-key="editingKey"
      :edit-value="editingLabel"
      :get-title="() => tabTitle"
      wrap
      aria-label="Data 分组"
      @update:model-value="selectTab"
      @update:edit-value="editingLabel = $event"
      @item-dblclick="startTabEdit"
      @edit-enter="saveTabEdit"
      @edit-blur="cancelTabEdit"
    >
      <template #item-suffix="{ item }">
        <span v-if="isDataTabDirty(item.key)" class="data-tab-unsaved" aria-label="未保存" />
      </template>
    </ModuleSubNav>

    <div class="data-analysis-toolbar">
      <span>选中内容可分析选区，未选择时取当前分组全文</span>
      <el-button size="small" class="data-grid-btn" @mousedown.prevent @click="inputRefs.get(activeTab)?.toggleGrid()">Hex 网格</el-button>
      <el-button size="small" @mousedown.prevent @click="openAnalysis">分析方案</el-button>
    </div>

    <div class="data-body">
      <div class="tool-card">
        <keep-alive>
          <InputData
            v-for="tab in mountedTabList"
            v-show="activeTab === tab.key"
            :key="tab.fileName"
            :ref="(el) => setInputRef(tab.key, el)"
            :file-name="tab.fileName"
            :tab-key="tab.key"
            :tab-label="tab.label"
            class="data-input"
            @update-tree-data="emit('updateTreeData', $event)"
            @dirty-change="(dirty) => setDataTabDirty(tab.key, dirty)"
          />
        </keep-alive>
      </div>
    </div>
    <AnalysisPanel ref="analysisPanel" :get-source="getAnalysisSource" @navigate="emit('navigate', $event)" />
  </div>
</template>

<script setup>
import { ref, computed, watch, onMounted, onActivated, onDeactivated, onUnmounted, nextTick } from 'vue'
import InputData from './Data/InputData.vue'
import AnalysisPanel from './Data/AnalysisPanel.vue'
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
import { DATA_TABS } from './Data/dataTabs'
import { setDataTabDirty, isDataTabDirty } from '@/composables/dataTabDirty'
import { loadDataActiveTab, saveDataActiveTab } from '@/composables/useAppLayout'
import { pendingDataTab } from '@/composables/useDataNavigation'
import * as Native from '../desktop/api.js'
import { showNotification, toastError } from '@/utils/notification'
import { hasVisibleDialog } from '@/utils/desktopChrome'

const emit = defineEmits(['updateTreeData', 'navigate'])
const analysisPanel = ref(null)
const inputRefs = new Map()

function setInputRef(key, el) {
  if (el) inputRefs.set(key, el)
  else inputRefs.delete(key)
}

function getAnalysisSource() {
  return inputRefs.get(activeTab.value)?.getAnalysisSnapshot() || { text: '', label: '当前 Data 分组为空' }
}

function openAnalysis() { analysisPanel.value?.open(getAnalysisSource()) }

const tabTitle = '双击重命名 · Ctrl+1~9/0 切换 · Ctrl+Tab 循环'

const tabs = ref(DATA_TABS.map((tab) => ({ ...tab })))

const activeTab = ref('1')
const mountedTabs = ref(new Set(['1']))
const editingKey = ref(null)
const editingLabel = ref('')
const tabNavRef = ref(null)
const mountedTabList = computed(() =>
  tabs.value.filter((tab) => mountedTabs.value.has(tab.key))
)

const tabKeys = computed(() => tabs.value.map((tab) => tab.key))

function ensureTabMounted(key) {
  if (!mountedTabs.value.has(key)) {
    mountedTabs.value = new Set([...mountedTabs.value, key])
  }
}

function selectTab(key) {
  if (!tabKeys.value.includes(key)) return
  ensureTabMounted(key)
  activeTab.value = key
}

function cycleTab(direction) {
  const keys = tabKeys.value
  const index = keys.indexOf(activeTab.value)
  const nextIndex = (index + direction + keys.length) % keys.length
  selectTab(keys[nextIndex])
}

function onTabKeydown(event) {
  if (editingKey.value || analysisPanel.value?.isOpen()) return

  const ctrl = event.ctrlKey || event.metaKey
  // 桌面壳已阻止 Ctrl+0 的浏览器缩放，Data 仍需接收它切换至第 10 组。
  if (!ctrl || event.altKey || event.isComposing || hasVisibleDialog()) return

  if (event.key === 'Tab') {
    event.preventDefault()
    cycleTab(event.shiftKey ? -1 : 1)
    return
  }

  if (event.key >= '1' && event.key <= '9') {
    event.preventDefault()
    selectTab(event.key)
    return
  }

  if (event.key === '0') {
    event.preventDefault()
    selectTab('10')
  }
}

async function loadTabLabels() {
  try {
    const labels = await Native.GetDataTabLabels()
    tabs.value = DATA_TABS.map((tab) => ({
      ...tab,
      label: labels[tab.key] ?? tab.label,
    }))
  } catch (err) {
    console.error('加载 Data 分组标签失败:', err)
  }
}

function startTabEdit(tab) {
  editingKey.value = tab.key
  editingLabel.value = tab.label
  nextTick(() => tabNavRef.value?.focusEdit())
}

async function saveTabEdit(tab) {
  const newLabel = editingLabel.value.trim()
  if (!newLabel || newLabel === tab.label) {
    cancelTabEdit()
    return
  }

  try {
    await Native.RenameDataTab(tab.key, newLabel)
    tab.label = newLabel
    showNotification({ title: '成功', message: '分组名已更新', type: 'success' })
  } catch (err) {
    toastError(String(err))
  } finally {
    cancelTabEdit()
  }
}

function cancelTabEdit() {
  editingKey.value = null
  editingLabel.value = ''
}

watch(activeTab, (key) => {
  saveDataActiveTab(key)
})

onMounted(async () => {
  await loadTabLabels()
  const keys = tabs.value.map((t) => t.key)
  const saved = loadDataActiveTab(keys)
  activeTab.value = saved
  mountedTabs.value = new Set([saved])
})

function applyPendingTab() {
  const key = pendingDataTab.value
  if (key && tabKeys.value.includes(key)) {
    selectTab(key)
    pendingDataTab.value = null
  }
}

watch(pendingDataTab, applyPendingTab)

onActivated(() => {
  window.addEventListener('keydown', onTabKeydown)
  applyPendingTab()
})

onDeactivated(() => {
  window.removeEventListener('keydown', onTabKeydown)
})

onUnmounted(() => {
  window.removeEventListener('keydown', onTabKeydown)
})
</script>

<style scoped>
.data-analysis-toolbar { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-shrink: 0; padding: 8px 2px; }
.data-analysis-toolbar .el-button { margin: 0; }
.data-analysis-toolbar > span { margin-right: auto; font-size: 12px; color: var(--secondary-text); }
.data-page {
  display: flex;
  flex-direction: column;
  height: 100%;
  overflow: hidden;
  text-align: left;
}

.data-tab-unsaved {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--primary-color);
  flex-shrink: 0;
  box-shadow: 0 0 0 1px var(--input-bg);
}

.data-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  padding-top: 10px;
}

.tool-card {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border-color);
  border-radius: var(--card-radius, 10px);
  background: var(--surface-card, var(--input-bg));
  overflow: hidden;
  box-shadow: var(--card-shadow, 0 1px 4px rgba(0, 0, 0, 0.06));
}

:root.dark .tool-card {
  box-shadow: var(--card-shadow), inset 0 1px 0 var(--glass-highlight, rgba(255, 255, 255, 0.06));
  border-color: var(--glass-border, var(--border-color));
}

.data-input {
  flex: 1;
  min-height: 0;
}

.tool-card :deep(.input-container) {
  height: 100%;
  padding: 0;
  box-sizing: border-box;
}
</style>
