import { ref, shallowRef, triggerRef } from 'vue';
import { toastError } from '@/utils/notification';
import { sameSniffSession, sniffSessionKey } from '@/utils/sniffTraffic';
import * as GoApp from '@/desktop/api';

/** 已加载会话跨工作台保留。摘要整行替换，增量只通知一次，不深层代理。 */
export const sniffSessions = shallowRef([]);
// 实时变动和自动补齐只通知 ID。主动翻页、清空等由 historyPageRevision 通知。
export const historyDelta = shallowRef(null);
// 未进入主列表的变更也可能属于工作区。只发 ID，不把其他域名的行放入列表。
export const outsideHistoryDelta = shallowRef(null);
export const captureRevision = ref(null);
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
/** id -> 绝对位置。滚动淘汰队首时只推进起点，避免重建全部位置。 */
const sniffSessionIndex = new Map();
let firstPosition = 0;

export function loadedSniffPosition(id) {
  const position = sniffSessionIndex.get(id);
  return position == null ? -1 : position - firstPosition;
}

export function loadedSniffSession(id) {
  return sniffSessions.value[loadedSniffPosition(id)];
}

// 与后端 get_page 的 eq_ignore_ascii_case 一致，保留原域名供界面和查询使用。
function hostKey(host) {
  return typeof host === 'string' ? host.replace(/[A-Z]/g, ch => ch.toLowerCase()) : '';
}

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
  firstPosition = 0;
  for (let i = 0; i < list.length; i += 1) {
    if (list[i]?.id) sniffSessionIndex.set(list[i].id, i);
  }
}

/** 快照加载代次：每次加载/清空自增，旧快照返回后不再覆盖新状态 */
let loadSeq = 0;
export function snapshotGeneration() { return loadSeq; }
/** 当前有效快照的序号；非 0 表示有加载在途，增量先入队等快照落地后重放 */
let activeLoadSeq = 0;
// 补入单行前等待有效的历史快照。新的手动视图或清空会作废旧定位。
let viewSeq = 0;
let pendingSnapshot = null;

function releaseSnapshot() {
  pendingSnapshot?.resume?.();
  pendingSnapshot = null;
}

let pendingOps = [];
let pendingBatch = null;

function queueOperation(op) {
  // 删除或局部修改是顺序边界，不能跨过去合并同一 ID 的更新。
  pendingBatch = null;
  pendingOps.push(op);
}

function flushPendingOps() {
  if (pendingOps.length === 0) return;
  const ops = pendingOps;
  pendingOps = [];
  pendingBatch = null;
  for (const op of ops) op();
}

// 跳转单独补入的旧会话不属于连续翻页范围，否则一次校准就可能加载全部历史。
export function loadedSniffRange() {
  const extra = nextBefore
    ? sniffSessions.value.filter(row => row.seq > 0 && row.seq < nextBefore)
      .map(sniffSessionKey).sort((a, b) => b.seq - a.seq)
    : [];
  return { minSeq: nextBefore, all: !historyHasMore.value, extra };
}

// 按序号合并相邻目标，每组最多读一页。只接收原会话，不把已清理或被替换的记录带回来。
async function readExtraSessions(rows, extra, host, current) {
  for (let i = 0; i < extra.length;) {
    const first = extra[i++];
    const before = Number(first.seq) + 1;
    const wanted = new Map([[first.id, first]]);
    while (i < extra.length && before - extra[i].seq <= pageSize) {
      wanted.set(extra[i].id, extra[i]);
      i++;
    }
    const page = await GoApp.GetCapturePage(before, before - extra[i - 1].seq, host);
    if (!current()) return;
    for (const item of page.items) {
      if (!rows.has(item.id) && sameSniffSession(wanted.get(item.id), item)) rows.set(item.id, item);
    }
  }
}

// 以序号游标分页，未提交的事件在快照提交后重放。翻页不应覆盖更新过的行。
export async function loadSniffSessionsFromBackend({
  earlier = false, all = false, host = historyHost.value, preserveRange = false, reconcile = false, minSeq = 0, extra = [],
  current = /** @type {() => boolean} */ (() => true),
} = {}) {
  if (!current() || (earlier && (!historyHasMore.value || historyLoading.value))) return;
  const seq = ++loadSeq;
  activeLoadSeq = seq;
  historyLoading.value = true;
  const selectedHost = host.trim();
  const sameHost = hostKey(selectedHost) === hostKey(historyHost.value);
  // 停机快照包含此前所有增量。先合并在途旧快照排队的操作，避免回放时覆盖终态。
  const settling = (preserveRange || reconcile) && !earlier && sameHost;
  releaseSnapshot();
  pendingSnapshot = { current, ready: null, resume: null };
  if (settling) flushPendingOps();
  else viewSeq = seq;
  // 尾批可能带来新会话。保留旧分页边界，不能只按行数回读而挤掉最早的会话。
  const range = settling ? loadedSniffRange() : { minSeq, extra };
  const floor = earlier ? 0 : range.minSeq;
  const rows = new Map();
  let cursor = earlier ? nextBefore : 0;
  let revision = null;
  // 切回工作台时保留用户展开的历史范围。
  const requested = earlier || !sameHost ? pageSize : Math.max(pageSize, sniffSessions.value.length);
  try {
    for (;;) {
      const page = await GoApp.GetCapturePage(cursor, pageSize, selectedHost);
      if (seq !== loadSeq || !current()) return;
      // 从第一页的版本开始追补，后续分页期间发生的变更不能被跳过。
      if (!cursor && Number.isSafeInteger(page.revision) && page.revision >= 0) revision = page.revision;
      for (const item of page.items) {
        if (!floor || item.seq >= floor) rows.set(item.id, item);
      }
      if (page.hasMore && (!page.nextBefore || (cursor && page.nextBefore >= cursor))) {
        throw new Error('分页游标没有前进');
      }
      cursor = page.hasMore ? page.nextBefore : 0;
      if (floor && page.items.some(item => item.seq < floor)) {
        cursor = floor;
        break;
      }
      if (!cursor || (!settling && !all && !floor && rows.size >= requested) || (floor && cursor === floor)) break;
    }
    if (floor && range.extra.length) {
      await readExtraSessions(rows, range.extra, selectedHost, () => seq === loadSeq && current());
      if (seq !== loadSeq || !current()) return;
    }
    if (earlier) {
      for (const row of sniffSessions.value) rows.set(row.id, row);
    }
    // 自动补齐覆盖原有加载范围，未返回的旧 ID 已失效。不能清掉其他域名/页的标记。
    const removed = reconcile && settling ? new Set() : null;
    if (removed) {
      for (const id of sniffSessionIndex.keys()) {
        if (!rows.has(id)) removed.add(id);
      }
    }
    nextBefore = cursor;
    historyHasMore.value = cursor > 0;
    historyHost.value = selectedHost;
    sniffSessions.value = sortSessions(Array.from(rows.values()));
    rebuildIndex(sniffSessions.value);
    const previousRevision = captureRevision.value;
    if (!earlier) captureRevision.value = revision;
    if (removed) {
      removeMarks(removed);
      if (removed.size) historyRemovalRevision.value += 1;
      historyDelta.value = { ids: removed, removed: removed.size > 0, reconcile: true, previousRevision };
    } else {
      historyDelta.value = null;
      historyPageRevision.value += 1;
    }
    return true;
  } catch (e) {
    if (seq === loadSeq && current()) toastError('读取会话历史失败，' + (e?.message || String(e)));
  } finally {
    if (seq === loadSeq) {
      activeLoadSeq = 0;
      releaseSnapshot();
      flushPendingOps();
      if (seq === loadSeq) historyLoading.value = false;
    }
  }
}

export async function ensureSniffSessionVisible(id, current = () => true, targetHost = '') {
  let view = viewSeq;
  while (current() && view === viewSeq) {
    const pending = pendingSnapshot;
    // 已取消的跨域搜索不会落地，不能挡住下一次定位。
    if (pending?.current()) {
      pending.ready ??= new Promise(resolve => { pending.resume = resolve; });
      await pending.ready;
      continue;
    }
    if (sniffSessionIndex.has(id)) return true;
    // 以落地后的域名为准。同域的旧会话单独补入当前页，不改变翻页游标。
    if (historyHost.value && hostKey(targetHost) !== hostKey(historyHost.value)) {
      const loading = loadSniffSessionsFromBackend({ host: '', current });
      view = viewSeq;
      if (!(await loading)) return;
      continue;
    }
    const seq = loadSeq;
    try {
      const row = await GoApp.GetCaptureSummary(id);
      // 读摘要期间若又校准过，不能拿旧结果覆盖更新或恢复已删除的行。
      if (seq !== loadSeq) continue;
      if (historyHost.value && hostKey(row?.host) !== hostKey(historyHost.value)) return;
      if (current() && row?.id === id && !sniffSessionIndex.has(id)) {
        sniffSessions.value = sortSessions([...sniffSessions.value, row]);
        rebuildIndex(sniffSessions.value);
        historyPageRevision.value += 1;
      }
    } catch (e) {
      if (seq !== loadSeq) continue;
      if (current()) toastError(e?.message || String(e));
    }
    return sniffSessionIndex.has(id);
  }
}

function removeRows(ids) {
  removeMarks(ids);
  const removed = new Set(ids.filter(id => sniffSessionIndex.has(id)));
  if (ids.length > removed.size) {
    outsideHistoryDelta.value = { ids: ids.filter(id => !removed.has(id)), removed: true };
  }
  if (!removed.size) return false;
  const rows = sniffSessions.value;
  let prefix = 0;
  while (prefix < rows.length && removed.has(rows[prefix].id)) prefix++;
  if (prefix === removed.size) {
    for (const id of removed) sniffSessionIndex.delete(id);
    firstPosition += prefix;
    rows.splice(0, prefix);
    triggerRef(sniffSessions);
  } else {
    sniffSessions.value = rows.filter(row => !removed.has(row.id));
    rebuildIndex(sniffSessions.value);
  }
  historyRemovalRevision.value += 1;
  historyDelta.value = { ids: removed, removed: true };
  return true;
}

export function removePrunedSessions(ids) {
  if (!Array.isArray(ids) || !ids.length) return;
  if (activeLoadSeq) queueOperation(() => removeRows(ids));
  else removeRows(ids);
}

export function clearSniffSessions() {
  // 作废在途快照与增量队列，防止清空后又被旧加载结果填回来。
  loadSeq += 1;
  viewSeq = loadSeq;
  releaseSnapshot();
  activeLoadSeq = 0;
  pendingOps = [];
  pendingBatch = null;
  captureRevision.value = null;
  historyDelta.value = null;
  outsideHistoryDelta.value = null;
  historyHasMore.value = false;
  historyLoading.value = false;
  historyHost.value = '';
  nextBefore = 0;
  sniffSessions.value = [];
  sniffSessionIndex.clear();
  firstPosition = 0;
  sessionMarks.value = {};
  markRevision.value += 1;
  historyPageRevision.value += 1;
}

export function removeSniffSession(id) {
  if (activeLoadSeq !== 0) {
    queueOperation(() => removeRows([id]));
    return true;
  }
  return removeRows([id]);
}

export function patchLoadedSniffSession(id, patch) {
  const apply = () => {
    const row = loadedSniffSession(id);
    if (row) applySniffBatchNow([{ ...patch, id, host: row.host }]);
  };
  if (activeLoadSeq) queueOperation(apply);
  else apply();
}

// 新后端投递带版本的完整摘要，序列化时会省略已清空的 error 等字段。
// 旧事件和本地解析补丁只有部分字段，继续合并保留原值。
function mergeSummary(previous, row) {
  return !previous || row.revision > 0 ? row : { ...previous, ...row };
}

/**
 * 增量应用一批摘要：已有记录原位更新，新记录追加。
 * 返回是否接收；同版本可用于校准已打开的详情，但不触发列表刷新。
 * 不排序，顺序由首次到达/加载时的 seq 决定。
 * 快照加载期间入队，返回 true 表示已接收，载入完成后按序重放。
 */
export function applySniffBatch(batch) {
  if (!Array.isArray(batch) || batch.length === 0) return false;
  if (activeLoadSeq !== 0) {
    if (!batch.some((session) => session?.id)) return false;
    if (!pendingBatch) {
      const rows = new Map();
      pendingOps.push(() => applySniffBatchNow(rows.values()));
      pendingBatch = rows;
    }
    for (const row of batch) {
      if (!row?.id) continue;
      const previous = pendingBatch.get(row.id);
      if (row.revision > 0 && row.revision < previous?.revision) continue;
      pendingBatch.set(row.id, mergeSummary(previous, row));
    }
    return true;
  }
  return applySniffBatchNow(batch);
}

function applySniffBatchNow(batch) {
  const current = sniffSessions.value;
  const filterHost = hostKey(historyHost.value);
  let accepted = false;
  const changed = new Set();
  const outside = [];
  for (const session of batch) {
    if (!session?.id) continue;
    if (filterHost && hostKey(session.host) !== filterHost) {
      outside.push(session.id);
      continue;
    }
    const position = sniffSessionIndex.get(session.id);
    if (position == null) {
      sniffSessionIndex.set(session.id, firstPosition + current.length);
      current.push(session);
    } else {
      const idx = position - firstPosition;
      const previous = current[idx];
      if (session.revision > 0 && session.revision < previous.revision) continue;
      accepted = true;
      if (session === previous || (session.revision > 0 && session.revision === previous.revision)) continue;
      if (!session.revision && Object.keys(session).every(key => Object.is(session[key], previous[key]))) continue;
      current[idx] = mergeSummary(previous, session);
    }
    accepted = true;
    changed.add(session.id);
  }
  if (changed.size) {
    triggerRef(sniffSessions);
    historyDelta.value = { ids: changed, removed: false };
  }
  if (outside.length) outsideHistoryDelta.value = { ids: outside, removed: false };
  return accepted;
}
