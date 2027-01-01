import * as GoApp from '@/desktop/api';

/** 每轮只追到第一页所见的尾帧，避免高频流不断延长本轮请求。 */
export async function readWsUpdates(id, existing, current) {
  let frames = existing;
  let cursor = frames.at(-1)?.index ?? null;
  let end = null;
  while (current()) {
    const page = await GoApp.GetCaptureWsPage(id, cursor, 128);
    if (!current()) return null;
    if (page.reset || page.firstIndex == null) frames = [];
    else if (frames.length && frames[0].index < page.firstIndex) {
      const first = frames.findIndex(frame => frame.index >= page.firstIndex);
      frames = first < 0 ? [] : frames.slice(first);
    }
    if (end == null) end = page.lastIndex;
    const next = page.frames.at(-1)?.index;
    if (page.hasMore && (next == null || (!page.reset && cursor != null && next <= cursor))) {
      throw new Error('WebSocket 消息游标没有前进');
    }
    if (page.frames.length) {
      if (frames === existing) frames = existing.slice();
      frames.push(...page.frames);
    }
    if (!page.hasMore || next >= end) {
      return { frames, summary: page.summary, pending: page.hasMore };
    }
    cursor = next;
  }
  return null;
}
