import { ref, watch, unref, shallowRef, shallowReactive, nextTick, onScopeDispose } from 'vue';
import {
  sniffSessions, ensureSniffSessionVisible, loadedSniffSession, loadedSniffPosition, historyPageRevision, historyDelta,
  sessionMarks, markRevision, applySniffBatch, historyLoading,
} from '@/composables/useSniffSessions';
import { matchSession, sessionProtocol } from '@/utils/sniff';
import { sameSniffSession, sniffSessionKey } from '@/utils/sniffTraffic';

const hasError = row => Boolean(row.error || Number(row.statusCode) >= 400);
function sameGroups(a, b) {
  return a && b && sessionProtocol(a) === sessionProtocol(b) && a.httpVersion === b.httpVersion &&
    a.contentCategory === b.contentCategory && a.statusClass === b.statusClass && hasError(a) === hasError(b);
}
function adjustCounts(counts, row, delta) {
  counts.all += delta;
  for (const key of [sessionProtocol(row), row.httpVersion, row.contentCategory, row.statusClass, hasError(row) && 'error']) {
    if (!key) continue;
    const n = (counts[key] || 0) + delta;
    if (n) counts[key] = n;
    else delete counts[key];
  }
}

/** 会话列表：筛选、计数、跟尾/暂停、编号与高亮标记。 */
export function useSniffList({ searchText, tableRef, activeFilter }) {
  const sessions = sniffSessions;

  /** 列表跟尾/暂停：暂停只冻结列表刷新，不停止抓包 */
  const followTail = ref(true);
  const paused = ref(false);

  // 虚拟表读取数组长度和可见行的下标，只让实际变动的下标触发更新。
  const displaySessions = shallowRef(shallowReactive([]));
  const visibleIndex = new Map();
  const containsVisible = id => visibleIndex.has(id);
  // 保存最近一次渲染的所有行（含未匹配行），暂停时仍能按旧值扣减删除项。
  const rendered = new Map();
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

  const filterCounts = shallowRef({ all: 0 });
  const matches = (query = effectiveSearch.value) => {
    const filter = unref(activeFilter) || 'all';
    const search = String(query || '').trim();
    return row => (filter === 'all' && !search) || matchSession(row, filter, search);
  };
  function appendVisible(rows, row) {
    visibleIndex.set(row.id, rows.length);
    rows.push(row);
  }
  function project() {
    visibleIndex.clear();
    const include = matches();
    const rows = [];
    for (const row of rendered.values()) {
      if (include(row)) appendVisible(rows, row);
    }
    displaySessions.value = shallowReactive(rows);
    scrollToLatest();
  }

  // 旧行变为匹配时，只合并当前可见数据和这批新匹配的行，跳过其余未匹配历史。
  function mergeVisible(added, removed) {
    const visible = displaySessions.value;
    const position = row => loadedSniffPosition(row.id);
    if (added.some((row, i) => i && position(row) < position(added[i - 1]))) {
      added.sort((a, b) => position(a) - position(b));
    }
    if (!removed && (!visible.length || position(visible.at(-1)) < position(added[0]))) {
      for (const row of added) appendVisible(visible, row);
    } else {
      const rows = [];
      let i = 0;
      for (const row of visible) {
        if (!containsVisible(row.id)) continue;
        while (i < added.length && position(added[i]) < position(row)) appendVisible(rows, added[i++]);
        appendVisible(rows, row);
      }
      while (i < added.length) appendVisible(rows, added[i++]);
      displaySessions.value = shallowReactive(rows);
    }
    scrollToLatest();
  }

  // 同一刷新间隔只使用每个 ID 的最后一次变化。常见的原位更新和尾部追加
  // 不复制数组，只有行进入/离开筛选范围或删除时才按原顺序重排可见下标。
  const DISPLAY_REFRESH_INTERVAL = 120;
  const pending = new Set();
  const pendingRemovals = new Set();
  let displayRefreshTimer = null;
  function cancelRefresh() {
    if (displayRefreshTimer) {
      clearTimeout(displayRefreshTimer);
      displayRefreshTimer = null;
    }
    pending.clear();
    pendingRemovals.clear();
  }
  function recomputeDisplaySessions() {
    cancelRefresh();
    rendered.clear();
    const counts = { all: 0 };
    for (const row of sessions.value) {
      rendered.set(row.id, row);
      adjustCounts(counts, row, 1);
    }
    filterCounts.value = counts;
    project();
  }
  function refreshRows(ids, deleting = false) {
    let counts;
    let removed = false;
    const added = [];
    const visible = displaySessions.value;
    const include = matches();
    for (const id of ids) {
      const before = rendered.get(id);
      const row = deleting ? undefined : loadedSniffSession(id);
      if (row === before) continue;
      if (!sameGroups(before, row)) {
        counts ??= { ...filterCounts.value };
        if (before) adjustCounts(counts, before, -1);
        if (row) adjustCounts(counts, row, 1);
      }
      if (row) rendered.set(id, row);
      else rendered.delete(id);
      const index = visibleIndex.get(id);
      if (!row || !include(row)) {
        if (visibleIndex.delete(id)) removed = true;
      } else if (index != null) {
        visible[index] = row;
      } else {
        added.push(row);
      }
    }
    if (counts) filterCounts.value = counts;
    if (removed || added.length) mergeVisible(added, removed);
  }
  function flushRows() {
    // 先移除旧位置，再按新到达的顺序插入。即使同一 ID 再次出现，也不复用旧下标。
    if (pendingRemovals.size) refreshRows(pendingRemovals, true);
    if (pending.size) refreshRows(pending);
    cancelRefresh();
  }
  /** 确认导出范围时使用输入框的即时值。暂停期间只纳入已呈现过的行。 */
  function snapshotFilteredKeys() {
    flushRows();
    const include = matches(unref(searchText));
    const keys = [];
    for (const row of rendered.values()) {
      if (include(row)) keys.push(sniffSessionKey(row));
    }
    return keys;
  }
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
  watch(historyDelta, delta => {
    if (!delta) return;
    const { ids, removed } = delta;
    if (paused.value) {
      if (removed) refreshRows(ids, true);
      return;
    }
    // 自动补齐也是实时流量。暂停时上面只扣除已失效行，活动时整页更新。
    if (delta.reconcile) {
      recomputeDisplaySessions();
      return;
    }
    for (const id of ids) {
      if (removed) {
        pending.delete(id);
        pendingRemovals.add(id);
      } else pending.add(id);
    }
    if (!displayRefreshTimer) displayRefreshTimer = setTimeout(flushRows, DISPLAY_REFRESH_INTERVAL);
  }, { flush: 'sync' });
  watch([() => unref(activeFilter), effectiveSearch], () => {
    flushRows();
    project();
  });
  recomputeDisplaySessions();

  /** 诊断跳回时，筛选和定位要使用同一版摘要。只校准已加载行，不推进全局增量游标。 */
  function prepareSessionFilters(latest) {
    let row = latest;
    const cached = latest && loadedSniffSession(latest.id);
    if (sameSniffSession(latest, cached)) {
      if (!historyLoading.value && latest.revision > (cached.revision || 0)) applySniffBatch([latest]);
      row = loadedSniffSession(latest.id);
    }
    if (!row || !matchSession(row, unref(activeFilter), '')) activeFilter.value = 'all';
    if (!row || !matchSession(row, 'all', unref(searchText))) searchText.value = '';
  }

  /** 滚动到指定会话；暂停或防抖期间也立即刷新列表 */
  const revealSession = async (id, current = () => true, targetHost = '') => {
    if (!current()) return;
    followTail.value = false;
    const located = await ensureSniffSessionVisible(id, current, targetHost);
    if (!located || !current()) return;
    effectiveSearch.value = String(unref(searchText) || '');
    recomputeDisplaySessions();
    await nextTick();
    if (!current()) return;
    const index = visibleIndex.get(id);
    if (index >= 0) tableRef.value?.scrollToRow?.(index, 'center');
    return displaySessions.value[index];
  };

  const togglePause = () => {
    paused.value = !paused.value;
    if (paused.value) {
      // 丢弃未展示的实时更新，但保留刷新间隔内已生效的删除。
      if (pendingRemovals.size) refreshRows(pendingRemovals, true);
      cancelRefresh();
    } else recomputeDisplaySessions();
  };
  const toggleFollow = () => {
    followTail.value = !followTail.value;
    if (followTail.value) scrollToLatest();
  };

  const sessionNo = (row) => {
    if (!row) return '-';
    if (row.seq != null && Number(row.seq) > 0) return row.seq;
    const index = visibleIndex.get(row.id);
    return index == null ? '-' : index + 1;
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

  onScopeDispose(() => {
    if (searchTimer) clearTimeout(searchTimer);
    cancelRefresh();
  });

  return {
    prepareSessionFilters, revealSession, containsVisible, snapshotFilteredKeys,
    sessions, followTail, paused, sessionMarks, markRevision, displaySessions, filterCounts,
    togglePause, toggleFollow, sessionNo, setSessionMark, clearSessionMark,
  };
}
