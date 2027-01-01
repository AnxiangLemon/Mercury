import { h, ref, shallowRef } from 'vue';
import { showNotification, toastWarning, toastInfo, toastError } from '@/utils/notification';
import { STATUS_TYPE, setAppStatus, setLoadingProgress } from '@/composables/appStatus';
import { confirmDialog } from '@/utils/confirm';
import { copyText } from '@/utils/cryptUtils';
import { Events } from '@/desktop/runtime';
import * as GoApp from '@/desktop/api';
import { loadSniffSessionsFromBackend, clearSniffSessions, removeSniffSession, historyHasMore, patchLoadedSniffSession } from '@/composables/useSniffSessions';
import { openSessionInRequest } from '@/composables/useRequestNavigation';
import { bypassSslHost, openSniffSettings } from '@/composables/useSniffSettings';
import { openProtoEditor } from '@/composables/useProtoEditor';
import { COMPONENTS } from '@/constants';
import { requestCommandTarget } from '@/composables/useCommandPalette';
import { sameSniffSession, sniffSessionKey } from '@/utils/sniffTraffic';
import { formatHexBytes, payloadBytes } from '@/utils/codecBytes';
import { bytesToBase64 } from '@/utils/responseFormat';
import { redactRequestData } from '@/utils/shareRedaction';

const CAPTURE_MARK_COLORS = [
  { key: 'red', label: '红色', swatch: '#e53935' },
  { key: 'yellow', label: '黄色', swatch: '#f9a825' },
  { key: 'green', label: '绿色', swatch: '#43a047' },
  { key: 'blue', label: '蓝色', swatch: '#1e88e5' },
  { key: 'cyan', label: '青色', swatch: '#00acc1' },
  { key: 'line', label: '划线', swatch: '#9e9e9e' },
];

/** 会话操作：右键菜单、解析、导入导出与清空。 */
export function useSniffActions({
  selectedId, sessionMarks, markRevision, sessions, scheduleDissectDetailRefresh, selected,
  fetchCaptureDetail, onNavigate, searchText, closeDetail,
  clearSessionMark, setSessionMark, onRowClick, refreshProxyStatus, displaySessions, isRunning, snapshotFilteredKeys,
}) {
  const httpDissectBusy = ref(false);
  const harExport = shallowRef(null);

  const contextSession = ref(null);

  const rowClassName = ({ rowData }) => {
    const classes = [];
    if (selectedId.value && rowData?.id === selectedId.value) classes.push('sniff-row-active');
    const mark = sessionMarks.value[rowData?.id];
    if (mark) classes.push(`row-mark-${mark}`);
    // 依赖 markRevision，保证高亮切换后虚拟表刷新 class
    void markRevision.value;
    return classes.join(' ');
  };

  const contextMenuItems = ref([]);

  function openDiagnostics(session) {
    if (!session?.id || typeof onNavigate !== 'function') return;
    requestCommandTarget(COMPONENTS.DIAGNOSTICS, { source: 'sniff', session: sniffSessionKey(session) });
    onNavigate(COMPONENTS.DIAGNOSTICS);
  }

  function buildContextMenuItems(session) {
    const mark = session ? sessionMarks.value[session.id] : null;
    const items = [
      { label: '打开到 Client', action: 'openInRequest' },
      { label: '在 Diagnostics 中分析', action: 'diagnostics' },
      { label: '加入工作区…', action: 'workspace' },
      { label: '编辑 Protobuf 并重放', action: 'editProto' },
      { label: '用解析器解析', action: 'httpDissect' },
      { label: '复制 URL', action: 'copyUrl' },
      { label: '复制脱敏 URL…', action: 'copyRedactedUrl' },
      { label: '导出此会话的脱敏 HAR…', action: 'redactedHar' },
      { label: '只看此 Host', action: 'filterHost' },
      { label: '不再解密此 Host', action: 'bypassHost' },
      { divider: true },
      { label: '以此新建改写规则', action: 'rule:rewrite' },
      { label: '以此新建断点', action: 'rule:breakpoint' },
      { label: '以此映射到本地', action: 'rule:mapLocal' },
      { divider: true },
      { label: '删除此会话', action: 'deleteSession' },
      { divider: true },
      {
        label: '高亮',
        children: CAPTURE_MARK_COLORS.map((color) => ({
          label: `${color.label}${mark === color.key ? ' ✓' : ''}`,
          action: `mark:${color.key}`,
          swatch: color.swatch,
        })),
      },
    ];
    if (mark) {
      items.push({ divider: true }, { label: '清除高亮', action: 'clearMark' });
    }
    return items;
  }

  const onRowContextMenu = (row, _column, event) => {
    contextSession.value = row;
    contextMenuItems.value = buildContextMenuItems(row);
    return event;
  };

  async function runHTTPDissect(session) {
    if (!session?.id) return;
    httpDissectBusy.value = true;
    try {
      const raw = await GoApp.StartHTTPDissect(session.id, '');
      const resp = typeof raw === 'string' ? JSON.parse(raw || '{}') : raw || {};
      if (resp.ok && resp.status === 'parsed') {
        toastInfo(resp.label || resp.cmd ? `已解析 ${resp.label || ''} ${resp.cmd || ''}`.trim() : '解析完成');
        const patch = {
          dissectStatus: resp.status,
          dissectorId: resp.dissectorId || '',
          dissectLabel: resp.label || '',
          dissectCmd: resp.cmd || '',
          dissectSummary: resp.summary || '',
        };
        patchLoadedSniffSession(session.id, patch);
        if (selectedId.value === session.id) {
          scheduleDissectDetailRefresh(session.id);
        }
      } else if (resp.skipped) {
        toastWarning(resp.error || '无匹配解析器（检查 match 域名/路径）');
      } else {
        toastWarning(resp.error || '解析未完成');
      }
    } catch (e) {
      toastError(String(e?.message || e || '解析失败'));
    } finally {
      httpDissectBusy.value = false;
    }
  }

  function applyHTTPDissectPatch(captureId, patch) {
    if (!captureId || !patch) return;
    patchLoadedSniffSession(captureId, patch);
    if (selectedId.value === captureId && selected.value) {
      const prevStatus = selected.value.dissectStatus || '';
      const hadFrames = Array.isArray(selected.value.dissectFrames) && selected.value.dissectFrames.length > 0;
      selected.value = { ...selected.value, ...patch };
      if (patch.dissectStatus === 'parsed' && prevStatus !== 'parsed' && !hadFrames) {
        scheduleDissectDetailRefresh(captureId);
      }
    }
  }

  /** 一键解析列表中尚未打标的历史 HTTP（实时开关不会补历史） */
  async function batchHTTPDissect() {
    if (httpDissectBusy.value) return;
    httpDissectBusy.value = true;
    let unsubProgress = null;
    try {
      setLoadingProgress('开始一键解析…');
      unsubProgress = Events.On('http-dissect-batch-progress', ({ data: ev }) => {
        const p = ev || {};
        if (p.captureId && p.status) {
          const patch = {
            dissectStatus: p.status,
            dissectorId: p.dissectorId || '',
            dissectLabel: p.label || '',
            dissectCmd: p.cmd || '',
            dissectSummary: p.summary || '',
          };
          if (Array.isArray(p.tags)) patch.dissectTags = p.tags;
          applyHTTPDissectPatch(p.captureId, patch);
        }
        if (!p.done && p.message) {
          setLoadingProgress(p.message);
        }
      });
      const raw = await GoApp.BatchHTTPDissect();
      const resp = typeof raw === 'string' ? JSON.parse(raw || '{}') : raw || {};
      const msg = resp.message || `已解析 ${resp.parsed || 0}`;
      // 再拉一遍后端摘要，防止事件丢失导致列表无 tag
      await loadSniffSessionsFromBackend();
      if (selectedId.value) {
        scheduleDissectDetailRefresh(selectedId.value);
      }
      if ((resp.parsed || 0) > 0) {
        setAppStatus({ message: msg, type: STATUS_TYPE.SUCCESS });
      } else {
        setAppStatus({ message: msg || '没有可解析的历史会话', type: STATUS_TYPE.WARNING });
      }
    } catch (e) {
      toastError(String(e?.message || e || '批量解析失败'));
    } finally {
      unsubProgress?.();
      httpDissectBusy.value = false;
    }
  }

  /** 完整详情与解压后的请求正文；正文已解压，不再带 Content-Encoding */
  async function loadReplaySource(session) {
    const detail = (await fetchCaptureDetail(session.id)) || session;
    const base64 = await GoApp.GetSniffRequestBody(session.id);
    const headers = Object.fromEntries(Object.entries(detail.headers || {}).filter(([key]) => key.toLowerCase() !== 'content-encoding'));
    return { target: { ...detail, headers }, bytes: payloadBytes({ text: base64, kind: 'base64' }) };
  }

  const handleContextAction = async (action, showWorkspaces = null) => {
    const session = contextSession.value;
    if (!session) return;
    if (action === 'workspace') return showWorkspaces?.(session);
    if (action === 'diagnostics') return openDiagnostics(session);
    if (action === 'redactedHar') return exportSniffHAR(true, session);
    if (action === 'openInRequest') {
      try {
        const { target, bytes } = await loadReplaySource(session);
        try {
          target.requestBody = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
        } catch {
          // 二进制正文按文件发送，避免被当成文本损坏
          target.requestBody = '';
          target.bodyBase64 = bytesToBase64(bytes);
        }
        openSessionInRequest(target);
        if (typeof onNavigate === 'function') {
          onNavigate(COMPONENTS.REQUEST);
        }
      } catch (e) {
        toastError(String(e));
      }
      return;
    }
    if (action === 'editProto') {
      try {
        const { target, bytes } = await loadReplaySource(session);
        if (!bytes.length) toastWarning('该请求没有正文');
        else openProtoEditor({ hex: formatHexBytes(bytes), title: session.path || session.host, request: target });
      } catch (e) {
        toastError(String(e?.message || e));
      }
      return;
    }
    if (action === 'httpDissect') {
      await runHTTPDissect(session);
      return;
    }
    if (action === 'copyUrl') {
      await copyPane(session.url || '');
      return;
    }
    if (action === 'copyRedactedUrl') {
      const { url } = redactRequestData({ url: session.url });
      if (!url) return toastWarning('没有可复制的 URL');
      try {
        await confirmDialog(h('div', [
          h('p', '已隐藏常见敏感参数。请检查路径和其他参数中是否还有隐私信息。'),
          h('pre', { style: 'white-space:pre-wrap;overflow-wrap:anywhere;max-height:35vh;overflow:auto;user-select:text' }, url),
        ]), '脱敏 URL 预览', { confirmButtonText: '复制此 URL' });
      } catch { return; }
      await copyPane(url);
      return;
    }
    if (action === 'filterHost') {
      const host = String(session.host || '').trim();
      if (host) {
        // searchText 是组件传入的 ref/computed（带 setter），直接赋值即可同步输入框。
        searchText.value = host;
        toastInfo(`只显示 Host: ${host}`);
      }
      return;
    }
    if (action === 'bypassHost') {
      if (session.host) await bypassSslHost(session.host);
      return;
    }
    if (action.startsWith('rule:')) {
      // 去掉查询串，让规则覆盖同一接口的后续请求
      const match = `${String(session.url || '').split('?')[0]}*`;
      const method = session.method === 'CONNECT' ? '' : session.method;
      openSniffSettings('rules', { action: action.slice(5), match, method });
      return;
    }
    if (action === 'deleteSession') {
      try {
        const msg = await GoApp.DeleteCapture(session.id);
        removeSniffSession(session.id);
        if (selectedId.value === session.id) closeDetail();
        showNotification({ message: msg || '已删除会话', type: STATUS_TYPE.SUCCESS });
      } catch (e) {
        toastError(String(e?.message || e || '删除失败'));
      }
      return;
    }
    if (action === 'clearMark') {
      clearSessionMark(session.id);
      return;
    }
    if (action.startsWith('mark:')) {
      setSessionMark(session.id, action.slice(5));
    }
  };

  const rowEventHandlers = {
    onClick: ({ rowData, event }) => {
      if (event?.target?.closest?.('button')) return;
      onRowClick(rowData);
    },
    onContextmenu: ({ rowData, event }) => {
      if (event) {
        event.preventDefault();
        onRowContextMenu(rowData, null, event);
      }
    },
  };

  const copyPane = async (text) => {
    const payload = typeof text === 'string' ? text : String(text ?? '');
    if (!payload) {
      toastWarning('没有可复制的内容');
      return;
    }
    if (await copyText(payload)) {
      showNotification({ message: '已复制', type: STATUS_TYPE.SUCCESS });
    } else {
      toastError('复制失败');
    }
  };

  const clearData = async () => {
    // 清空作用于整个存储，不能让分页或域名筛选隐藏其作用范围。
    try {
      await confirmDialog('将清空全部会话，包括未加载和其他域名的历史。此操作无法撤销。', '清空全部会话', { type: 'warning', confirmButtonType: 'danger', confirmButtonText: '全部清空' });
    } catch { return; }
    try {
      await GoApp.ClearCaptures();
      clearSniffSessions();
      closeDetail();
      await refreshProxyStatus();
      showNotification({ message: '已清空', type: STATUS_TYPE.SUCCESS });
    } catch (e) {
      toastError(String(e));
    }
  };

  const exportSniffSessions = async () => {
    try {
      const path = await GoApp.SelectSniffSaveFile('');
      if (!path) return;
      const msg = await GoApp.ExportSniffSessionsToPath(path);
      showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
    } catch (e) {
      const text = String(e?.message || e || '');
      if (/取消|cancel/i.test(text)) return;
      toastError(text);
    }
  };

  const exportSniffHAR = async (redacted = false, session = null) => {
    if (redacted) {
      const keys = snapshotFilteredKeys();
      const current = session || selected.value;
      const index = current ? keys.findIndex(key => sameSniffSession(key, current)) : -1;
      if (session && index < 0) return toastWarning('会话已过期或不在当前筛选结果中，请重新选择');
      harExport.value = { keys, scope: session ? 'selected' : 'all', selected: index < 0 ? [] : [index] };
      return;
    }
    try {
      const msg = await GoApp.ExportSniffHAR();
      if (msg && !/取消/.test(msg)) {
        showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
      }
    } catch (e) {
      toastError(String(e?.message || e || '导出 HAR 失败'));
    }
  };

  const exportFilteredSessions = async () => {
    if (historyHasMore.value) {
      try {
        await confirmDialog('当前筛选仅作用于已加载的会话。要包含更早记录，请取消并在历史栏选择「加载全部」。', '导出筛选结果', { confirmButtonText: '只导出已加载项' });
      } catch { return; }
    }
    const ids = displaySessions.value.map((s) => s.id).filter(Boolean);
    if (!ids.length) {
      toastWarning('当前列表没有可导出的会话');
      return;
    }
    try {
      const path = await GoApp.SelectSniffSaveFile('');
      if (!path) return;
      const msg = await GoApp.ExportSniffSessionsByIDs(ids, path);
      showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
    } catch (e) {
      const text = String(e?.message || e || '');
      if (/取消|cancel/i.test(text)) return;
      toastError(text);
    }
  };

  const importSniffSessions = async () => {
    try {
      if (isRunning.value) {
        toastWarning('请先停止抓包再导入会话');
        return;
      }
      const path = await GoApp.SelectSniffOpenFile();
      if (!path) return;
      await confirmDialog(
        '导入将替换全部会话，包括未加载和其他域名的历史。此操作无法撤销。',
        '导入抓包会话',
        { type: 'warning', confirmButtonText: '替换全部', confirmButtonType: 'danger' },
      );
      const msg = await GoApp.ImportSniffSessionsPath(path);
      // 导入是整表替换：作废旧加载代次与在途快照缓存，再拉取新列表。
      clearSniffSessions();
      await loadSniffSessionsFromBackend();
      await refreshProxyStatus();
      closeDetail();
      showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
      if (/截断|配额/.test(msg)) toastWarning(msg);
    } catch (e) {
      if (e === 'cancel') return;
      const text = String(e?.message || e || '');
      if (/取消|cancel/i.test(text)) return;
      toastError(text);
    }
  };

  return {
    httpDissectBusy, rowClassName, contextMenuItems, onRowContextMenu, runHTTPDissect, openDiagnostics,
    batchHTTPDissect, handleContextAction, rowEventHandlers, copyPane, clearData,
    harExport, exportSniffSessions, exportSniffHAR, exportFilteredSessions, importSniffSessions,
  };
}
