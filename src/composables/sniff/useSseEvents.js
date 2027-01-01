import { onScopeDispose, ref, shallowRef, watch } from 'vue';
import { appendSseEvents, createSseReader, sseTimelineRows } from '../../utils/sseTimeline.js';

/** 单个选中会话只允许一个读取任务，在途期间的更新合并为最后一次补读。 */
export function useSseEvents({ selected, visible, running, read }) {
  const sseEvents = shallowRef([]);
  const sseStats = shallowRef(null);
  const sseCount = ref(0);
  const ssePaused = ref(false);
  const sseDiscarded = ref(0);
  const sseBodyLoading = ref(false);
  const sseError = ref('');
  let stream = null;

  function releaseSse() {
    stream = null;
    sseEvents.value = [];
    sseStats.value = null;
    sseCount.value = 0;
    ssePaused.value = false;
    sseDiscarded.value = 0;
    sseBodyLoading.value = false;
    sseError.value = '';
  }

  async function drain(current) {
    current.pending = true;
    if (current.busy) return;
    current.busy = true;
    sseBodyLoading.value = true;
    sseError.value = '';
    try {
      while (current.pending && visible.value && !ssePaused.value) {
        current.pending = false;
        const chunk = await read(current.id, 'resp-body', 0, current.offset);
        if (stream !== current || !visible.value || ssePaused.value) return;
        if (chunk.total < current.offset) {
          Object.assign(current, createSseReader());
          current.pending = true;
          continue;
        }
        // EOF 仅表示已经读到当前快照末尾，更新到达后仍从 byteOffset 继续。
        if (current.previewOnly || !chunk.total) {
          Object.assign(current, createSseReader());
          current.previewOnly = !chunk.total;
        }
        const stats = chunk.sseStats || selected.value.sseStats;
        // 读取在途时若又收到了更新，旧快照的 EOF 不能结束当前事件。
        const caughtUp = chunk.eof && !current.pending;
        if (!stats?.encoded || current.decoded) {
          appendSseEvents(current, current.previewOnly ? current.preview : chunk.data, caughtUp && !current.streaming);
          current.offset = chunk.byteOffset;
          if (!chunk.eof) current.pending = true;
        }
        sseStats.value = stats;
        sseCount.value = stats && !stats.encoded ? stats.eventCount : current.count;
        sseDiscarded.value = current.discarded;
        sseEvents.value = sseTimelineRows(current, caughtUp ? stats : null);
      }
    } catch (err) {
      if (stream === current) sseError.value = err?.message || String(err);
    } finally {
      current.busy = false;
      if (stream === current) sseBodyLoading.value = false;
    }
  }

  // 详情尚未加载时也可以暂停。暂停状态属于会话，与读取器是否已创建无关。
  watch(() => selected.value?.id, releaseSse, { flush: 'sync' });
  watch([
    () => selected.value?.id, visible, running, ssePaused,
    () => selected.value?.streaming,
    () => selected.value?.responseBodyDecoded,
    () => selected.value?.sseStats,
    () => selected.value?.responseSize,
    () => selected.value?.responseBodyTruncated,
    () => selected.value?.responseBody,
  ], () => {
    const row = selected.value;
    if (!visible.value || !row?.id || ssePaused.value) return;
    const size = Number(row.responseSize || 0);
    const preview = String(row.responseBody || '');
    const truncated = Boolean(row.responseBodyTruncated);
    const streaming = row.streaming ?? running.value;
    const decoded = Boolean(row.responseBodyDecoded);
    if (!stream || (stream.flushedPartial && streaming) || size < stream.size || stream.decoded !== decoded ||
        stream.truncated !== truncated || !preview.startsWith(stream.preview)) {
      stream = { ...createSseReader(), id: row.id, truncated, decoded };
    }
    stream.streaming = streaming;
    stream.size = size;
    stream.preview = preview;
    void drain(stream);
  }, { immediate: true });
  onScopeDispose(releaseSse);
  return {
    sseEvents, sseStats, sseCount, ssePaused, sseDiscarded,
    sseBodyLoading, sseError, releaseSse,
  };
}
