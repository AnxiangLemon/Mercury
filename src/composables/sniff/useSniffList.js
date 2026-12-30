import { ref, computed, watch, unref, shallowRef, nextTick, onUnmounted } from 'vue';
import {
  sniffSessions, ensureSniffSessionVisible, historyPageRevision, historyRemovalRevision,
  sessionMarks, markRevision,
} from '@/composables/useSniffSessions';
import { matchSession, sessionProtocol } from '@/utils/sniff';

/** 会话列表：筛选、计数、跟尾/暂停、编号与高亮标记。 */
export function useSniffList({ searchText, tableRef, activeFilter }) {
  const sessions = sniffSessions;

  /** 列表跟尾/暂停：暂停只冻结列表刷新，不停止抓包 */
  const followTail = ref(true);
  const paused = ref(false);

  /** 用 watch 驱动，避免抓包增量更新时过滤结果不随 sessions 刷新 */
  const displaySessions = shallowRef([]);
  /** 搜索防抖：输入框即时响应，列表过滤延迟 150ms */
  const effectiveSearch = ref(String(unref(searchText) || ''));
  let searchTimer = null;
  const scrollToLatest = () => {
    if (!followTail.value || paused.value || !displaySessions.value.length) return;
    if (!tableRef.value?.scrollToRow) return;
    nextTick(() => {
      tableRef.value?.scrollToRow?.(displaySessions.value.length - 1, 'smart');
    });
  };

  /** 各筛选 chip 的计数（一次遍历，避免每个 chip 全表扫描） */
  const filterCounts = shallowRef({ all: 0 });
  const countSessions = (rows) => {
    const counts = { all: 0 };
    for (const row of rows || []) {
      counts.all += 1;
      const proto = sessionProtocol(row);
      counts[proto] = (counts[proto] || 0) + 1;
      if (row.httpVersion) counts[row.httpVersion] = (counts[row.httpVersion] || 0) + 1;
      if (row.contentCategory) {
        counts[row.contentCategory] = (counts[row.contentCategory] || 0) + 1;
      }
      if (row.statusClass) counts[row.statusClass] = (counts[row.statusClass] || 0) + 1;
      if (row.error || Number(row.statusCode) >= 400) {
        counts.error = (counts.error || 0) + 1;
      }
    }
    return counts;
  };

  let renderedRows = sessions.value;
  const refreshDisplayNow = (rows = sessions.value) => {
    renderedRows = rows;
    const filter = unref(activeFilter) || 'all';
    const search = String(effectiveSearch.value || '').trim();
    if (filter === 'all' && !search) {
      // 生成普通数组（行对象仍是响应式），与 el-table-v2 的旧数据形态一致。
      displaySessions.value = rows.slice();
    } else {
      displaySessions.value = rows.filter((row) => matchSession(row, filter, search));
    }
    filterCounts.value = countSessions(rows);
    scrollToLatest();
  };

  /** 后端约 50ms 一批，合并成较低的刷新频率，避免每批全表过滤 + 计数。 */
  const DISPLAY_REFRESH_INTERVAL = 120;
  let displayRefreshTimer = null;
  const recomputeDisplaySessions = () => {
    if (displayRefreshTimer) {
      clearTimeout(displayRefreshTimer);
      displayRefreshTimer = null;
    }
    refreshDisplayNow();
  };
  const scheduleDisplayRefresh = () => {
    if (paused.value || displayRefreshTimer) return;
    displayRefreshTimer = setTimeout(() => {
      displayRefreshTimer = null;
      if (!paused.value) refreshDisplayNow();
    }, DISPLAY_REFRESH_INTERVAL);
  };
  watch(
    () => unref(searchText),
    (value) => {
      if (searchTimer) clearTimeout(searchTimer);
      searchTimer = setTimeout(() => {
        searchTimer = null;
        effectiveSearch.value = String(value || '');
      }, 150);
    },
  );
  // 在加载期间排队的增量重放前展示历史快照，暂停时后续新流量仍留在后台。
  watch(historyPageRevision, recomputeDisplaySessions, { flush: 'sync' });
  watch(
    [sessions, historyRemovalRevision],
    ([rows, removal], [, oldRemoval]) => {
      if (rows === renderedRows) return;
      if (removal !== oldRemoval && paused.value) {
        // 只从暂停前的快照移除失效行，不能顺带展示仍在后台到达的新流量。
        const retained = new Set(rows.map(row => row.id));
        refreshDisplayNow(renderedRows.filter(row => retained.has(row.id)));
      } else {
        scheduleDisplayRefresh();
      }
    },
  );
  watch(
    [() => unref(activeFilter), effectiveSearch],
    recomputeDisplaySessions,
    { immediate: true },
  );

  /** 滚动到指定会话；暂停或防抖期间也立即刷新列表 */
  const revealSession = async (id) => {
    followTail.value = false;
    await ensureSniffSessionVisible(id);
    effectiveSearch.value = String(unref(searchText) || '');
    recomputeDisplaySessions();
    await nextTick();
    const index = displaySessions.value.findIndex((row) => row.id === id);
    if (index >= 0) tableRef.value?.scrollToRow?.(index, 'center');
    return displaySessions.value[index];
  };

  const togglePause = () => {
    paused.value = !paused.value;
    if (!paused.value) recomputeDisplaySessions();
  };
  const toggleFollow = () => {
    followTail.value = !followTail.value;
    if (followTail.value) scrollToLatest();
  };

  /** 按时间排序后的可见列表编号（从上到下递增，与时间一致） */
  const sessionNoMap = computed(() => {
    const map = new Map();
    displaySessions.value.forEach((row, i) => {
      if (row?.id) map.set(row.id, i + 1);
    });
    return map;
  });

  const sessionNo = (row) => {
    if (!row) return '-';
    if (row.seq != null && Number(row.seq) > 0) return row.seq;
    const n = sessionNoMap.value.get(row.id);
    return n != null ? n : '-';
  };

  const setSessionMark = (sessionId, colorKey) => {
    if (!sessionId) return;
    sessionMarks.value = { ...sessionMarks.value, [sessionId]: colorKey };
    markRevision.value += 1;
  };

  const clearSessionMark = (sessionId) => {
    if (!sessionId || !sessionMarks.value[sessionId]) return;
    const next = { ...sessionMarks.value };
    delete next[sessionId];
    sessionMarks.value = next;
    markRevision.value += 1;
  };

  onUnmounted(() => {
    if (searchTimer) clearTimeout(searchTimer);
    if (displayRefreshTimer) clearTimeout(displayRefreshTimer);
  });

  return {
    revealSession,
    sessions, followTail, paused, sessionMarks, markRevision, displaySessions, filterCounts,
    togglePause, toggleFollow, sessionNo, setSessionMark, clearSessionMark,
  };
}
