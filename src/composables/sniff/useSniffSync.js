import { watch } from 'vue';
import * as GoApp from '@/desktop/api';
import {
  captureRevision, historyLoading, loadSniffSessionsFromBackend, loadedSniffSession,
  removePrunedSessions, snapshotGeneration,
} from '@/composables/useSniffSessions';

const valid = n => Number.isSafeInteger(n) && n >= 0;

/** 通知可被合并、延迟或丢弃。只有连续通知和已应用的增量页能推进游标。 */
export function useSniffSync({ applySessionBatch, selectedId }) {
  let running = false;
  let target = null;
  let pending = null;
  let generation = 0;

  function updateSelected() {
    const row = selectedId?.value && loadedSniffSession(selectedId.value);
    if (row) applySessionBatch([row]);
  }

  async function catchUp() {
    if (!running || pending || !valid(target) || historyLoading.value || target <= (captureRevision.value ?? -1)) return;
    const token = ++generation;
    pending = token;
    let resume = false;
    try {
      // 每次有界补齐。持续到达的更新不能永久占用渲染线程。
      for (let i = 0; i < 8 && running && pending === token; i++) {
        resume = false;
        if (historyLoading.value) break;
        const since = captureRevision.value;
        if (valid(since) && since >= target) break;
        const snapshot = snapshotGeneration();
        const page = valid(since) ? await GoApp.GetCaptureChanges(since, 512) : { reset: true };
        if (pending !== token) return;
        if (snapshot !== snapshotGeneration() || since !== captureRevision.value) {
          resume = true;
          break;
        }
        if (page.reset) {
          // 整表替换或超出增量窗口，保留域名和已展开的分页范围。
          if (!await loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true }) || pending !== token) return;
          updateSelected();
          if (!valid(captureRevision.value)) break;
          resume = target > captureRevision.value;
          continue;
        }
        if (!valid(page.revision) || page.revision <= since) break;
        if (page.removedIds?.length) removePrunedSessions(page.removedIds);
        if (page.items?.length) applySessionBatch(page.items);
        captureRevision.value = page.revision;
        if (page.hasMore) target = Math.max(target, page.revision + 1);
        resume = target > page.revision;
        if (!resume) break;
      }
    } catch (error) {
      // 不前移游标，下一次状态心跳或事件到达时重试。
      resume = false;
      if (pending === token) console.warn('补齐抓包会话失败', error);
    } finally {
      if (pending === token) {
        pending = null;
        if (resume && !historyLoading.value) setTimeout(() => {
          if (generation === token) void catchUp();
        }, 0);
      }
    }
  }

  const observe = revision => {
    if (!running || !valid(revision)) return;
    target = Math.max(target ?? 0, revision);
    void catchUp();
  };

  const receive = batch => {
    if (!running || !Array.isArray(batch) || !batch.length) return;
    // 兼容没有版本字段的旧事件。
    if (!batch.some(row => row?.revision > 0)) return applySessionBatch(batch);
    const since = captureRevision.value;
    const fresh = batch.filter(row => row?.revision > (since ?? 0));
    if (!fresh.length) return;
    const newest = Math.max(...fresh.map(row => row.revision));
    // 同一批按会话编号排序，未必按提交顺序。跳号时不抢先应用后来的状态。
    if (!pending && !historyLoading.value && valid(since) && newest - since === fresh.length
      && new Set(fresh.map(row => row.revision)).size === fresh.length) {
      applySessionBatch(fresh);
      captureRevision.value = newest;
    }
    observe(newest);
  };

  watch(historyLoading, loading => {
    if (!running || loading || !valid(target)) return;
    updateSelected();
    void catchUp();
  });

  return {
    receive, observe, updateSelected,
    start(revision) {
      running = true;
      if (valid(revision) && !historyLoading.value) updateSelected();
      observe(revision);
    },
    stop() {
      running = false;
      generation++;
      pending = null;
      target = null;
    },
  };
}
