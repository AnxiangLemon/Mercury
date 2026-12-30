import { onScopeDispose, ref, shallowRef, triggerRef, watch } from 'vue';
import { parseSseEvents } from '../../utils/sniff.js';

/** 数据块边界并非事件边界。换行序列自身也可能被切成两块。 */
function appendEvents(stream, text, final) {
  const joined = (stream.tail + text).replace(/\r\n/g, '\n');
  const delimiter = joined.lastIndexOf('\n\n');
  const closedEnd = delimiter < 0 ? 0 : delimiter + 2;
  const end = final ? joined.length : closedEnd;
  if (final && end > closedEnd) stream.flushedPartial = true;
  stream.tail = joined.slice(end);
  if (!end) return;
  for (const event of parseSseEvents(joined.slice(0, end))) {
    event.index = stream.rows.length;
    stream.rows.push(event);
  }
}

/** 单个选中会话只允许一个读取任务，在途期间的更新合并为最后一次补读。 */
export function useSseEvents({ selected, visible, running, read }) {
  const sseEvents = shallowRef([]);
  const sseBodyLoading = ref(false);
  const sseError = ref('');
  let stream = null;

  function releaseSse() {
    stream = null;
    sseEvents.value = [];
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
      while (current.pending && visible.value) {
        current.pending = false;
        const chunk = await read(current.id, 'resp-body', 0, current.offset);
        if (stream !== current || !visible.value) return;
        if (chunk.total < current.offset) {
          current.offset = 0;
          current.tail = '';
          current.rows = [];
          current.pending = true;
          continue;
        }
        // EOF 仅表示已经读到当前快照末尾，更新到达后仍从 byteOffset 继续。
        if (current.previewOnly || !chunk.total) {
          current.rows = [];
          current.tail = '';
          current.previewOnly = !chunk.total;
        }
        appendEvents(current, current.previewOnly ? current.preview : chunk.data, chunk.eof && !running.value);
        current.offset = chunk.byteOffset;
        if (sseEvents.value !== current.rows) sseEvents.value = current.rows;
        else triggerRef(sseEvents);
        if (!chunk.eof) current.pending = true;
      }
    } catch (err) {
      if (stream === current) sseError.value = err?.message || String(err);
    } finally {
      current.busy = false;
      if (stream === current) sseBodyLoading.value = false;
    }
  }

  watch([
    () => selected.value?.id, visible, running,
    () => selected.value?.responseSize,
    () => selected.value?.responseBodyTruncated,
    () => selected.value?.responseBody,
  ], () => {
    const row = selected.value;
    if (stream && stream.id !== row?.id) releaseSse();
    if (!visible.value || !row?.id) return;
    const size = Number(row.responseSize || 0);
    const preview = String(row.responseBody || '');
    const truncated = Boolean(row.responseBodyTruncated);
    if (!stream || (stream.flushedPartial && running.value) || size < stream.size ||
        stream.truncated !== truncated || !preview.startsWith(stream.preview)) {
      stream = { id: row.id, rows: [], tail: '', offset: 0, truncated, flushedPartial: false };
    }
    stream.size = size;
    stream.preview = preview;
    void drain(stream);
  }, { immediate: true });
  onScopeDispose(releaseSse);
  return { sseEvents, sseBodyLoading, sseError, releaseSse };
}
