<template>
  <aside
    ref="asideRef"
    v-show="!sidebarCollapsed"
    class="request-sidebar"
    :style="{ width: `${sidebarWidth}px` }"
  >
    <div
      v-if="activeProject"
      class="sidebar-project-block"
      @contextmenu.prevent="openProjectContextMenu"
    >
      <div class="sidebar-project-row">
        <el-select
          :model-value="activeProjectId"
          class="sidebar-project-select"
          popper-class="sidebar-project-select-popper"
          placeholder="选择项目"
          @change="selectProject"
        >
          <el-option
            v-for="p in projects"
            :key="p.id"
            :label="p.name"
            :value="p.id"
          />
        </el-select>
        <el-button
          size="small"
          class="sidebar-import-btn"
          :icon="Plus"
          title="新建项目"
          @click="promptNewProject"
        />
        <button
          type="button"
          class="sidebar-collapse-btn"
          title="折叠侧栏"
          aria-label="折叠侧栏"
          @click="setSidebarCollapsed(true)"
        >
          <el-icon><DArrowLeft /></el-icon>
        </button>
      </div>
    </div>
    <div class="request-sidebar-head">
      <div class="sidebar-search-row">
        <el-input
          v-model="sidebarFilter"
          size="small"
          class="sidebar-search-input"
          placeholder="搜索..."
          clearable
          :prefix-icon="Search"
        />
        <button
          type="button"
          class="sidebar-tree-toggle-btn"
          :title="treeAllExpanded ? '全部收起' : '全部展开'"
          @click="toggleTreeExpandAll"
        >
          <el-icon>
            <CaretTop v-if="treeAllExpanded" />
            <CaretBottom v-else />
          </el-icon>
        </button>
      </div>
    </div>
    <div
      class="request-sidebar-list"
      @contextmenu.prevent="onTreeBlankContext($event)"
    >
      <RequestSidebarTree
        v-if="activeProject"
        ref="sidebarTreeRef"
        :key="activeProject.id"
        :tree-key="activeProject.id"
        :data="activeProject.tree"
        :filter-text="sidebarFilter"
        :current-key="treeCurrentKey"
        :method-class="methodClass"
        @select-request="selectRequest"
        @select-folder="onSelectFolder"
        @context-menu="openNodeContextMenu"
      />
    </div>
  </aside>
  <button
    v-if="sidebarCollapsed"
    type="button"
    class="sidebar-expand-rail"
    title="展开请求侧栏"
    aria-label="展开请求侧栏"
    @click="setSidebarCollapsed(false)"
  >
    <el-icon><DArrowRight /></el-icon>
    <span class="sidebar-expand-label">请求</span>
  </button>
  <div
    v-else
    class="request-sidebar-resizer"
    role="separator"
    aria-label="调整请求侧栏宽度"
    aria-orientation="vertical"
    :aria-valuenow="sidebarWidth"
    :aria-valuemin="SIDEBAR_MIN_WIDTH"
    :aria-valuemax="SIDEBAR_MAX_WIDTH"
    tabindex="0"
    @mousedown="startSidebarResize"
    @keydown.left.prevent="resizeSidebarBy(-16)"
    @keydown.right.prevent="resizeSidebarBy(16)"
  />

  <ContextMenu ref="contextMenuRef" :menu-items="contextMenuItems" @select="handleContextAction" />
  <ContextMenu
    ref="projectContextMenuRef"
    :menu-items="projectMenuItems"
    @select="handleProjectContextAction"
  />
  <RequestImportDialog
    v-model="importDialogOpen"
    @import-swagger="importSwagger"
    @import-backup="importBackup"
    @import-postman="importPostman"
    @import-curl="curlImportOpen = true"
  />
  <RequestCurlImportDialog
    v-model="curlImportOpen"
    @import="onImportCurl"
  />
  <RequestBackupImportConfirm
    v-model="backupImportConfirmOpen"
    :kind="backupImportMeta.kind"
    :existing-count="backupImportMeta.existingCount"
    :import-count="backupImportMeta.importCount"
    :show-new-project="backupImportMeta.showNewProject"
    @merge="confirmBackupImport('merge')"
    @replace="confirmBackupImport('replace')"
    @new-project="confirmBackupImport('newProject')"
    @cancel="cancelBackupImport"
  />
  <RequestSwaggerImportConfirm
    v-model="swaggerImportConfirmOpen"
    :existing-count="swaggerImportMeta.existingCount"
    :import-count="swaggerImportMeta.importCount"
    :source-label="swaggerImportMeta.sourceLabel"
    @merge="confirmSwaggerImport('merge')"
    @replace="confirmSwaggerImport('replace')"
    @cancel="cancelSwaggerImport"
  />
</template>

<script setup>
import { ref, computed, nextTick, onBeforeUnmount, onMounted, watch } from 'vue'
import { Search, Plus, CaretTop, CaretBottom, DArrowLeft, DArrowRight } from '@element-plus/icons-vue'
import { walkTree } from '@/utils/requestModel'
import { confirmDelete, promptDialog } from '@/utils/confirm'
import { getPrefSection, patchPrefSection, flushPrefSave } from '@/utils/preferencesStore'
import ContextMenu from '../ContextMenu.vue'
import RequestSidebarTree from './RequestSidebarTree.vue'
import RequestImportDialog from './RequestImportDialog.vue'
import RequestSwaggerImportConfirm from './RequestSwaggerImportConfirm.vue'
import RequestBackupImportConfirm from './RequestBackupImportConfirm.vue'
import RequestCurlImportDialog from './RequestCurlImportDialog.vue'

/** workspace 为 useRequest() 的返回值，只在初始化时解构一次 */
const props = defineProps({ workspace: { type: Object, required: true } })
const emit = defineEmits(['collapse', 'share'])
const {
  projects,
  activeProjectId,
  activeProject,
  activeId,
  activeFolderId,
  sidebarFilter,
  selectProject,
  selectRequest,
  selectFolder,
  addRequest,
  addFolder,
  removeNode,
  duplicateNode,
  renameNode,
  addProject,
  renameProject,
  removeProject,
  importSwagger,
  importPostman,
  importCurl,
  importBackup,
  exportProjectBackup,
  exportCollectionBackup,
  exportProjectSwagger,
  exportRequest,
  swaggerImportConfirmOpen,
  swaggerImportMeta,
  confirmSwaggerImport,
  cancelSwaggerImport,
  backupImportConfirmOpen,
  backupImportMeta,
  confirmBackupImport,
  cancelBackupImport,
  methodClass,
} = props.workspace

const importDialogOpen = ref(false)
const curlImportOpen = ref(false)
const sidebarTreeRef = ref(null)
const treeExpandTick = ref(0)
const contextMenuRef = ref(null)
const projectContextMenuRef = ref(null)
const contextNode = ref(null)
const contextTargetId = ref('')

const SIDEBAR_MIN_WIDTH = 180
const SIDEBAR_MAX_WIDTH = 420
const SIDEBAR_NARROW_BREAKPOINT = 720
const requestPrefs = getPrefSection('request') ?? {}
const sidebarWidth = ref(
  Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, Number(requestPrefs.sidebarWidth) || 232))
)
const userSidebarCollapsed = ref(requestPrefs.sidebarCollapsed === true)
const autoSidebarCollapsed = ref(false)
const narrowSidebarExpanded = ref(false)
const sidebarCollapsed = computed(
  () => userSidebarCollapsed.value || (autoSidebarCollapsed.value && !narrowSidebarExpanded.value)
)
const asideRef = ref(null)
let layoutObserver = null

function setSidebarCollapsed(collapsed) {
  if (!collapsed && autoSidebarCollapsed.value) {
    narrowSidebarExpanded.value = true
  }
  userSidebarCollapsed.value = collapsed
  patchPrefSection('request', { sidebarCollapsed: collapsed })
}

function resizeSidebarBy(delta) {
  sidebarWidth.value = Math.min(
    SIDEBAR_MAX_WIDTH,
    Math.max(SIDEBAR_MIN_WIDTH, sidebarWidth.value + delta)
  )
  patchPrefSection('request', { sidebarWidth: sidebarWidth.value })
}

function startSidebarResize(event) {
  if (sidebarCollapsed.value) return
  const startX = event.clientX
  const startWidth = sidebarWidth.value
  document.body.classList.add('is-resizing-sidebar')

  const onMove = (moveEvent) => {
    sidebarWidth.value = Math.min(
      SIDEBAR_MAX_WIDTH,
      Math.max(SIDEBAR_MIN_WIDTH, startWidth + moveEvent.clientX - startX)
    )
  }
  const onUp = () => {
    document.removeEventListener('mousemove', onMove)
    document.removeEventListener('mouseup', onUp)
    document.body.classList.remove('is-resizing-sidebar')
    patchPrefSection('request', { sidebarWidth: sidebarWidth.value })
    void flushPrefSave()
  }

  document.addEventListener('mousemove', onMove)
  document.addEventListener('mouseup', onUp)
}

const projectMenuItems = computed(() => [
  { label: '导入项目', action: 'importProject' },
  { divider: true },
  { label: '导出 Mercury 备份（当前项目）', action: 'exportProjectBackup' },
  { label: '导出 Mercury 备份（全部项目）', action: 'exportCollectionBackup' },
  { label: '导出 OpenAPI / Swagger', action: 'exportProjectSwagger' },
  { divider: true },
  { label: '编辑', action: 'editProject' },
  { label: '删除', action: 'deleteProject' },
])

const contextMenuItems = computed(() => {
  const node = contextNode.value
  if (!node) {
    return [
      { label: '新建目录', action: 'addFolderRoot' },
      { label: '添加快捷请求', action: 'addRequestRoot' },
    ]
  }
  if (node.type === 'folder') {
    return [
      { label: '添加快捷请求', action: 'addRequest' },
      { label: '添加子目录', action: 'addFolder' },
      { divider: true },
      { label: '重命名', action: 'rename' },
      { label: '复制', action: 'duplicate' },
      { divider: true },
      { label: '删除', action: 'delete' },
    ]
  }
  return [
    { label: '重命名', action: 'rename' },
    { divider: true },
    { label: '导出请求', action: 'exportRequest' },
    { label: '脱敏分享…', action: 'shareRequest' },
    { label: '复制', action: 'duplicate' },
    { divider: true },
    { label: '删除', action: 'delete' },
  ]
})

const treeCurrentKey = computed(() => activeId.value || '')

const treeAllExpanded = computed(() => {
  treeExpandTick.value
  const tree = activeProject.value?.tree
  if (!tree?.length) return false
  let hasFolder = false
  let allExpanded = true
  walkTree(tree, (n) => {
    if (n.type === 'folder') {
      hasFolder = true
      if (n.expanded === false) allExpanded = false
    }
  })
  return hasFolder && allExpanded
})

function toggleTreeExpandAll() {
  sidebarTreeRef.value?.applyExpandAll(!treeAllExpanded.value)
  treeExpandTick.value++
}

function addRequestHere() {
  addRequest(activeFolderId.value || contextTargetId.value || undefined)
}

function onSelectFolder(id) {
  selectFolder(id)
  contextTargetId.value = id
}

function openNodeContextMenu(event, node) {
  contextNode.value = node
  contextTargetId.value = node.type === 'folder' ? node.id : ''
  contextMenuRef.value?.open(event)
}

function onTreeBlankContext(event) {
  contextNode.value = null
  contextTargetId.value = activeFolderId.value || ''
  contextMenuRef.value?.open(event)
}

function openProjectContextMenu(event) {
  projectContextMenuRef.value?.open(event)
}

async function handleProjectContextAction(action) {
  const proj = activeProject.value
  if (!proj) return
  switch (action) {
    case 'importProject':
      importDialogOpen.value = true
      break
    case 'editProject': {
      const name = await promptName(proj.name, '编辑项目')
      if (name) renameProject(proj.id, name)
      break
    }
    case 'deleteProject':
      try {
        await confirmDelete(`确定删除项目「${proj.name}」？`, '删除项目')
        removeProject(proj.id)
      } catch {
        /* cancelled */
      }
      break
    case 'exportProjectBackup':
      await exportProjectBackup()
      break
    case 'exportCollectionBackup':
      await exportCollectionBackup()
      break
    case 'exportProjectSwagger':
      await exportProjectSwagger()
      break
    default:
      break
  }
}

async function handleContextAction(action) {
  await nextTick()
  const node = contextNode.value
  const folderId =
    node?.type === 'folder' ? node.id : contextTargetId.value || activeFolderId.value || undefined

  switch (action) {
    case 'addRequest':
    case 'addRequestRoot':
      addRequest(folderId || undefined)
      break
    case 'addFolder':
    case 'addFolderRoot': {
      const name = await promptName('新目录', '添加子目录')
      if (name) addFolder(folderId || undefined, name)
      break
    }
    case 'rename':
      if (node && (node.type === 'folder' || node.type === 'request')) {
        const title = node.type === 'folder' ? '重命名目录' : '重命名请求'
        const name = await promptName(node.name, title)
        if (name) renameNode(node.id, name)
      }
      break
    case 'duplicate':
      if (node) duplicateNode(node.id)
      break
    case 'exportRequest':
      if (node?.type !== 'folder') await exportRequest(node.id)
      break
    case 'shareRequest':
      if (node?.type === 'request') emit('share', node)
      break
    case 'delete':
      if (node) {
        try {
          await confirmDelete(`确定删除「${node.name}」？`, '删除')
          removeNode(node.id)
        } catch {
          /* cancelled */
        }
      }
      break
    default:
      break
  }
}

async function promptName(defaultValue = '', title = '名称') {
  try {
    const { value } = await promptDialog('请输入名称', title, {
      inputValue: defaultValue,
    })
    return (value || '').trim() || null
  } catch {
    return null
  }
}

async function promptNewProject() {
  const name = await promptName('新项目', '新建项目')
  if (name) addProject(name)
}

function onImportCurl(text) {
  importCurl(text, activeFolderId.value || contextTargetId.value || undefined)
}

watch(sidebarCollapsed, (collapsed) => emit('collapse', collapsed), { immediate: true })
onMounted(() => {
  layoutObserver = new ResizeObserver(([entry]) => {
    autoSidebarCollapsed.value = entry.contentRect.width < SIDEBAR_NARROW_BREAKPOINT
    if (!autoSidebarCollapsed.value) narrowSidebarExpanded.value = false
  })
  layoutObserver.observe(asideRef.value.parentElement)
})
onBeforeUnmount(() => {
  layoutObserver?.disconnect()
  document.body.classList.remove('is-resizing-sidebar')
})

defineExpose({ addRequest: addRequestHere })
</script>
