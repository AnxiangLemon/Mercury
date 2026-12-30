import { ref } from 'vue';
import { toastError } from '@/utils/notification';
import * as GoApp from '@/desktop/api';

/** 跨工作台切换保留的已加载会话，按页合并本地历史和新增摘要。 */
export const sniffSessions = ref([]);
export const historyHost = ref('');
export const historyLoading = ref(false);
export const historyHasMore = ref(false);
// 列表暂停时仍需反映整页加载和删除，不能仅凭数组长度区分增量与翻页。
export const historyPageRevision = ref(0);
export const historyRemovalRevision = ref(0);
// 标记跟随会话 ID，加载到的历史页仅是全部会话的一个子集。
export const sessionMarks = ref({});
export const markRevision = ref(0);

function removeMarks(ids) {
  let changed = false;
  for (const id of ids) {
    if (!Object.hasOwn(sessionMarks.value, id)) continue;
    delete sessionMarks.value[id];
    changed = true;
  }
  if (changed) markRevision.value += 1;
}

const pageSize = 500;
let nextBefore = 0;
/** id -> sniffSessions 下标，增量 upsert 时避免每批重建整张 Map */
const sniffSessionIndex = new Map();

function sessionTime(row) {
  const t = row?.timestamp;
  if (!t) return 0;
  const ms = new Date(t).getTime();
  return Number.isFinite(ms) ? ms : 0;
}

function sortSessions(list) {
  return [...list].sort((a, b) => {
    const sa = Number(a?.seq) || 0;
    const sb = Number(b?.seq) || 0;
    if (sa !== sb) return sa - sb;
    const ta = sessionTime(a);
    const tb = sessionTime(b);
    if (ta !== tb) return ta - tb;
    return String(a?.id || '').localeCompare(String(b?.id || ''));
  });
}

function rebuildIndex(list) {
  sniffSessionIndex.clear();
  for (let i = 0; i < list.length; i += 1) {
    if (list[i]?.id) sniffSessionIndex.set(list[i].id, i);
  }
}

/** 快照加载代次：每次加载/清空自增，旧快照返回后不再覆盖新状态 */
let loadSeq = 0;
/** 当前有效快照的序号；非 0 表示有加载在途，增量先入队等快照落地后重放 */
let activeLoadSeq = 0;
let pendingOps = [];

function flushPendingOps() {
  if (pendingOps.length === 0) return;
  const ops = pendingOps;
  pendingOps = [];
  for (const op of ops) op();
}

// 以序号游标分页，未提交的事件在快照提交后重放。翻页不应覆盖更新过的行。
export async function loadSniffSessionsFromBackend({ earlier = false, all = false, host = historyHost.value } = {}) {
  if (earlier && (!historyHasMore.value || historyLoading.value)) return;
  const seq = ++loadSeq;
  activeLoadSeq = seq;
  historyLoading.value = true;
  const selectedHost = host.trim();
  const rows = new Map();
  let cursor = earlier ? nextBefore : 0;
  // 切回工作台时保留用户展开的历史范围。
  const requested = earlier || selectedHost !== historyHost.value ? pageSize : Math.max(pageSize, sniffSessions.value.length);
  try {
    for (;;) {
      const page = await GoApp.GetCapturePage(cursor, pageSize, selectedHost);
      if (seq !== loadSeq) return;
      for (const item of page.items) rows.set(item.id, item);
      if (page.hasMore && (!page.nextBefore || (cursor && page.nextBefore >= cursor))) {
        throw new Error('分页游标没有前进');
      }
      cursor = page.hasMore ? page.nextBefore : 0;
      if (!cursor || (!all && rows.size >= requested)) break;
    }
    if (earlier) {
      for (const row of sniffSessions.value) rows.set(row.id, row);
    }
    nextBefore = cursor;
    historyHasMore.value = cursor > 0;
    historyHost.value = selectedHost;
    sniffSessions.value = sortSessions(Array.from(rows.values()));
    rebuildIndex(sniffSessions.value);
    historyPageRevision.value += 1;
    return true;
  } catch (e) {
    if (seq === loadSeq) toastError('读取会话历史失败，' + (e?.message || String(e)));
  } finally {
    if (seq === loadSeq) {
      historyLoading.value = false;
      activeLoadSeq = 0;
      flushPendingOps();
    }
  }
}

export async function ensureSniffSessionVisible(id) {
  if (sniffSessionIndex.has(id)) return;
  // 取消筛选失败或快照已作废时，不将其他域名的搜索结果混入原页。
  if (historyHost.value && !(await loadSniffSessionsFromBackend({ host: '' }))) return;
  if (sniffSessionIndex.has(id)) return;
  const seq = loadSeq;
  try {
    const row = await GoApp.GetCaptureSummary(id);
    if (seq === loadSeq && !sniffSessionIndex.has(id)) {
      sniffSessions.value = sortSessions([...sniffSessions.value, row]);
      rebuildIndex(sniffSessions.value);
    }
  } catch (e) {
    if (seq === loadSeq) toastError(e?.message || String(e));
  }
}

export function removePrunedSessions(ids) {
  if (!Array.isArray(ids) || !ids.length) return;
  const removed = new Set(ids);
  const apply = () => {
    removeMarks(removed);
    const rows = sniffSessions.value.filter(row => !removed.has(row.id));
    if (rows.length === sniffSessions.value.length) return;
    sniffSessions.value = rows;
    rebuildIndex(rows);
    historyRemovalRevision.value += 1;
  };
  if (activeLoadSeq) pendingOps.push(apply);
  else apply();
}

export function clearSniffSessions() {
  // 作废在途快照与增量队列，防止清空后又被旧加载结果填回来。
  loadSeq += 1;
  activeLoadSeq = 0;
  pendingOps = [];
  historyHasMore.value = false;
  historyLoading.value = false;
  historyHost.value = '';
  nextBefore = 0;
  sniffSessions.value = [];
  sniffSessionIndex.clear();
  sessionMarks.value = {};
  markRevision.value += 1;
  historyPageRevision.value += 1;
}

function removeSniffSessionNow(id) {
  removeMarks([id]);
  const idx = sniffSessionIndex.get(id);
  if (idx == null) return false;
  const next = sniffSessions.value.slice();
  next.splice(idx, 1);
  sniffSessions.value = next;
  rebuildIndex(next);
  historyRemovalRevision.value += 1;
  return true;
}

export function removeSniffSession(id) {
  if (activeLoadSeq !== 0) {
    pendingOps.push(() => removeSniffSessionNow(id));
    return true;
  }
  return removeSniffSessionNow(id);
}

/**
 * 增量应用一批摘要：已有记录原位更新，新记录追加。
 * 返回是否发生变更；不排序，顺序由首次到达/加载时的 seq 决定。
 * 快照加载期间入队，返回 true 表示已接收，载入完成后按序重放。
 */
export function applySniffBatch(batch) {
  if (!Array.isArray(batch) || batch.length === 0) return false;
  if (activeLoadSeq !== 0) {
    if (!batch.some((session) => session?.id)) return false;
    const queued = batch.slice();
    pendingOps.push(() => applySniffBatchNow(queued));
    return true;
  }
  return applySniffBatchNow(batch);
}

function applySniffBatchNow(batch) {
  const current = sniffSessions.value;
  let next = null;
  for (const session of batch) {
    if (!session?.id || (historyHost.value && session.host !== historyHost.value)) continue;
    const idx = sniffSessionIndex.get(session.id);
    if (idx == null) {
      if (!next) next = current.slice();
      sniffSessionIndex.set(session.id, next.length);
      next.push(session);
    } else {
      if (!next) next = current.slice();
      next[idx] = { ...next[idx], ...session };
    }
  }
  if (!next) return false;
  sniffSessions.value = next;
  return true;
}
