<template>
  <div v-if="workspace.loadError.value" class="request-page request-loading" role="alert">
    <p>{{ workspace.loadError.value }}</p>
    <el-button @click="workspace.initCollection()">重新读取</el-button>
  </div>
  <div v-else-if="!collectionReady" class="request-page request-loading">加载工作区…</div>
  <div v-else class="request-page">
    <div class="request-layout" :class="{ 'sidebar-is-collapsed': sidebarCollapsed }">
      <RequestSidebar ref="sidebarRef" :workspace="workspace" @collapse="sidebarCollapsed = $event" @share="openShare($event, 'json')" />

      <div class="request-workspace">
        <header class="request-workspace-head workbench-header">
          <RequestTabBar
            v-if="workspaceMode === 'http' && activeProject"
            class="workbench-head-tabs"
            :tabs="openTabs"
            :active-id="activeId"
            :is-tab-pinned="isTabPinned"
            :method-class="methodClass"
            @select="selectRequest"
            @close="closeTab"
            @add="sidebarRef?.addRequest()"
            @pin="togglePinTab"
            @close-current="closeTab"
            @close-others="closeOtherTabs"
            @close-all="closeAllTabs"
          />
          <div v-else class="workbench-head-tabs ws-mode-title">{{ workspaceMode === 'ws' ? 'WebSocket' : 'gRPC' }}</div>
          <div class="workbench-head-right">
            <div class="ws-mode-switch" role="tablist" aria-label="Request workspace mode">
              <button
                v-for="mode in MODES"
                :key="mode.key"
                type="button"
                role="tab"
                class="ws-mode-btn"
                :class="{ active: workspaceMode === mode.key }"
                :aria-selected="workspaceMode === mode.key"
                @click="setWorkspaceMode(mode.key)"
              >
                {{ mode.label }}
                <span v-if="mode.key === 'ws' && wsConnected" class="ws-live-dot" title="WebSocket 已连接" />
              </button>
            </div>
            <template v-if="workspaceMode === 'http'">
              <el-select
                :model-value="activeProject?.activeEnvId"
                size="small"
                class="request-env-select"
                placeholder="环境"
                @change="selectEnvironment"
              >
                <el-option
                  v-for="env in activeProject?.environments"
                  :key="env.id"
                  :label="env.name"
                  :value="env.id"
                />
              </el-select>
              <el-button size="small" class="request-env-manage-btn" title="环境管理" @click="envDialogOpen = true">
                <el-icon><Setting /></el-icon>
              </el-button>
              <el-button size="small" class="request-env-manage-btn" title="请求历史" aria-label="请求历史" @click="historyOpen = true">
                <el-icon><Clock /></el-icon>
              </el-button>
            </template>
          </div>
        </header>

        <KeepAlive>
          <RequestGrpcPanel v-if="workspaceMode === 'grpc'" class="request-main" />
        </KeepAlive>
        <main v-if="workspaceMode === 'ws'" class="request-main request-main-ws">
          <RequestWsPanel />
        </main>


        <main v-else-if="workspaceMode === 'http' && activeRequest" ref="requestMainRef" class="request-main">
        <div class="request-compose-card">
        <section class="request-compose">
          <div class="request-compose-head">
            <div class="request-url-bar">
              <RequestMethodUrlBar
                v-model="activeRequest.url"
                :method="activeRequest.method"
                :methods="methods"
                :method-class="methodClass"
                :variables="envVariables"
                @update:method="activeRequest.method = $event"
                @enter="sendRequest"
              />
              <div class="request-send-group">
                <el-button v-if="sending" type="danger" plain class="request-send-btn" @click="cancelRequest">取消</el-button>
                <el-button
                  v-else
                  type="primary"
                  class="request-send-btn"
                  title="发送请求（Ctrl + Enter）"
                  @click="sendRequest"
                >
                  发送
                </el-button>
                <el-dropdown
                  trigger="click"
                  popper-class="request-more-popover"
                  @command="onRequestCommand"
                >
                  <button type="button" class="request-more-btn" title="更多请求操作" aria-label="更多请求操作">
                    <el-icon><MoreFilled /></el-icon>
                  </button>
                  <template #dropdown>
                    <el-dropdown-menu>
                      <el-dropdown-item command="copyCurl">复制为 cURL</el-dropdown-item>
                      <el-dropdown-item command="copyUrl">复制 URL</el-dropdown-item>
                      <el-dropdown-item command="share">脱敏分享…</el-dropdown-item>
                      <el-dropdown-item command="cookies" divided>管理 Cookie Jar</el-dropdown-item>
                    </el-dropdown-menu>
                  </template>
                </el-dropdown>
              </div>
            </div>
          </div>

          <div class="request-tab-bar">
            <button
              v-for="tab in configTabs"
              :key="tab.name"
              type="button"
              class="request-tab"
              :class="{ active: configTab === tab.name }"
              @click="configTab = tab.name"
            >
              {{ tab.label }}
              <span v-if="tab.count" class="request-tab-count">{{ tab.count }}</span>
            </button>
          </div>

          <div class="request-tab-body">
            <div v-show="configTab === 'params'" class="request-tab-panel">
              <div class="tab-pane-inner">
                <RequestKvTable
                  :rows="activeRequest.params"
                  :variables="envVariables"
                  empty-text="还没有 Query 参数，也可以直接写在 URL 里"
                  @add="addRow(activeRequest.params)"
                  @remove="(idx) => removeRow(activeRequest.params, idx)"
                  @bulk-edit="openBulkEdit('params')"
                />
              </div>
            </div>

            <div v-show="configTab === 'headers'" class="request-tab-panel">
              <div class="tab-pane-inner">
                <RequestKvTable
                  :rows="activeRequest.headers"
                  :variables="envVariables"
                  empty-text="还没有请求头"
                  @add="addRow(activeRequest.headers)"
                  @remove="(idx) => removeRow(activeRequest.headers, idx)"
                  @bulk-edit="openBulkEdit('headers')"
                />
              </div>
            </div>

            <div v-show="configTab === 'cookies'" class="request-tab-panel">
              <div class="tab-pane-inner">
                <RequestKvTable
                  :rows="cookieRows"
                  :variables="envVariables"
                  empty-text="还没有 Cookie"
                  @add="addRow(cookieRows)"
                  @remove="(idx) => removeRow(cookieRows, idx)"
                  @bulk-edit="openBulkEdit('cookies')"
                />
              </div>
            </div>

            <div v-show="configTab === 'auth'" class="request-tab-panel">
              <RequestAuthPanel v-if="activeRequest.auth" :request="activeRequest" />
            </div>

            <div v-show="configTab === 'settings'" class="request-tab-panel">
              <RequestSettingsPanel v-if="activeRequest.settings" :request="activeRequest" />
            </div>

            <div v-show="configTab === 'body'" class="request-tab-panel request-tab-panel-body">
              <RequestBodyPanel
                :request="activeRequest"
                :form-rows="formRows"
                :variables="envVariables"
                @bulk-edit-form="openBulkEdit('form')"
                @add-form-row="addRow(formRows)"
                @remove-form-row="(idx) => removeRow(formRows, idx)"
              />
            </div>
          </div>
        </section>
        </div>

        <RequestResponsePanel
          ref="responsePanelRef"
          :response="response"
          :sending="sending"
          :request-name="activeRequest?.name || ''"
          v-model:response-tab="responseTab"
          v-model:response-view-mode="responseViewMode"
          :format-status-label="formatStatusLabel"
          :status-class="statusClass"
          :format-bytes="formatBytes"
          :main-ref="requestMainRef"
          @send-diff="onSendDiff"
        />
        </main>

        <EmptyState
          v-else-if="workspaceMode === 'http'"
          class="request-main request-main-empty"
          title="选择或新建一个请求"
          hint="从左侧项目树选择请求，也可以新建请求开始编辑"
          icon="↗"
          size="page"
        >
          <template #actions>
            <el-button type="primary" @click="sidebarRef?.addRequest()">新建请求</el-button>
          </template>
        </EmptyState>
      </div>
    </div>

    <RequestHistoryDialog v-model="historyOpen" :method-class="methodClass" :status-class="statusClass" @select="openHistory" />
    <RequestCookieDialog v-model="cookiesOpen" />
    <RequestShareDialog
      v-if="shareTarget"
      v-model:fields="shareFields"
      :request="shareTarget.request"
      :initial-format="shareTarget.format"
      @closed="shareTarget = null"
    />
    <RequestBulkEditDialog
      v-model="bulkEditOpen"
      :title="bulkEditTitle"
      :rows="bulkEditRows"
      @apply="onBulkApply"
    />
    <RequestEnvDialog
      v-model="envDialogOpen"
      :project="activeProject"
      @select-env="selectEnvironment"
      @add-env="onAddEnv"
      @remove-env="removeEnvironment"
    />
  </div>
</template>

<script setup>
import { ref, computed, watch, onMounted, onBeforeUnmount, onActivated, onDeactivated } from 'vue'
import { Setting, MoreFilled, Clock } from '@element-plus/icons-vue'
import { pruneRequestBlankKv } from '@/utils/requestModel'
import { copyText } from '@/utils/cryptUtils'
import { toastSuccess, toastError, toastWarning } from '@/utils/notification'
import { hasVisibleDialog } from '@/utils/desktopChrome'
import { buildCurlCommand } from '@/utils/requestCurl'
import { changedSettings, normalizeSettings } from '@/utils/requestSettings'
import { buildRequestData } from '@/composables/request/helpers'
import { requestDiffSide } from '@/composables/useDiffNavigation'
import { COMPONENTS } from '@/constants'
import './request/request.css'
import './capture/capture-shell.css'
import EmptyState from '@/components/ui/EmptyState.vue'
import RequestSidebar from './request/RequestSidebar.vue'
import RequestTabBar from './request/RequestTabBar.vue'
import RequestMethodUrlBar from './request/RequestMethodUrlBar.vue'
import RequestBulkEditDialog from './request/RequestBulkEditDialog.vue'
import RequestEnvDialog from './request/RequestEnvDialog.vue'
import RequestHistoryDialog from './request/RequestHistoryDialog.vue'
import RequestCookieDialog from './request/RequestCookieDialog.vue'
import RequestShareDialog from './request/RequestShareDialog.vue'
import RequestAuthPanel from './request/RequestAuthPanel.vue'
import RequestSettingsPanel from './request/RequestSettingsPanel.vue'
import RequestBodyPanel from './request/RequestBodyPanel.vue'
import RequestResponsePanel from './request/RequestResponsePanel.vue'
import RequestKvTable from './request/RequestKvTable.vue'
import RequestWsPanel from './request/RequestWsPanel.vue'
import RequestGrpcPanel from './request/RequestGrpcPanel.vue'
import { useRequest, emptyRow } from '@/composables/useRequest'
import { useCommandTarget } from '@/composables/useCommandPalette'
import { pendingCaptureSession, pendingDraft } from '@/composables/useRequestNavigation'
import { normalizeAuth } from '@/utils/requestAuth'
import { useWsSession } from '@/composables/useWsSession'
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

const methods = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS']

const workspace = useRequest()
const {
  collectionReady,
  activeProject,
  activeEnvironment,
  activeId,
  activeRequest,
  openTabs,
  sending,
  response,
  selectEnvironment,
  selectRequest,
  closeTab,
  closeOtherTabs,
  closeAllTabs,
  togglePinTab,
  isTabPinned,
  addRequestFromDraft,
  addRequestFromSession,
  addEnvironment,
  removeEnvironment,
  sendRequest,
  cancelRequest,
  methodClass,
  statusClass,
  formatStatusLabel,
  formatBytes,
} = workspace

const sidebarRef = ref(null)
const sidebarCollapsed = ref(false)
const historyOpen = ref(false)
const cookiesOpen = ref(false)
const shareTarget = ref(null)
const shareFields = ref('')
const MODES = [
  { key: 'http', label: 'HTTP' },
  { key: 'ws', label: 'WS' },
  { key: 'grpc', label: 'gRPC' },
]

function countFilledRows(rows) {
  return (rows || []).filter(
    (row) => row?.enabled !== false && ((row?.key || '').trim() || (row?.value || '').trim()),
  ).length
}

const configTabs = computed(() => {
  const req = activeRequest.value
  return [
    { name: 'params', label: 'Params', count: countFilledRows(req?.params) },
    { name: 'headers', label: 'Headers', count: countFilledRows(req?.headers) },
    { name: 'body', label: 'Body' },
    { name: 'auth', label: 'Auth', count: req?.auth?.type && req.auth.type !== 'none' ? 1 : 0 },
    { name: 'cookies', label: 'Cookies', count: countFilledRows(req?.cookies) },
    { name: 'settings', label: 'Settings', count: changedSettings(req?.settings) },
  ]
})

const configTab = ref('body')
const responseTab = ref('body')
const responseViewMode = ref('text')
const bulkEditOpen = ref(false)
const bulkEditTarget = ref('headers')

const savedMode = getPrefSection('request')?.workspaceMode
const workspaceMode = ref(MODES.some((mode) => mode.key === savedMode) ? savedMode : 'http')
const { connected: wsConnected, loadPrefs: loadWsPrefs } = useWsSession()

function setWorkspaceMode(mode) {
  workspaceMode.value = mode
  patchPrefSection('request', { workspaceMode: workspaceMode.value })
}

const envDialogOpen = ref(false)
const requestMainRef = ref(null)
const responsePanelRef = ref(null)
const isActive = ref(true)
const emit = defineEmits(['navigate'])

const envVariables = computed(() => activeEnvironment.value?.variables ?? [])

// 由切换请求时的 pruneRequestBlankKv 补齐。渲染隐藏面板也不应触发保存。
const formRows = computed(() => activeRequest.value?.formRows ?? [])
const cookieRows = computed(() => activeRequest.value?.cookies ?? [])

const bulkEditTitle = computed(() => {
  const t = bulkEditTarget.value
  if (t === 'form') return 'Bulk Edit Form'
  if (t === 'cookies') return 'Bulk Edit Cookies'
  if (t === 'params') return 'Bulk Edit Params'
  return 'Bulk Edit Headers'
})

const bulkEditRows = computed(() => {
  if (bulkEditTarget.value === 'form') return formRows.value
  if (bulkEditTarget.value === 'cookies') return cookieRows.value
  if (bulkEditTarget.value === 'params') return activeRequest.value?.params ?? []
  return activeRequest.value?.headers ?? []
})

function openHistory(payload) {
  const { host, pathname } = URL.parse(payload.url) || {}
  addRequestFromDraft({ ...payload, host, path: pathname, requestBody: payload.body, settings: payload })
}

function onAddEnv() {
  addEnvironment('新环境', activeProject.value?.environments?.[0]?.baseUrl ?? '')
}

function openBulkEdit(target) {
  bulkEditTarget.value = target
  bulkEditOpen.value = true
}

function onBulkApply(rows) {
  if (!activeRequest.value) return
  if (bulkEditTarget.value === 'form') {
    activeRequest.value.formRows = rows
  } else if (bulkEditTarget.value === 'cookies') {
    activeRequest.value.cookies = rows
  } else if (bulkEditTarget.value === 'params') {
    activeRequest.value.params = rows
  } else {
    activeRequest.value.headers = rows
  }
}

function addRow(list) {
  list.push(emptyRow())
}

function removeRow(list, idx) {
  list.splice(idx, 1)
}

function openShare(request, format) {
  shareTarget.value = { request, format }
}

async function onRequestCommand(command) {
  if (command === 'cookies') {
    cookiesOpen.value = true
    return
  }
  const req = activeRequest.value
  if (!req) return
  if (command === 'share') {
    openShare(req, 'curl')
    return
  }
  if (command === 'copyCurl') {
    const text = buildCurlCommand(req, activeEnvironment.value)
    if (!text) {
      toastWarning('请先填写 URL')
      return
    }
    const ok = await copyText(text)
    if (ok) toastSuccess('已复制 cURL')
    else toastError('复制失败')
    return
  }
  if (command === 'copyUrl') {
    const { url } = buildRequestData(req, activeEnvironment.value)
    if (!url) {
      toastWarning('请先填写 URL')
      return
    }
    const ok = await copyText(url)
    if (ok) toastSuccess('已复制 URL')
    else toastError('复制失败')
  }
}

function onSendDiff(side, text) {
  requestDiffSide(side, text)
  emit('navigate', COMPONENTS.DIFFHEX)
}

function onGlobalKeydown(e) {
  if (!isActive.value || shareTarget.value || workspaceMode.value !== 'http') return
  const mod = e.ctrlKey || e.metaKey
  if (!mod || e.defaultPrevented || e.isComposing || e.keyCode === 229 || e.repeat || hasVisibleDialog()) return
  if (e.key === 'w' && activeId.value) {
    e.preventDefault()
    closeTab(activeId.value)
    return
  }
  if (e.key === 'Enter' && activeRequest.value) {
    e.preventDefault()
    void sendRequest()
    return
  }
  if ((e.key === 'f' || e.key === 'F') && activeRequest.value) {
    e.preventDefault()
    responsePanelRef.value?.focusSearch()
  }
}

watch(
  () => [activeRequest.value?.id, activeRequest.value?.method],
  () => {
    const req = activeRequest.value
    if (!req) return
    if (
      (req.method === 'GET' || req.method === 'HEAD') &&
      req.bodyType === 'none' &&
      configTab.value === 'body'
    ) {
      configTab.value = 'params'
    }
  },
  { immediate: true },
)

onMounted(() => {
  isActive.value = true
  loadWsPrefs()
  window.addEventListener('keydown', onGlobalKeydown)
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onGlobalKeydown)
})
// 注意：不在 onDeactivated / unmount 时 disconnect WS（单例保持连接）

watch(
  () => activeRequest.value,
  (req) => {
    if (!req) return
    req.auth = normalizeAuth(req.auth)
    // 保留其他版本的本地选项。提交时仍由 settingsPayload 筛选支持的字段。
    const settings = req.settings && typeof req.settings === 'object' && !Array.isArray(req.settings) ? req.settings : {}
    req.settings = { ...settings, ...normalizeSettings(settings) }
    pruneRequestBlankKv(req)
  },
  { immediate: true },
)

useCommandTarget(COMPONENTS.REQUEST, async ({ mode, history, projectId, requestId }) => {
  setWorkspaceMode(mode || 'http')
  if (history) historyOpen.value = true
  if (!requestId) return
  if (!collectionReady.value) await new Promise((resolve) => watch(collectionReady, resolve, { once: true }))
  workspace.selectProject(projectId)
  selectRequest(requestId)
})

function applyPendingDraft() {
  const session = pendingDraft.value
  // 集合加载完会整体替换项目列表，提前加入的请求会丢失
  if (!session || !collectionReady.value) return
  pendingDraft.value = null
  setWorkspaceMode('http')
  addRequestFromDraft(session)
}

function applyPendingCapture() {
  const session = pendingCaptureSession.value
  if (!session || !collectionReady.value) return
  pendingCaptureSession.value = null
  setWorkspaceMode('http')
  addRequestFromSession(session)
}

watch([pendingDraft, collectionReady], applyPendingDraft)
watch([pendingCaptureSession, collectionReady], applyPendingCapture)
onActivated(() => {
  isActive.value = true
  applyPendingDraft()
  applyPendingCapture()
})
onDeactivated(() => {
  isActive.value = false
  shareTarget.value = null
})
</script>

<style scoped>
/* 顶栏样式见 request/request.css */

.request-main-empty {
  align-items: center;
  justify-content: center;
  color: var(--secondary-text);
  font-size: 14px;
}

.request-main-ws {
  min-height: 0;
  overflow: hidden;
}

.ws-mode-title {
  display: flex;
  align-items: center;
  padding: 0 8px;
  font-size: 13px;
  font-weight: 600;
  color: var(--editor-text-color);
}

.ws-mode-switch {
  display: inline-flex;
  align-items: center;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  overflow: hidden;
  flex-shrink: 0;
}

.ws-mode-btn {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 10px;
  border: none;
  background: transparent;
  color: var(--secondary-text);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
  line-height: 1.4;
}

.ws-mode-btn + .ws-mode-btn {
  border-left: 1px solid var(--border-color);
}

.ws-mode-btn:hover {
  color: var(--editor-text-color);
  background: var(--tree-hover);
}

.ws-mode-btn.active {
  color: var(--editor-text-color);
  background: var(--tree-hover);
}

.ws-live-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--status-success-fg);
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--status-success-fg) 25%, transparent);
}

.request-send-group {
  display: flex;
  align-items: stretch;
  gap: 6px;
  flex-shrink: 0;
}

.request-more-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 32px;
  height: var(--ui-control-height-main);
  padding: 0;
  border: 1px solid var(--border-color);
  border-radius: var(--ui-radius);
  background: var(--input-bg);
  color: var(--secondary-text);
  cursor: pointer;
  transition: color 0.12s, border-color 0.12s, background 0.12s;
}

.request-more-btn:hover {
  color: var(--editor-text-color);
  border-color: color-mix(in srgb, var(--border-color) 65%, var(--text-color));
  background: var(--tree-hover);
}
</style>
