<template>
  <div class="sniff-proxy">
    <HistoryControls ref="historyControls">
      <el-button size="small" class="sniff-workspace-toggle" @click="showWorkspaces(selected)">会话工作区</el-button>
      <el-button size="small" class="sniff-compare-toggle" :aria-pressed="compareMode" @click="toggleComparison">
        {{ compareMode ? '退出对比' : '会话对比' }}
      </el-button>
    </HistoryControls>
    <SniffWorkspaceDialog
      ref="workspaces"
      @locate="key => openSession(key.id, key)"
      @export-redacted="selection => harExport = { selection }"
    />
    <div v-if="compareMode" class="sniff-compare-hint" role="status">
      <span v-if="!baseline">点击列表首列的“设基准”，再选择另一条会话对比。</span>
      <template v-else>
        <strong>基准 #{{ baseline.number }}</strong>
        <span>{{ compareTarget ? '对照 #' + compareTarget.number : '点击其他会话的“对比”，可跨页选择。' }}</span>
        <el-button text size="small" @click="resetBaseline">更换基准</el-button>
        <el-button v-if="compareTarget && !comparison" text size="small" @click="closeComparison">取消读取</el-button>
      </template>
    </div>
    <SniffCompareDialog v-if="comparison" :comparison="comparison" @swap="swapBaseline" @close="closeComparison" />
    <SniffHarExportDialog
      v-if="harExport"
      :sessions="harExport"
      :selection="harExport.selection"
      @close="harExport = null"
    />
    <div v-if="searchTarget" class="sniff-search-return">
      <el-button link type="primary" size="small" @click="backToSearch">返回搜索结果</el-button>
      <span>#{{ searchTarget.seq }} · {{ searchTarget.label }}<template v-if="searchTarget.match.offset != null"> · 字节偏移 {{ searchTarget.match.offset }}</template></span>
      <span role="status">{{ searchPosition.message }}</span>
      <el-button link title="退出搜索定位，保留当前筛选" aria-label="退出搜索定位" @click="dismissSearch">
        <el-icon :size="14"><Close /></el-icon>
      </el-button>
    </div>
    <!-- 主区域：上列表 + 下详情（Reqable 上下布局） -->
    <div ref="mainRef" class="sniff-main">
      <div class="sniff-top-row" :class="{ 'list-full': !detailVisible }">
        <div class="sniff-list-panel">
          <span class="sniff-mark-revision" aria-hidden="true">{{ markRevision }}</span>
          <el-auto-resizer v-if="displaySessions.length > 0">
            <template #default="{ height, width }">
              <el-table-v2
                ref="tableRef"
                :class="compactTable(width) ? 'sniff-table sniff-table-v2 sniff-table-compact' : 'sniff-table sniff-table-v2'"
                fixed
                :columns="getTableColumns(width)"
                :data="displaySessions"
                :width="width"
                :height="height"
                :header-height="32"
                :row-height="34"
                :row-class="rowClassName"
                :row-event-handlers="proxyRowEventHandlers"
                row-key="id"
              />
            </template>
          </el-auto-resizer>
          <EmptyState
            v-else
            class="list-empty"
            :title="historyLoading ? '正在读取历史会话' : sessions.length || historyHost ? '没有匹配的会话' : '暂无 HTTP 流量'"
            :hint="historyLoading ? '' : sessions.length || historyHost ? '清空域名或列表筛选条件后重试' : '启动代理后访问网页，请求会显示在这里'"
          >
            <template #icon>
              <el-icon :size="20"><Connection /></el-icon>
            </template>
          </EmptyState>
        </div>

        <template v-if="detailVisible && selected">
          <div
            class="resize-bar resize-bar-v"
            title="拖动调整详情宽度"
            @mousedown="(e) => startResize(e, 'side')"
          />

          <div class="sniff-side-detail" :style="sideDetailStyle">
            <div class="sniff-side-header">
              <div class="sniff-side-title">
                <span class="sniff-session-no">#{{ sessionNo(selected) }}</span>
                <span class="method-chip" :class="String(selected.method || '').toLowerCase()">{{ selected.method }}</span>
                <span class="sniff-side-host" :title="selected.url || selected.host">
                  {{ selected.host || selected.url }}
                </span>
                <span v-if="detailLoading" class="detail-loading-hint">加载中…</span>
              </div>
              <div class="sniff-side-meta">
                <span
                  v-if="selected.statusCode || selected.error"
                  class="side-status"
                  :class="statusTone(selected)"
                  :title="selected.error || `HTTP ${selected.statusCode}`"
                >{{ selected.statusCode || '失败' }}</span>
                <span
                  v-if="selected.duration != null && selected.duration >= 0"
                  class="side-meta-item"
                  title="耗时"
                >{{ formatDuration(selected.duration) }}</span>
                <span v-if="selected.totalSize > 0" class="side-meta-item" title="大小">
                  {{ formatBytes(selected.totalSize) }}
                </span>
                <button type="button" class="detail-close-btn" title="加入工作区" aria-label="加入工作区" @click="showWorkspaces(selected)">
                  <el-icon :size="15"><FolderAdd /></el-icon>
                </button>
                <button type="button" class="detail-close-btn" title="关闭详情 (Esc)" @click="closeDetail">
                  <el-icon :size="15"><Close /></el-icon>
                </button>
              </div>
            </div>

            <div class="sniff-side-tabs" role="tablist" aria-label="请求响应视图">
              <button
                type="button"
                role="tab"
                class="sniff-side-tab"
                :class="{ active: sideTab === 'req' }"
                :aria-selected="sideTab === 'req'"
                @click="sideTab = 'req'"
              >请求</button>
              <button
                type="button"
                role="tab"
                class="sniff-side-tab"
                :class="{ active: sideTab === 'res' }"
                :aria-selected="sideTab === 'res'"
                @click="sideTab = 'res'"
              >响应</button>
              <button
                type="button"
                role="tab"
                class="sniff-side-tab"
                :class="{ active: sideTab === 'timing' }"
                :aria-selected="sideTab === 'timing'"
                @click="sideTab = 'timing'"
              >耗时</button>
              <button
                v-if="isWsSession"
                type="button"
                role="tab"
                class="sniff-side-tab"
                :class="{ active: sideTab === 'messages' }"
                :aria-selected="sideTab === 'messages'"
                @click="sideTab = 'messages'"
              >
                消息<span class="side-tab-count">{{ wsMessages.length }}</span>
              </button>
              <button
                v-if="isSseSession"
                type="button"
                role="tab"
                class="sniff-side-tab"
                :class="{ active: sideTab === 'sse' }"
                :aria-selected="sideTab === 'sse'"
                @click="sideTab = 'sse'"
              >
                事件<span class="side-tab-count">{{ sseCount }}</span>
              </button>
              <button
                type="button"
                role="tab"
                class="sniff-side-tab"
                :class="{ active: sideTab === 'rules' }"
                :aria-selected="sideTab === 'rules'"
                @click="sideTab = 'rules'"
              >规则</button>
              <button
                v-if="showDissectTab"
                type="button"
                role="tab"
                class="sniff-side-tab"
                :class="{ active: sideTab === 'dissect' }"
                :aria-selected="sideTab === 'dissect'"
                @click="sideTab = 'dissect'"
              >解析</button>
              <div v-if="showPaneCopy" class="pane-actions">
                <button
                  type="button"
                  class="side-icon-btn"
                  title="复制"
                  aria-label="复制"
                  @click="copyPane(sideTab === 'req' ? reqPaneCopyText : resPaneCopyText)"
                >
                  <el-icon :size="15"><CopyDocument /></el-icon>
                </button>
              </div>
            </div>

            <div
              class="sniff-side-body"
              :class="{
                'has-body-view-mode':
                  (sideTab === 'req' && reqTab === 'body') ||
                  (sideTab === 'res' && resTab === 'body') ||
                  sideTab === 'messages',
              }"
            >
              <SniffWaterfall v-if="sideTab === 'timing'" :session="selected" :loading="detailLoading"
                @analyze="proxy.openDiagnostics(selected)" />
              <SniffRuleTrace
                v-else-if="sideTab === 'rules'"
                :key="selected.id"
                :trace="selected.ruleTrace"
                :loading="detailLoading"
              />
              <HttpDissectSidePanel
                v-else-if="sideTab === 'dissect'"
                :frames="dissectFrames"
                :dissector-id="selected?.dissectorId || ''"
              />

              <SseTimeline
                v-else-if="sideTab === 'sse'"
                :key="selected.id"
                v-model:paused="ssePaused"
                :session="selected"
                :stats="sseStats"
                :events="sseEvents"
                :count="sseCount"
                :discarded="sseDiscarded"
                :loading="detailLoading || sseBodyLoading"
                :error="sseError"
              />

              <template v-else-if="sideTab === 'req'">
                <HttpBodyReader v-if="reqTab === 'body'" :text="reqBodySource" v-model:mode="reqViewMode"
                  :search-range="searchPosition.range"
                  :key="selected.id" :dormant="detailDormant"
                  :hex="reqHexFlow?.hex || ''" :loading="detailLoading || reqHexLoading || reqBodyLoading"
                  :note="reqHexFlow?.note || ''" :truncated="!!selected?.requestBodyTruncated"
                  :preview="reqBodyPreview" :body-size="selected?.requestSize || 0"
                  @load="loadFullBody('req')">
                  <template #tabs>
                    <div class="side-sub-tabs" role="tablist" aria-label="请求详情">
                      <button
                        v-for="tab in reqSubTabs"
                        :key="tab.value"
                        type="button"
                        role="tab"
                        class="side-sub-tab"
                        :class="{ active: reqTab === tab.value }"
                        :aria-selected="reqTab === tab.value"
                        @click="reqTab = tab.value"
                      >
                        {{ tab.label }}<span v-if="tab.count" class="side-tab-count">{{ tab.count }}</span>
                      </button>
                    </div>
                  </template>
                  <template v-if="bodyIncompleteHint" #banner>
                    <div class="body-incomplete-banner" :title="bodyIncompleteHint">
                      {{ bodyIncompleteHint }} · 半包无法完整解析
                    </div>
                  </template>
                  <template v-else-if="clMismatchHint" #banner>
                    <div class="body-incomplete-banner" :title="clMismatchHint">{{ clMismatchHint }}</div>
                  </template>
                  <template v-else-if="selected?.requestBodyDecodeFailed" #banner>
                    <div class="body-incomplete-banner" role="status">请求体解压失败，当前显示原始字节。</div>
                  </template>
                </HttpBodyReader>
                <template v-else>
                  <div class="side-sub-tabs-row">
                    <div class="side-sub-tabs" role="tablist" aria-label="请求详情">
                      <button
                        v-for="tab in reqSubTabs"
                        :key="tab.value"
                        type="button"
                        role="tab"
                        class="side-sub-tab"
                        :class="{ active: reqTab === tab.value }"
                        :aria-selected="reqTab === tab.value"
                        @click="reqTab = tab.value"
                      >
                        {{ tab.label }}<span v-if="tab.count" class="side-tab-count">{{ tab.count }}</span>
                      </button>
                    </div>
                  </div>
                  <div v-if="bodyIncompleteHint" class="body-incomplete-banner" :title="bodyIncompleteHint">
                    {{ bodyIncompleteHint }} · 半包无法完整解析
                  </div>
                  <div v-else-if="clMismatchHint" class="body-incomplete-banner" :title="clMismatchHint">
                    {{ clMismatchHint }}
                  </div>
                  <div v-else-if="selected?.requestBodyDecodeFailed" class="body-incomplete-banner" role="status">
                    请求体解压失败，当前显示原始字节。
                  </div>
                  <div v-if="selected?.requestBodyTruncated" class="body-incomplete-banner">
                    请求体未能完整捕获，仅显示已保留部分。
                  </div>
                  <div
                    v-if="reqTab === 'params' && reqBodyPreview"
                    class="body-incomplete-banner body-preview-banner"
                    role="status"
                  >
                    <span>请求体较大，参数当前仅从预览片段解析。</span>
                    <el-button
                      text
                      size="small"
                      type="primary"
                      :loading="reqBodyLoading"
                      @click="loadFullBody('req')"
                    >
                      {{ selected?.requestBodyTruncated ? '加载已保留部分' : '加载完整正文' }}
                    </el-button>
                  </div>
                  <div class="pane-scroll">
                    <pre v-if="reqTab === 'overview'" class="code-block"><SearchMarkedText :text="overviewRequest" :range="searchPosition.range" /></pre>
                    <el-table
                      v-else-if="reqTab === 'params'"
                      :data="reqParams"
                      size="small"
                      border
                      height="100%"
                      class="sniff-kv-table"
                      table-layout="fixed"
                      scrollbar-always-on
                    >
                      <el-table-column prop="key" label="参数" min-width="100" width="120" />
                      <el-table-column prop="value" label="值" min-width="120" show-overflow-tooltip />
                    </el-table>
                    <pre v-else-if="reqRawLoading" class="code-block">加载中…</pre>
                    <pre v-else class="code-block"><SearchMarkedText :text="reqPaneContent" :range="searchPosition.range" /></pre>
                  </div>
                </template>
              </template>

              <template v-else-if="sideTab === 'res'">
                <HttpBodyReader v-if="resTab === 'body'" :text="resBodySource" v-model:mode="resViewMode"
                  :search-range="searchPosition.range"
                  :key="selected.id" :dormant="detailDormant"
                  :hex="resHexFlow?.hex || ''" :loading="detailLoading || resHexLoading || resBodyLoading"
                  :note="resHexFlow?.note || ''" :truncated="!!selected?.responseBodyTruncated"
                  :preview="resBodyPreview" :body-size="selected?.responseSize || 0"
                  @load="loadFullBody('res')">
                  <template v-if="selected?.responseBodyDecodeFailed" #banner>
                    <div class="body-incomplete-banner" role="status">响应体解压失败，当前显示原始字节。</div>
                  </template>
                  <template v-if="resSubTabs.length" #tabs>
                    <div class="side-sub-tabs" role="tablist" aria-label="响应详情">
                      <button
                        v-for="tab in resSubTabs"
                        :key="tab.value"
                        type="button"
                        role="tab"
                        class="side-sub-tab"
                        :class="{ active: resTab === tab.value }"
                        :aria-selected="resTab === tab.value"
                        @click="resTab = tab.value"
                      >
                        {{ tab.label }}
                      </button>
                    </div>
                  </template>
                </HttpBodyReader>
                <template v-else>
                  <div v-if="resSubTabs.length" class="side-sub-tabs-row">
                    <div class="side-sub-tabs" role="tablist" aria-label="响应详情">
                      <button
                        v-for="tab in resSubTabs"
                        :key="tab.value"
                        type="button"
                        role="tab"
                        class="side-sub-tab"
                        :class="{ active: resTab === tab.value }"
                        :aria-selected="resTab === tab.value"
                        @click="resTab = tab.value"
                      >
                        {{ tab.label }}
                      </button>
                    </div>
                  </div>
                  <div v-if="selected?.responseBodyTruncated" class="body-incomplete-banner">
                    响应体未能完整捕获，仅显示已保留部分。
                  </div>
                  <div v-else-if="selected?.responseBodyDecodeFailed" class="body-incomplete-banner" role="status">
                    响应体解压失败，当前显示原始字节。
                  </div>
                  <div class="pane-scroll">
                    <pre v-if="resRawLoading" class="code-block">加载中…</pre>
                    <pre v-else class="code-block"><SearchMarkedText :text="resPaneContent" :range="searchPosition.range" /></pre>
                  </div>
                </template>
              </template>

              <template v-else-if="sideTab === 'messages'">
                <div class="ws-messages-layout">
                  <div class="ws-msg-list" @mouseover="stripWsTitleAttrs">
                    <div
                      v-for="(fr, idx) in wsMessages"
                      :key="wsFrameId(fr, Number(idx))"
                      class="ws-msg-row"
                      :class="{ active: selectedWsIndex === idx, out: fr.fromClient, in: !fr.fromClient }"
                      @click="selectWsFrame(idx)"
                    >
                      <span class="ws-id">#{{ wsFrameId(fr, Number(idx)) }}</span>
                      <span class="ws-dir">{{ fr.fromClient ? '↑' : '↓' }}</span>
                      <span class="ws-time">{{ formatWsTime(fr.timestamp) }}</span>
                      <span class="ws-size">{{ formatBytes(fr.size) }}</span>
                      <span class="ws-preview">{{ wsFramePreview(fr) }}</span>
                    </div>
                    <div v-if="!wsMessages.length" class="hex-flow-note">
                      {{ detailLoading ? '加载中…' : selected.wsMessageCount ? '没有保留的消息正文' : '暂无 WebSocket 消息' }}
                    </div>
                  </div>
                  <div class="ws-msg-detail">
                    <div class="ws-msg-meta ws-msg-counts">
                      <span>收发 {{ selected.wsMessageCount || 0 }}</span>
                      <span>保留 {{ selected.wsRetainedCount ?? wsMessages.length }}</span>
                      <span>截断 {{ selected.wsTruncatedCount || 0 }}</span>
                      <span>未保存 {{ selected.wsDroppedCount || 0 }}</span>
                    </div>
                    <div v-if="wsReadFailed" class="body-incomplete-banner" role="status">
                      消息更新失败
                      <el-button link type="primary" size="small" @click="retryWsDetail">重试</el-button>
                    </div>
                    <div v-if="selectedWsFrame" class="ws-msg-meta">
                      #{{ wsFrameId(selectedWsFrame, selectedWsIndex) }}
                      · {{ selectedWsFrame.fromClient ? '发送' : '接收' }}
                      · {{ formatWsTime(selectedWsFrame.timestamp) }}
                      · {{ formatBytes(selectedWsFrame.size) }}
                    </div>
                    <div v-if="selectedWsFrame?.truncated" class="body-incomplete-banner" role="status">
                      正文已截断，仅保留部分内容
                    </div>
                    <div v-if="wsViewMode === 'hex'" class="hex-flow">
                      <span v-if="selectedWsHexDisplay" class="hex-flow-text"><SearchMarkedText :text="selectedWsHexDisplay" :range="searchPosition.range" /></span>
                      <div v-else-if="wsHexLoading" class="hex-flow-note">加载中…</div>
                      <div v-else class="hex-flow-note">无 Hex 数据</div>
                    </div>
                    <pre v-else class="code-block"><SearchMarkedText :text="selectedWsText || (selectedWsFrame ? '' : '选择一条消息')" :range="searchPosition.range" /></pre>
                  </div>
                </div>
                <div class="body-view-mode">
                  <el-radio-group v-model="wsViewMode" size="small" class="view-mode-group">
                    <el-radio-button value="text">Text</el-radio-button>
                    <el-radio-button value="hex">Hex</el-radio-button>
                  </el-radio-group>
                </div>
              </template>
            </div>
          </div>
        </template>
      </div>
    </div>

    <ContextMenu
      ref="contextMenuRef"
      :menu-items="contextMenuItems"
      @select="handleContextAction($event, showWorkspaces)"
    />
  </div>
</template>

<script setup>
import { ref, watch, computed, h, nextTick, onMounted, onUnmounted, onActivated, onDeactivated } from 'vue';
import { Close, CopyDocument, Connection, Grid, FolderAdd } from '@element-plus/icons-vue';
import { historyHost, historyLoading } from '@/composables/useSniffSessions';
import { useCaptureProxy } from '@/composables/useCaptureProxy';
import { useSniffCompare } from '@/composables/sniff/useSniffCompare';
import { sameSniffSession } from '@/utils/sniffTraffic';
import { GetCaptureSummary } from '@/desktop/api';
import { toastWarning } from '@/utils/notification';
import SniffCompareDialog from './SniffCompareDialog.vue';
import SniffHarExportDialog from './SniffHarExportDialog.vue';
import SniffWorkspaceDialog from './SniffWorkspaceDialog.vue';
import { useSniffSearchNavigation } from '@/composables/sniff/useSniffSearchNavigation';
import HistoryControls from '../HistoryControls.vue';
import SseTimeline from './SseTimeline.vue';
import HttpDissectSidePanel from './HttpDissectSidePanel.vue';
import SniffWaterfall from './SniffWaterfall.vue';
import SniffRuleTrace from './SniffRuleTrace.vue';
import HttpBodyReader from './HttpBodyReader.vue';
import SearchMarkedText from './SearchMarkedText.vue';
import ContextMenu from '../ContextMenu.vue';
import EmptyState from '@/components/ui/EmptyState.vue'
import './capture-common.css';
import './capture-proxy.css';

const props = defineProps({
  active: { type: Boolean, default: true },
  activeFilter: { type: String, default: undefined },
  searchText: { type: String, default: undefined },
});

const emit = defineEmits([
  'update:running',
  'update:transparentRunning',
  'update:transparentMode',
  'update:activeFilter',
  'update:searchText',
  'return-search',
  'navigate',
]);

const tableRef = ref(null);
const mainRef = ref(null);
const historyControls = ref(null);
const workspaces = ref(null);
const contextMenuRef = ref(null);
const { compareMode, baseline, compareTarget, comparison, pickComparison, swapBaseline,
  closeComparison, resetBaseline, toggleComparison } = useSniffCompare();
watch(() => props.active, active => {
  if (active) return;
  closeComparison();
  harExport.value = null;
  workspaces.value?.close();
});

const localActiveFilter = ref('all');
const localSearchText = ref('');

const boundActiveFilter = computed({
  get() {
    return props.activeFilter !== undefined ? props.activeFilter : localActiveFilter.value;
  },
  set(v) {
    if (props.activeFilter !== undefined) emit('update:activeFilter', v);
    else localActiveFilter.value = v;
  },
});

const boundSearchText = computed({
  get() {
    return props.searchText !== undefined ? props.searchText : localSearchText.value;
  },
  set(v) {
    if (props.searchText !== undefined) emit('update:searchText', v);
    else localSearchText.value = v;
  },
});

const proxy = useCaptureProxy({
  active: computed(() => props.active),
  mainRef,
  tableRef,
  activeFilter: boundActiveFilter,
  searchText: boundSearchText,
  onNavigate: (componentName) => emit('navigate', componentName),
});
const { searchTarget, searchPosition, openSearchMatch, returnToSearch, dismissSearch } =
  useSniffSearchNavigation(proxy, { activeFilter: boundActiveFilter, searchText: boundSearchText, mainRef, historyControls });

const {
  isRunning,
  transparentRunning,
  transparentMode,
  transparentBusy,
  captureWarning,
  canRetrySystemProxyRestore,
  restoreBusy,
  retrySystemProxyRestore,
  displayPort,
  displayHost,
  displayAddr,
  listenHost,
  portDraft,
  addrDraft,
  applyPort,
  applyAddr,
  sslEnabled,
  sslTooltip,
  onSslClick,
  certStatus,
  globalRedirectStatus,
  installCert,
  regenerateCert,
  openCertDir,
  startCapture,
  stopCapture,
  startTransparentCapture,
  stopTransparentCapture,
  httpAutoDissect,
  httpDissectBusy,
  persistBodies,
  onPersistBodiesToggle,
  setHTTPAutoDissectEnabled,
  runHTTPDissect,
  batchHTTPDissect,
  runDiagnose,
  clearData,
  exportSniffSessions,
  exportFilteredSessions,
  exportSniffHAR,
  harExport,
  importSniffSessions,
  sessions,
  sideDetailStyle,
  detailVisible,
  detailLoading,
  detailDormant,
  displaySessions,
  filterCounts,
  followTail,
  paused,
  toggleFollow,
  togglePause,
  revealSession,
  onRowClick,
  rowClassName,
  rowEventHandlers,
  markRevision,
  contextMenuItems,
  handleContextAction,
  onRowContextMenu,
  statusDotType,
  sessionNo,
  resourceIconMeta,
  formatDuration,
  formatClock,
  formatBytes,
  formatWsTime,
  wsFrameId,
  wsFramePreview,
  selected,
  closeDetail,
  startResize,
  sideTab,
  showDissectTab,
  reqTab,
  reqParams,
  resTab,
  reqViewMode,
  resViewMode,
  dissectFrames,
  copyPane,
  overviewRequest,
  bodyIncompleteHint,
  clMismatchHint,
  reqHexFlow,
  resHexFlow,
  reqRawLoading,
  resRawLoading,
  reqHexLoading,
  resHexLoading,
  wsHexLoading,
  reqPaneContent,
  resPaneContent,
  reqBodySource,
  resBodySource,
  reqBodyPreview,
  resBodyPreview,
  reqBodyLoading,
  resBodyLoading,
  loadFullBody,
  reqPaneCopyText,
  resPaneCopyText,
  showResRawTab,
  showResBodyTab,
  isWsSession,
  isSseSession,
  sseEvents,
  sseStats,
  ssePaused,
  sseCount,
  sseDiscarded,
  sseBodyLoading,
  sseError,
  wsMessages,
  wsReadFailed,
  retryWsDetail,
  selectedWsIndex,
  selectedWsFrame,
  selectedWsText,
  selectedWsHexDisplay,
  wsViewMode,
  selectWsFrame,
  initSniffView,
  resumeSniffView,
  initSideDetailWidth,
  onGlobalKeydown,
  stopAutoRefresh,
  onResizeEnd,
  refreshProxyStatus,
} = proxy;

const reqSubTabs = computed(() => [
  { value: 'overview', label: '总览' },
  { value: 'raw', label: '原始' },
  { value: 'params', label: '参数', count: reqParams.value.length },
  { value: 'body', label: '请求体' },
]);

const resSubTabs = computed(() => {
  const tabs = [];
  if (showResRawTab.value) tabs.push({ value: 'raw', label: '原始' });
  if (showResBodyTab.value) tabs.push({ value: 'body', label: '响应体' });
  return tabs;
});

const showPaneCopy = computed(
  () =>
    (sideTab.value === 'req' && reqTab.value !== 'body') ||
    (sideTab.value === 'res' && resTab.value !== 'body'),
);

const PROXY_TABLE_SCROLLBAR = 8;
const COMPARE_COLUMN_WIDTH = 68;
const compactTable = width => width < 640 + (compareMode.value ? COMPARE_COLUMN_WIDTH : 0);

/** 去掉 WS 行上可能残留的 title，避免二进制正文弹出系统悬浮预览 */
function stripWsTitleAttrs(e) {
  let el = e?.target;
  const root = e?.currentTarget;
  while (el && el !== root) {
    if (el.nodeType === 1 && el.hasAttribute?.('title')) {
      el.removeAttribute('title');
    }
    el = el.parentElement;
  }
}

function dissectTagNodes(rowData) {
  const label = String(rowData.dissectLabel || '').trim();
  const cmd = String(rowData.dissectCmd || '').trim();
  const st = String(rowData.dissectStatus || '');
  const tip = [label, cmd && `指令 ${cmd}`, rowData.dissectSummary].filter(Boolean).join(' · ');
  const nodes = [];

  if (st === 'pending') {
    nodes.push(h('span', { class: 'url-dissect-tag is-pending', title: '解析中' }, '解析中'));
    return nodes;
  }
  if (st === 'error') {
    nodes.push(h('span', { class: 'url-dissect-tag is-error', title: tip || '解析失败' }, '失败'));
    return nodes;
  }
  // 标签与指令由所选解析器提供。
  if (label) {
    nodes.push(h('span', { class: 'url-dissect-tag is-label', title: tip || label }, label));
  }
  if (cmd && cmd !== label) {
    nodes.push(h('span', { class: 'url-dissect-tag is-cmd', title: tip || `指令 ${cmd}` }, cmd));
  }
  // 已解析但无业务名时仍给可见标记，避免一键解析后“像没打上”
  if (!nodes.length && st === 'parsed') {
    nodes.push(h('span', { class: 'url-dissect-tag is-label', title: tip || '已解析' }, '已解析'));
  }
  return nodes;
}

function statusTone(rowData) {
  const code = Number(rowData?.statusCode) || 0;
  if (rowData?.error || (code === 0 && rowData?.method !== 'CONNECT')) return 'is-error';
  if (code >= 500) return 'is-5xx';
  if (code >= 400) return 'is-4xx';
  if (code >= 300) return 'is-3xx';
  if (code >= 200) return 'is-2xx';
  return 'is-none';
}

function statusCell(rowData) {
  const code = Number(rowData.statusCode) || 0;
  const tone = statusTone(rowData);
  const text = code > 0 ? String(code) : tone === 'is-error' ? '失败' : '-';
  return h(
    'span',
    {
      class: ['status-cell', tone],
      title: rowData.error || (code ? `HTTP ${code}` : '无响应状态'),
    },
    text,
  );
}

/** @returns {import('element-plus').Column[]} */
function getTableColumns(width) {
  // 详情占据一半窗口时先收紧间距，宽度再不足就横向滚动，避免把数值和单位挤出行高。
  const sizes = compactTable(width)
    ? { seq: 68, icon: 36, status: 44, method: 60, time: 74, duration: 64, size: 70 }
    : { seq: 68, icon: 40, status: 56, method: 68, time: 88, duration: 70, size: 84 };
  const fixedWidth = Object.values(sizes).reduce((sum, value) => sum + value, 0)
    + (compareMode.value ? COMPARE_COLUMN_WIDTH : 0);
  const urlWidth = Math.max(90, width - PROXY_TABLE_SCROLLBAR - fixedWidth);

  return [
    ...(compareMode.value ? [{
      key: 'compare',
      title: '对比',
      width: COMPARE_COLUMN_WIDTH,
      cellRenderer: ({ rowData }) => {
        const chosen = baseline.value?.id === rowData.id;
        const label = chosen ? '取消' : baseline.value ? '对比' : '设基准';
        const number = sessionNo(rowData);
        return h('button', {
          type: 'button', class: 'sniff-compare-pick', disabled: !!compareTarget.value,
          'aria-label': (chosen ? '取消基准' : label) + ' #' + number,
          onClick: event => { event.stopPropagation(); pickComparison(rowData, number); },
        }, label);
      },
    }] : []),
    {
      key: 'seq',
      title: 'ID',
      width: sizes.seq,
      align: 'left',
      class: 'col-seq',
      headerClass: 'col-seq',
      cellRenderer: ({ rowData }) => {
        const number = String(sessionNo(rowData));
        return h('span', { class: 'seq-cell', title: '会话序号 #' + number }, [
          h('span', { class: ['row-dot', statusDotType(rowData)] }),
          h('span', { class: 'seq-no' }, number),
        ]);
      },
    },
    {
      key: 'icon',
      title: '图标',
      width: sizes.icon,
      align: 'center',
      class: 'col-icon',
      headerClass: 'col-icon',
      headerCellRenderer: () =>
        h('div', { class: 'sniff-col-header-icon', title: '图标' }, [
          h(Grid, { class: 'sniff-col-header-icon-svg' }),
        ]),
      cellRenderer: ({ rowData }) => {
        const icon = resourceIconMeta(rowData);
        return h(
          'span',
          { class: ['res-icon', `res-${icon.type}`], title: icon.title },
          icon.label,
        );
      },
    },
    {
      key: 'status',
      title: '状态',
      width: sizes.status,
      align: 'center',
      cellRenderer: ({ rowData }) => statusCell(rowData),
    },
    {
      key: 'method',
      title: '方式',
      width: sizes.method,
      cellRenderer: ({ rowData }) =>
        h(
          'span',
          { class: ['method-tag', String(rowData.method || '').toLowerCase()], title: rowData.method },
          rowData.method || '',
        ),
    },
    {
      key: 'url',
      title: 'URL',
      width: urlWidth,
      cellRenderer: ({ rowData }) => {
        const dissectNodes = dissectTagNodes(rowData);
        const host = rowData.host || '';
        const path = rowData.path || '/';
        return h('div', { class: 'url-cell' }, [
          h('span', { class: 'url-cell-text', title: rowData.url || '' }, [
            host ? h('span', { class: 'url-host' }, host) : null,
            h('span', { class: 'url-path' }, path),
          ]),
          dissectNodes.length
            ? h('span', { class: 'url-dissect-tags' }, dissectNodes)
            : null,
        ]);
      },
    },
    {
      key: 'time',
      align: 'right',
      title: '时间',
      width: sizes.time,
      cellRenderer: ({ rowData }) =>
        h('span', { class: 'cell-time' }, formatClock(rowData.timestamp)),
    },
    {
      key: 'duration',
      title: '耗时',
      width: sizes.duration,
      align: 'right',
      cellRenderer: ({ rowData }) => {
        const text = formatDuration(rowData.duration);
        return h('span', { class: 'cell-number', title: text }, text);
      },
    },
    {
      key: 'size',
      title: '大小',
      width: sizes.size,
      align: 'right',
      cellRenderer: ({ rowData }) => {
        const bytes = formatBytes(rowData.totalSize);
        if (rowData.protocol === 'WebSocket' && rowData.wsMessageCount) {
          const frames = `${rowData.wsMessageCount}帧`;
          return h('span', { class: 'cell-number', title: `${frames} · ${bytes}` }, frames);
        }
        return h('span', { class: 'cell-number', title: bytes }, bytes);
      },
    },
  ];
}

let navigationToken = 0;
const proxyRowEventHandlers = {
  onClick: (params) => {
    if (!params.event?.target?.closest?.('button')) {
      navigationToken++;
      dismissSearch();
    }
    rowEventHandlers.onClick(params);
  },
  onContextmenu: ({ rowData, event }) => {
    if (!event) return;
    event.preventDefault();
    onRowContextMenu(rowData, null, event);
    contextMenuRef.value?.open(event);
  },
};

watch(isRunning, (running) => emit('update:running', running), { immediate: true });
watch(
  transparentRunning,
  (running) => emit('update:transparentRunning', running),
  { immediate: true },
);
watch(
  transparentMode,
  (mode) => emit('update:transparentMode', mode),
  { immediate: true },
);

const setPortDraft = (v) => {
  const n = Number(v);
  if (Number.isFinite(n)) portDraft.value = n;
};
const setAddrDraft = (v) => {
  addrDraft.value = String(v ?? '');
};

async function backToSearch() {
  if (await returnToSearch()) emit('return-search');
}

function showWorkspaces(session) {
  workspaces.value?.open(displaySessions.value, session);
}

/** 外部跳转先等历史同步完成，避免初始化的第一页覆盖要定位的旧会话。 */
async function openSession(id, key = null) {
  const generation = pageGeneration;
  const token = ++navigationToken;
  const current = () => token === navigationToken && generation === pageGeneration && props.active;
  await viewReady;
  if (!current()) return;
  const latest = key ? await GetCaptureSummary(id).catch(() => null) : null;
  if (!current()) return;
  if (key && !sameSniffSession(key, latest)) {
    toastWarning('原会话已被清理或替换，请刷新抓包摘要');
    return;
  }
  dismissSearch();
  proxy.prepareSessionFilters(latest);
  await nextTick();
  if (!current()) return;
  const row = await revealSession(id, current, latest?.host);
  if (!current()) return;
  if (key && !sameSniffSession(key, row)) {
    toastWarning('此会话暂时无法定位，请刷新抓包摘要');
    return;
  }
  if (row && await onRowClick(row, { key, current }) === false && current()) {
    toastWarning('原会话已被清理或替换，请刷新抓包摘要');
  }
}

defineExpose({
  openSession,
  openSearchMatch(hit) {
    navigationToken++;
    return openSearchMatch(hit);
  },
  startCapture,
  stopCapture,
  startTransparentCapture,
  stopTransparentCapture,
  isRunning,
  transparentRunning,
  transparentMode,
  transparentBusy,
  captureWarning,
  canRetrySystemProxyRestore,
  restoreBusy,
  retrySystemProxyRestore,
  displayPort,
  displayHost,
  displayAddr,
  listenHost,
  portDraft,
  addrDraft,
  setPortDraft,
  setAddrDraft,
  applyPort,
  applyAddr,
  sslEnabled,
  sslTooltip,
  onSslClick,
  installCert,
  regenerateCert,
  openCertDir,
  runDiagnose,
  clearData,
  exportSniffSessions,
  exportFilteredSessions,
  exportSniffHAR,
  importSniffSessions,
  httpAutoDissect,
  httpDissectBusy,
  persistBodies,
  onPersistBodiesToggle,
  filterCounts,
  followTail,
  paused,
  toggleFollow,
  togglePause,
  setHTTPAutoDissectEnabled,
  runHTTPDissect,
  batchHTTPDissect,
  certStatus,
  globalRedirectStatus,
  refreshProxyStatus,
});

// 初次挂载也会触发 onActivated，首次历史只加载一次。
let pageGeneration = 0;
let viewReady = Promise.resolve();
function handleProxyKeydown(event) {
  if (!workspaces.value?.visible && !comparison.value && !harExport.value &&
      !event.target?.closest?.('.request-compare, .sniff-har-dialog, .sniff-workspaces, .capture-tasks-dialog')) {
    onGlobalKeydown(event);
  }
}
onMounted(async () => {
  const generation = pageGeneration;
  requestAnimationFrame(initSideDetailWidth);
  window.addEventListener('resize', initSideDetailWidth);
  window.addEventListener('keydown', handleProxyKeydown);
  viewReady = initSniffView(() => generation === pageGeneration);
  await viewReady;
});

onActivated(async () => {
  if (!pageGeneration) return;
  const generation = ++pageGeneration;
  viewReady = resumeSniffView(() => generation === pageGeneration);
  await viewReady;
});

onDeactivated(() => {
  pageGeneration++;
  closeComparison();
  harExport.value = null;
  workspaces.value?.close();
  stopAutoRefresh();
});

onUnmounted(() => {
  pageGeneration++;
  stopAutoRefresh();
  window.removeEventListener('resize', initSideDetailWidth);
  window.removeEventListener('keydown', handleProxyKeydown);
  onResizeEnd();
});
</script>

<style>
.sniff-compare-hint {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 10px;
  align-items: center;
  padding: 4px 10px;
  font-size: 12px;
  color: var(--primary-text-color);
  background: var(--primary-muted-bg);
}

.sniff-compare-pick {
  padding: 2px 5px;
  color: var(--primary-text-color);
  background: var(--primary-muted-bg);
  border: 1px solid var(--primary-muted-border);
  border-radius: 4px;
  cursor: pointer;
  font-size: 12px;
  white-space: nowrap;
}

.sniff-compare-pick:hover { background: var(--primary-muted-bg-strong); }
.sniff-compare-pick:disabled { opacity: 0.55; cursor: wait; }

.sniff-search-return {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0 12px;
  padding: 4px 12px;
  color: var(--secondary-text);
  font-size: 12px;
  border-bottom: 1px solid var(--divider-color);
}

.sniff-search-return [role="status"] {
  color: var(--status-warning-fg);
  margin-right: auto;
}

.diagnose-message-box .el-message-box__message,
.sniff-start-guide .el-message-box__message {
  white-space: pre-line;
  line-height: 1.6;
}

.sniff-mark-revision {
  display: none;
}
</style>
