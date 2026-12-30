import { ref, watch } from 'vue';
import * as GoApp from '@/desktop/api';
import { applySniffBatch } from '@/composables/useSniffSessions';
import { wsFrameId } from '@/utils/sniff';

/** 选中会话：加载详情、增量刷新、默认页签。 */
export function useSniffSelection({
  sideTab, showDissectTab, selectedId, detailVisible, selectedWsFrame, selectedWsIndex,
  fetchCaptureDetail, selected, detailLoading, wsViewMode, detailParts, detailPartsLoading,
  reqBodyExpanded, resBodyExpanded, syncBodyViewModes, resTab, showResRawTab, initSideDetailWidth,
  displaySessions, active,
}) {
  let detailLoadToken = 0;

  let wsDetailRefreshTimer = null;
  let wsDetailRefreshTimerId = null;
  const wsDetailRefreshInFlight = new Set();
  let wsDetailRefreshPendingId = null;
  let dissectDetailRefreshTimer = null;
  /** 仅请求帧时自动重跑过的会话，避免死循环 */
  const httpDissectRetried = new Set();

  /** 用户是否倾向停留在「解析」页（切换连接时复用） */
  const preferDissectTab = ref(false);

  const rowHasDissect = (row, frames) => {
    const list = Array.isArray(frames)
      ? frames
      : Array.isArray(row?.dissectFrames)
        ? row.dissectFrames
        : [];
    const st = String(row?.dissectStatus || '');
    return (
      list.length > 0 ||
      st === 'parsed' ||
      st === 'pending' ||
      st === 'error'
    );
  };

  const pickDefaultSideTab = (row, frames) => {
    if (row?.protocol === 'WebSocket') return 'messages';
    if (row?.protocol === 'SSE') return 'sse';
    // 用户正在看响应页：切换列表时继续看响应（而不是回到请求）。
    if (sideTab.value === 'res') return 'res';
    // 当前/偏好在解析页，且下一条也有解析结果 → 继续留在解析
    const wantDissect = preferDissectTab.value || sideTab.value === 'dissect';
    if (wantDissect && rowHasDissect(row, frames)) {
      preferDissectTab.value = true;
      return 'dissect';
    }
    return 'req';
  };

  watch(sideTab, (tab) => {
    if (tab === 'dissect') {
      preferDissectTab.value = true;
      return;
    }
    // 解析 tab 可见时切到请求/响应 → 视为主动离开
    if ((tab === 'req' || tab === 'res') && showDissectTab.value) {
      preferDissectTab.value = false;
    }
  });

  // 事件页直接按游标读新增正文，切回普通响应页再同步展示预览。
  watch([active, sideTab], ([shown, tab], [wasShown]) => {
    if (!shown || selected.value?.protocol !== 'SSE' || detailLoading.value) return;
    if (!wasShown || tab === 'res') {
      scheduleDissectDetailRefresh(selectedId.value);
    }
  });

  const runWsDetailRefresh = async (id) => {
    if (!id || selectedId.value !== id || !detailVisible.value) return;
    // 同一会话只允许一个详情请求在途，避免后发请求递增 token 把前一个结果丢弃。
    if (wsDetailRefreshInFlight.has(id)) {
      wsDetailRefreshPendingId = id;
      return;
    }
    wsDetailRefreshInFlight.add(id);
    // 用稳定的 WsFrame.Index 记住当前帧；滚动淘汰后数组下标会指向另一条消息。
    const prevFrame = selectedWsFrame.value;
    const prevStableIndex = prevFrame ? wsFrameId(prevFrame, selectedWsIndex.value) : -1;
    const token = ++detailLoadToken;
    try {
      const detail = await fetchCaptureDetail(id);
      if (token !== detailLoadToken || selectedId.value !== id) return;
      if (!detail) return;
      selected.value = detail;
      // 本次刷新已接管最新 token：若它顶掉了更早的整页详情请求，需收尾 loading。
      detailLoading.value = false;
      const msgs = Array.isArray(detail.wsMessages) ? detail.wsMessages : [];
      const stableIdx = prevStableIndex >= 0
        ? msgs.findIndex((fr, idx) => wsFrameId(fr, idx) === prevStableIndex)
        : -1;
      if (stableIdx >= 0) {
        selectedWsIndex.value = stableIdx;
      } else if (msgs.length) {
        selectedWsIndex.value = msgs.length - 1;
        wsViewMode.value = msgs[msgs.length - 1]?.binary ? 'hex' : 'text';
      }
    } catch (e) {
      console.error('refresh WS detail', e);
    } finally {
      wsDetailRefreshInFlight.delete(id);
      // 在途期间积累的更新：补一次刷新，保证最新帧最终会落地。
      if (wsDetailRefreshPendingId === id) {
        wsDetailRefreshPendingId = null;
        if (selectedId.value === id && detailVisible.value) {
          void runWsDetailRefresh(id);
        }
      }
    }
  };

  const scheduleWsDetailRefresh = (id) => {
    if (!id || selectedId.value !== id || !detailVisible.value) return;
    if (wsDetailRefreshInFlight.has(id)) {
      wsDetailRefreshPendingId = id;
      return;
    }
    // 节流：持续每 100ms 有帧时不能把 200ms 定时器一直重置，否则永远不会触发。
    if (wsDetailRefreshTimer && wsDetailRefreshTimerId === id) return;
    if (wsDetailRefreshTimer) clearTimeout(wsDetailRefreshTimer);
    wsDetailRefreshTimerId = id;
    wsDetailRefreshTimer = setTimeout(() => {
      wsDetailRefreshTimer = null;
      wsDetailRefreshTimerId = null;
      void runWsDetailRefresh(id);
    }, 200);
  };

  const applySessionBatch = (batch) => {
    if (!Array.isArray(batch) || batch.length === 0) return;
    const batchById = new Map();
    for (const session of batch) {
      if (session?.id) batchById.set(session.id, session);
    }
    if (!applySniffBatch(batch)) return;

    // 详情已打开时，用摘要刷新元数据（不覆盖 body / WS 帧 / 解析帧）
    if (selectedId.value && batchById.has(selectedId.value) && selected.value) {
      const s = batchById.get(selectedId.value);
      const prevCount = selected.value.wsMessageCount || 0;
      const nextCount = s.wsMessageCount || 0;
      const prevWsRevision = selected.value.wsRevision || 0;
      const nextWsRevision = s.wsRevision || 0;
      const prevRespSize = selected.value.responseSize || 0;
      const streamCompleted = selected.value.streaming && s.streaming === false;
      const prevDissectStatus = selected.value.dissectStatus || '';
      const hadDissectFrames = Array.isArray(selected.value.dissectFrames) && selected.value.dissectFrames.length > 0;
      selected.value = {
        ...selected.value,
        ...s,
        headers: selected.value.headers,
        responseHeaders: selected.value.responseHeaders,
        requestBody: selected.value.requestBody,
        responseBody: selected.value.responseBody,
        requestBodyHex: selected.value.requestBodyHex,
        responseBodyHex: selected.value.responseBodyHex,
        requestBodyBinary: selected.value.requestBodyBinary,
        responseBodyBinary: selected.value.responseBodyBinary,
        requestRaw: selected.value.requestRaw,
        responseRaw: selected.value.responseRaw,
        wsMessages: selected.value.wsMessages,
        dissectFrames: selected.value.dissectFrames,
      };
      if (
        (s.protocol === 'WebSocket' || selected.value.protocol === 'WebSocket') &&
        (nextCount !== prevCount || nextWsRevision !== prevWsRevision)
      ) {
        scheduleWsDetailRefresh(selectedId.value);
      }
      if (
        (s.protocol === 'SSE' || selected.value.protocol === 'SSE') &&
        active.value && sideTab.value !== 'sse' &&
        (s.responseSize || 0) !== prevRespSize
      ) {
        scheduleDissectDetailRefresh(selectedId.value);
      }
      if (streamCompleted) {
        detailParts.value = {};
        scheduleDissectDetailRefresh(selectedId.value);
      }
      // 自动解析完成后刷新详情，拿到 dissectFrames
      if (s.dissectStatus === 'parsed' && prevDissectStatus !== 'parsed' && !hadDissectFrames) {
        scheduleDissectDetailRefresh(selectedId.value);
      }
    }
  };

  const scheduleDissectDetailRefresh = (id) => {
    if (!id || selectedId.value !== id || !detailVisible.value) return;
    if (dissectDetailRefreshTimer) clearTimeout(dissectDetailRefreshTimer);
    dissectDetailRefreshTimer = setTimeout(async () => {
      dissectDetailRefreshTimer = null;
      if (selectedId.value !== id || !detailVisible.value) return;
      const token = ++detailLoadToken;
      try {
        const detail = await fetchCaptureDetail(id);
        if (token !== detailLoadToken || selectedId.value !== id || !detail) return;
        selected.value = detail;
        detailLoading.value = false;
      } catch (e) {
        console.error('refresh dissect detail', e);
      }
    }, 120);
  };

  const onRowClick = async (row) => {
    if (!row?.id) return;
    const token = ++detailLoadToken;
    detailLoading.value = true;
    if (selectedId.value !== row.id) {
      detailParts.value = {};
      detailPartsLoading.value = {};
    }
    selectedId.value = row.id;
    selected.value = row;
    selectedWsIndex.value = -1;
    reqBodyExpanded.value = false;
    resBodyExpanded.value = false;
    syncBodyViewModes(row);
    sideTab.value = pickDefaultSideTab(row, row.dissectFrames);
    if (resTab.value === 'messages' || resTab.value === 'dissect') {
      resTab.value = showResRawTab.value ? 'raw' : 'body';
    }
    if (!detailVisible.value) {
      detailVisible.value = true;
      requestAnimationFrame(initSideDetailWidth);
    }
    try {
      let detail = await fetchCaptureDetail(row.id);
      if (token !== detailLoadToken || selectedId.value !== row.id) return;
      if (detail) {
        selected.value = detail;
        syncBodyViewModes(detail);
        let dFrames = Array.isArray(detail.dissectFrames) ? detail.dissectFrames : [];
        // 历史半次解析：只有 out 帧但已有响应 → 强制重跑一次拿 in 帧
        const hasIn = dFrames.some((f) => String(f?.direction || '').toLowerCase() === 'in');
        const hasResp =
          Number(detail.responseSize) > 0 ||
          Boolean(detail.responseBody) ||
          Boolean(detail.responseBodyHex);
        if (
          detail.dissectStatus === 'parsed' &&
          dFrames.length > 0 &&
          !hasIn &&
          hasResp &&
          !httpDissectRetried.has(detail.id)
        ) {
          try {
            await GoApp.StartHTTPDissect(detail.id, detail.dissectorId || '');
            const again = await fetchCaptureDetail(detail.id);
            if (token === detailLoadToken && again && selectedId.value === row.id) {
              selected.value = again;
              detail = again;
              dFrames = Array.isArray(again.dissectFrames) ? again.dissectFrames : [];
            }
            // 仍无 in 才记重试，避免解析器升级后无法再点开补帧
            const nowHasIn = dFrames.some((f) => String(f?.direction || '').toLowerCase() === 'in');
            if (nowHasIn || dFrames.length > 0) {
              httpDissectRetried.add(detail.id);
            }
          } catch (e) {
            httpDissectRetried.add(detail.id);
            console.error('retry http dissect for inbound', e);
          }
        }
        sideTab.value = pickDefaultSideTab(detail, dFrames);
        const msgs = Array.isArray(detail.wsMessages) ? detail.wsMessages : [];
        if (msgs.length) {
          selectedWsIndex.value = msgs.length - 1;
          wsViewMode.value = msgs[msgs.length - 1]?.binary ? 'hex' : 'text';
        }
        if (resTab.value !== 'raw' && resTab.value !== 'body') {
          resTab.value = showResRawTab.value ? 'raw' : 'body';
        }
      }
    } catch (e) {
      if (token === detailLoadToken) {
        console.error('GetCaptureDetail', e);
      }
    } finally {
      if (token === detailLoadToken) detailLoading.value = false;
    }
  };

  const closeDetail = () => {
    detailLoadToken += 1;
    if (wsDetailRefreshTimer) {
      clearTimeout(wsDetailRefreshTimer);
      wsDetailRefreshTimer = null;
      wsDetailRefreshTimerId = null;
    }
    wsDetailRefreshPendingId = null;
    if (dissectDetailRefreshTimer) {
      clearTimeout(dissectDetailRefreshTimer);
      dissectDetailRefreshTimer = null;
    }
    detailVisible.value = false;
    detailLoading.value = false;
    selected.value = null;
    selectedId.value = null;
    selectedWsIndex.value = -1;
    detailParts.value = {};
    detailPartsLoading.value = {};
    reqBodyExpanded.value = false;
    resBodyExpanded.value = false;
    syncBodyViewModes(null);
  };

  const onGlobalKeydown = (e) => {
    if (e.key === 'Escape' && detailVisible.value) {
      closeDetail();
    }
  };

  watch(displaySessions, (list) => {
    if (selectedId.value && !list.find((r) => r.id === selectedId.value)) {
      closeDetail();
    }
  });

  return { applySessionBatch, scheduleDissectDetailRefresh, onRowClick, closeDetail, onGlobalKeydown };
}
