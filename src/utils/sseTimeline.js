import { parseSseBlock } from './sniff.js';

/** @typedef {{number?: number, at?: number, gap?: number, partial?: boolean, metadataOnly?: boolean,
 * event?: string, id?: string, hasData?: boolean, data?: string}} SseRow */

const ROW_LIMIT = 2048;

export function createSseReader() {
  return {
    rows: [], offset: 0, tail: '', afterCR: false, started: false,
    count: 0, discarded: 0, flushedPartial: false,
  };
}

/** 数据块、CRLF 和事件的边界都可能不同。只为完整的 data 块分配事件序号。 */
export function appendSseEvents(reader, text, final) {
  if (text) {
    if (!reader.started) text = text.replace(/^\uFEFF/, '');
    reader.started = true;
    if (reader.afterCR && text.startsWith('\n')) text = text.slice(1);
    reader.afterCR = text.endsWith('\r');
  }
  const joined = reader.tail + text.replace(/\r\n?/g, '\n');
  let start = 0;
  while (start < joined.length) {
    const end = joined.indexOf('\n\n', start);
    if (end < 0 && !final) break;
    const block = parseSseBlock(joined.slice(start, end < 0 ? undefined : end));
    if (block) {
      const partial = end < 0;
      const number = !partial && block.hasData ? ++reader.count : null;
      reader.rows.push({ ...block, number, partial });
      // 极小事件也可能在一次分块里出现数十万条，避免先生成完整数组。
      if (reader.rows.length === ROW_LIMIT * 2) {
        reader.rows.splice(0, ROW_LIMIT);
        reader.discarded += ROW_LIMIT;
      }
    }
    if (end < 0) {
      reader.flushedPartial = true;
      start = joined.length;
      break;
    }
    start = end + 2;
  }
  reader.tail = joined.slice(start);
  if (reader.rows.length > ROW_LIMIT) {
    reader.discarded += reader.rows.length - ROW_LIMIT;
    reader.rows = reader.rows.slice(-ROW_LIMIT);
  }
}

export function meanSseGap(stats) {
  if (!(stats?.eventCount > 1) || stats.firstEventMs == null || stats.lastEventMs == null) return null;
  return Math.round(10 * (stats.lastEventMs - stats.firstEventMs) / (stats.eventCount - 1)) / 10;
}

/** 正文可能已截断、关闭落盘或被滚动淘汰。按绝对序号匹配，不能按剩余行数倒推。 */
export function sseTimelineRows(reader, stats) {
  if (!stats || stats.encoded) return reader.rows.slice();
  const rows = reader.rows.slice();
  const times = stats.timeline || [];
  const first = stats.eventCount - times.length + 1;
  for (let i = 0; i < times.length; i++) {
    const number = first + i;
    if (number > reader.count) rows.push({ number, metadataOnly: true });
  }
  const peak = stats.maxGapEvent;
  if (peak != null && !rows.some(row => row.number === peak)) {
    const next = rows.findIndex(row => row.number > peak);
    rows.splice(next === -1 ? rows.length : next, 0, { number: peak, metadataOnly: true });
  }
  return rows.map(row => {
    const n = row.number;
    if (!n) return row;
    const at = times[n - first] ?? (n === 1 ? stats.firstEventMs : n === peak ? stats.maxGapAtMs : null);
    const prev = times[n - first - 1];
    const gap = n === peak ? stats.maxGapMs : at != null && prev != null ? at - prev : null;
    return { ...row, at, gap };
  });
}
