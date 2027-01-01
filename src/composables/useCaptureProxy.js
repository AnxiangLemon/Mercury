import { ref, computed, onActivated, onDeactivated, onUnmounted, watch } from 'vue';
import {
  statusDotType, resourceIconMeta, formatDuration, formatClock, formatBytes,
  formatWsTime, wsFrameId, wsFramePreview,
} from '@/utils/sniff';
import { useSniffProxyControl } from './sniff/useSniffProxyControl';
import { useSniffList } from './sniff/useSniffList';
import { useSniffDetailParts } from './sniff/useSniffDetailParts';
import { useSniffDetailView } from './sniff/useSniffDetailView';
import { useSniffSideResize } from './sniff/useSniffSideResize';
import { useSniffSelection } from './sniff/useSniffSelection';
import { useSniffActions } from './sniff/useSniffActions';

/** Sniff 页的组合入口：各模块通过这里共享选中会话与页签状态。 */
export function useCaptureProxy({
  active = ref(true),
  mainRef,
  tableRef = ref(null),
  activeFilter = ref('all'),
  searchText = ref(''),
  onNavigate,
}) {
  const selected = ref(null);
  const suspended = ref(false);
  const visible = computed(() => active.value && !suspended.value);
  const selectedId = ref(null);
  const detailVisible = ref(false);
  const detailLoading = ref(false);

  const sideTab = ref('req'); // req | res | timing | rules | messages | sse | dissect
  const reqTab = ref('raw');
  const resTab = ref('raw');
  const reqViewMode = ref('text');
  const resViewMode = ref('text');

  /** WebSocket 消息面板 */
  const selectedWsIndex = ref(-1);
  const wsViewMode = ref('text');

  const control = useSniffProxyControl({ selectedId, applySessionBatch: (...args) => selection.applySessionBatch(...args) });
  const list = useSniffList({ searchText, tableRef, activeFilter });
  const parts = useSniffDetailParts({ selectedId });
  const view = useSniffDetailView({
    active: visible, running: control.isRunning,
    selected, getDetailPart: parts.getDetailPart, detailPartLoading: parts.detailPartLoading,
    selectedWsIndex, reqViewMode, resViewMode, detailPartKey: parts.detailPartKey,
    detailParts: parts.detailParts, ensureDetailPart: parts.ensureDetailPart, selectedId, sideTab,
    reqTab, resTab, wsViewMode, hasDetailPart: parts.hasDetailPart,
    clearDetailPart: parts.clearDetailPart, detailLoading,
  });
  const resize = useSniffSideResize({ detailVisible, mainRef });
  const selection = useSniffSelection({
    active: visible,
    sideTab, showDissectTab: view.showDissectTab, selectedId, detailVisible,
    selectedWsFrame: view.selectedWsFrame, selectedWsIndex,
    fetchCaptureDetail: parts.fetchCaptureDetail, selected, detailLoading, wsViewMode,
    detailParts: parts.detailParts, detailPartsLoading: parts.detailPartsLoading,
    reqBodyExpanded: view.reqBodyExpanded, resBodyExpanded: view.resBodyExpanded,
    syncBodyViewModes: view.syncBodyViewModes, resTab, showResRawTab: view.showResRawTab,
    initSideDetailWidth: resize.initSideDetailWidth, displaySessions: list.displaySessions,
    containsVisible: list.containsVisible,
  });
  // 保留会话、选区和用户设置。只释放可以从本地数据重新读取的派生缓存。
  let idleTimer;
  const detailDormant = ref(false);
  let released = null;
  const cancelRelease = () => clearTimeout(idleTimer);
  watch(visible, async (shown) => {
    cancelRelease();
    if (shown) {
      if (released?.part && released.id === selectedId.value) await parts.ensureDetailPart(released.part);
      if (!visible.value) return;
      detailDormant.value = false;
      released = null;
      return;
    }
    idleTimer = setTimeout(() => {
      const part = sideTab.value === 'req' ? 'req-body' : sideTab.value === 'res' ? 'resp-body' : '';
      detailDormant.value = true;
      released = { id: selectedId.value, part: part && parts.hasDetailPart(part) ? part : '' };
      parts.detailPartsLoading.value = {};
      parts.detailParts.value = {};
      view.releaseSse();
    }, 120000);
  });
  onDeactivated(() => { suspended.value = true; });
  onActivated(() => { suspended.value = false; });
  onUnmounted(cancelRelease);
  const actions = useSniffActions({
    selectedId, sessionMarks: list.sessionMarks, markRevision: list.markRevision,
    sessions: list.sessions, scheduleDissectDetailRefresh: selection.scheduleDissectDetailRefresh,
    selected, fetchCaptureDetail: parts.fetchCaptureDetail,
    onNavigate, searchText,
    closeDetail: selection.closeDetail, clearSessionMark: list.clearSessionMark,
    setSessionMark: list.setSessionMark, onRowClick: selection.onRowClick,
    refreshProxyStatus: control.refreshProxyStatus, displaySessions: list.displaySessions,
    isRunning: control.isRunning, snapshotFilteredKeys: list.snapshotFilteredKeys,
  });

  return {
    ...control,
    ...list,
    ...view,
    ...resize,
    ...selection,
    ...actions,
    detailVisible, detailLoading, detailDormant, selected, sideTab, reqTab, resTab, reqViewMode, resViewMode,
    selectedWsIndex, wsViewMode,
    statusDotType, resourceIconMeta, formatDuration, formatClock, formatBytes,
    formatWsTime, wsFrameId, wsFramePreview,
    reqBodySource: computed(() => selected.value ? view.resolveBodyText(selected.value, 'req') : ''),
    resBodySource: computed(() => selected.value ? view.resolveBodyText(selected.value, 'res') : ''),
  };
}
