import { markRaw, onScopeDispose, ref, watch } from 'vue';
import * as GoApp from '@/desktop/api';
import { applySniffBatch, loadedSniffSession } from '@/composables/useSniffSessions';
import { wsFrameId } from '@/utils/sniff';
import { sameSniffSession } from '@/utils/sniffTraffic';
import { readWsUpdates } from './wsPages';

// 新版摘要是完整的行，空字段在序列化时被省略。旧事件仍允许局部更新。
function mergeDetail(detail, row) {
  if (!row || (row.revision || 0) < (detail.revision || 0)) return detail;
  const defaults = row.revision ? {
    error: '', wsMessageCount: 0, wsRetainedCount: 0, wsTruncatedCount: 0, wsDroppedCount: 0, wsRevision: 0,
    dissectStatus: '', dissectorId: '', dissectLabel: '', dissectCmd: '', dissectTags: [], dissectSummary: '',
  } : {};
  return { ...detail, ...defaults, ...row };
}

/** 选中会话：加载详情、增量刷新、默认页签。 */
export function useSniffSelection({
  sideTab, showDissectTab, selectedId, detailVisible, selectedWsFrame, selectedWsIndex,
  fetchCaptureDetail, selected, detailLoading, wsViewMode, detailParts, detailPartsLoading,
  reqBodyExpanded, resBodyExpanded, syncBodyViewModes, resTab, showResRawTab, initSideDetailWidth,
  displaySessions, containsVisible, active,
}) {
  let detailLoadToken = 0;

  let wsDetailRefreshTimer = null;
  let wsDetailRefreshTimerId = null;
  const wsDetailRefreshInFlight = new Set();
  let wsDetailRefreshPendingId = null;
  const wsReadFailed = ref(false);
  // 搜索定位时原帧可能已被淘汰，继续追加也不能替用户选中另一帧。
  const autoSelectWsTail = ref(true);
  let wsRetries = 0;
  let dissectDetailRefreshTimer = null;
  /** 仅请求帧时自动重跑过的会话，避免死循环 */
  const httpDissectRetried = new Set();

  function resetWsRefresh() {
    if (wsDetailRefreshTimer) clearTimeout(wsDetailRefreshTimer);
    wsDetailRefreshTimer = null;
    wsDetailRefreshTimerId = null;
    wsDetailRefreshPendingId = null;
    wsRetries = 0;
    wsReadFailed.value = false;
  }

  onScopeDispose(() => {
    detailLoadToken++;
    resetWsRefresh();
    if (dissectDetailRefreshTimer) clearTimeout(dissectDetailRefreshTimer);
  });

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
    // 切换普通会话时保留正在查看的详情页。
    if (['res', 'timing', 'rules'].includes(sideTab.value)) return sideTab.value;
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
    if (!shown || tab !== 'messages') resetWsRefresh();
    if (!shown || detailLoading.value) return;
    if (selected.value?.protocol === 'WebSocket' && tab === 'messages') {
      scheduleWsDetailRefresh(selectedId.value);
      return;
    }
    if (selected.value?.protocol !== 'SSE') return;
    if (tab === 'res' || (!wasShown && tab !== 'timing' && tab !== 'rules')) {
      scheduleDissectDetailRefresh(selectedId.value);
    }
  });

  // 进度摘要不携带阶段耗时。首次收到正文或从事件页转入耗时页时，
  // 只补读一次仍缺首段时间的详情，后续接收时长由摘要中的 duration 推进。
  watch(() => {
    const row = selected.value;
    return active.value && sideTab.value === 'timing' && !detailLoading.value &&
      row?.streaming && row.responseSize > 0 && row.timings?.firstBody == null ? row.id : null;
  }, id => { if (id) scheduleDissectDetailRefresh(id); });

  const runWsDetailRefresh = async (id) => {
    if (!id || selectedId.value !== id || !detailVisible.value || !active.value || sideTab.value !== 'messages') return;
    // 同一会话只允许一个详情请求在途，避免后发请求递增 token 把前一个结果丢弃。
    if (wsDetailRefreshInFlight.has(id)) {
      wsDetailRefreshPendingId = id;
      return;
    }
    wsDetailRefreshInFlight.add(id);
    const token = detailLoadToken;
    const current = () => token === detailLoadToken && selectedId.value === id &&
      detailVisible.value && active.value && sideTab.value === 'messages';
    try {
      const previous = selected.value.wsMessages || [];
      const page = await readWsUpdates(id, previous, current);
      if (!page || !current()) return;
      wsRetries = 0;
      wsReadFailed.value = false;
      // 请求在途也能切换选区。以提交瞬间的稳定帧号为准，不能用旧数组下标。
      const prevFrame = selectedWsFrame.value;
      const prevStableIndex = prevFrame ? wsFrameId(prevFrame, selectedWsIndex.value) : -1;
      const msgs = page.frames;
      if (page.pending) wsDetailRefreshPendingId = id;
      selected.value = { ...mergeDetail(selected.value, page.summary), wsMessages: markRaw(msgs) };
      if (msgs === previous) return;
      if (previous.length && previous[0] !== msgs[0]) {
        const prefix = id + '|ws-hex|';
        const kept = new Set(msgs.map(frame => prefix + frame.index));
        for (const cache of [detailParts.value, detailPartsLoading.value]) {
          for (const key of Object.keys(cache)) {
            if (key.startsWith(prefix) && !kept.has(key)) delete cache[key];
          }
        }
      }
      const stableIdx = prevStableIndex >= 0
        ? msgs.findIndex((fr, idx) => wsFrameId(fr, idx) === prevStableIndex)
        : -1;
      if (stableIdx >= 0) {
        selectedWsIndex.value = stableIdx;
      } else if (msgs.length && autoSelectWsTail.value) {
        selectedWsIndex.value = msgs.length - 1;
        wsViewMode.value = msgs[msgs.length - 1]?.binary ? 'hex' : 'text';
      } else selectedWsIndex.value = -1;
    } catch (e) {
      // A failed page may be the last one. The summary alone must never
      // advance the frame cursor, and no new event is guaranteed to arrive.
      if (current()) {
        if (wsRetries < 3) {
          wsRetries++;
          wsDetailRefreshPendingId = id;
        } else {
          wsReadFailed.value = true;
          console.error('refresh WS detail', e);
        }
      }
    } finally {
      wsDetailRefreshInFlight.delete(id);
      // 在途期间积累的更新：补一次刷新，保证最新帧最终会落地。
      if (wsDetailRefreshPendingId === id) {
        wsDetailRefreshPendingId = null;
        if (selectedId.value === id && detailVisible.value) {
          scheduleWsDetailRefresh(id);
        }
      }
    }
  };

  const scheduleWsDetailRefresh = (id) => {
    if (!id || selectedId.value !== id || !detailVisible.value || !active.value || sideTab.value !== 'messages') return;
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
    }, 200 * 2 ** wsRetries);
  };

  const retryWsDetail = () => {
    resetWsRefresh();
    void runWsDetailRefresh(selectedId.value);
  };

  const applySessionBatch = (batch) => {
    if (!Array.isArray(batch) || batch.length === 0) return;
    if (!applySniffBatch(batch)) return;

    // 详情已打开时，用摘要刷新元数据（不覆盖 body / WS 帧 / 解析帧）
    if (selectedId.value && selected.value && batch.some(row => row?.id === selectedId.value)) {
      const s = loadedSniffSession(selectedId.value);
      if (!s || (s.revision && s.revision < selected.value.revision)) return;
      const prevCount = selected.value.wsMessageCount || 0;
      const nextCount = s.wsMessageCount || 0;
      const prevWsRevision = selected.value.wsRevision || 0;
      const nextWsRevision = s.wsRevision || 0;
      const prevRespSize = selected.value.responseSize || 0;
      const streamCompleted = selected.value.streaming && s.streaming === false;
      const prevDissectStatus = selected.value.dissectStatus || '';
      const hadDissectFrames = Array.isArray(selected.value.dissectFrames) && selected.value.dissectFrames.length > 0;
      selected.value = mergeDetail(selected.value, s);
      if (
        (s.protocol === 'WebSocket' || selected.value.protocol === 'WebSocket') &&
        (nextCount !== prevCount || nextWsRevision !== prevWsRevision)
      ) {
        scheduleWsDetailRefresh(selectedId.value);
      }
      if (
        (s.protocol === 'SSE' || selected.value.protocol === 'SSE') &&
        active.value && !['sse', 'timing', 'rules'].includes(sideTab.value) &&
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
        if (detail.protocol === 'WebSocket') {
          detail.wsMessages = selected.value.wsMessages || [];
          scheduleWsDetailRefresh(id);
        }
        selected.value = mergeDetail(detail, loadedSniffSession(id));
        detailLoading.value = false;
      } catch (e) {
        console.error('refresh dissect detail', e);
      }
    }, 120);
  };

  // 搜索和诊断跳转必须先验证原始详情。摘要合并可能覆盖详情的序号或时间戳。
  // false 表示原记录已失效，切换选区或取消则不再通知发起方。
  const onRowClick = async (row, { key = null, current = /** @type {() => boolean} */ (() => true) } = {}) => {
    if (!row?.id || !current()) return;
    resetWsRefresh();
    const token = ++detailLoadToken;
    const activeRequest = () => token === detailLoadToken && selectedId.value === row.id && current();
    const matchesKey = (detail) => {
      if (!key) return true;
      const latest = loadedSniffSession(row.id);
      return sameSniffSession(key, detail) && (!latest || sameSniffSession(key, latest));
    };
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
      if (!activeRequest()) return;
      if (!matchesKey(detail)) {
        closeDetail();
        return false;
      }
      if (detail) {
        selected.value = mergeDetail(detail, loadedSniffSession(row.id));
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
            if (!activeRequest()) return;
            const again = await fetchCaptureDetail(detail.id);
            if (!activeRequest()) return;
            if (!matchesKey(again)) {
              closeDetail();
              return false;
            }
            if (again) {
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
        if (!activeRequest()) return;
        if (!['timing', 'rules'].includes(sideTab.value)) sideTab.value = pickDefaultSideTab(detail, dFrames);
        if (resTab.value !== 'raw' && resTab.value !== 'body') {
          resTab.value = showResRawTab.value ? 'raw' : 'body';
        }
        if (detail.protocol === 'WebSocket') await runWsDetailRefresh(row.id);
        if (!activeRequest()) return;
        if (!matchesKey(selected.value)) {
          closeDetail();
          return false;
        }
        if (key) return true;
      }
    } catch (e) {
      if (activeRequest()) {
        console.error('GetCaptureDetail', e);
        if (key) {
          closeDetail();
          return false;
        }
      }
    } finally {
      if (token === detailLoadToken) detailLoading.value = false;
    }
  };

  const closeDetail = () => {
    detailLoadToken += 1;
    resetWsRefresh();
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

  watch(displaySessions, () => {
    if (selectedId.value && !containsVisible(selectedId.value)) {
      closeDetail();
    }
  });

  return {
    applySessionBatch, scheduleDissectDetailRefresh, onRowClick, closeDetail, onGlobalKeydown,
    wsReadFailed, retryWsDetail, autoSelectWsTail,
  };
}
