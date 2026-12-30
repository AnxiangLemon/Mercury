import { isHiddenDissectorFrame } from './dissectorPresentation.js';

function byteLength(hex) {
  return Math.floor(String(hex || '').replace(/[^0-9a-fA-F]/g, '').length / 2);
}

export function compareFrames(a, b) {
  const sa = Number(a.captureSeq) || 0;
  const sb = Number(b.captureSeq) || 0;
  if (sa && sb && sa !== sb) return sa - sb;
  const ta = Date.parse(a.timestamp) || 0;
  const tb = Date.parse(b.timestamp) || 0;
  if (ta !== tb) return ta - tb;
  const ca = a.captureIndex || 0;
  const cb = b.captureIndex || 0;
  if (ca !== cb) return ca - cb;
  const wa = Number(a.wireStart) || 0;
  const wb = Number(b.wireStart) || 0;
  if (wa !== wb) return wa - wb;
  return (a.frameIndex || 0) - (b.frameIndex || 0);
}

/** 按 frameId 合入一批新帧（同 id 覆盖），返回排好序的新数组 */
export function mergeFrames(current, incoming) {
  const byId = new Map(current.map((frame) => [frame.frameId, frame]));
  for (const frame of incoming) byId.set(frame.frameId, frame);
  return [...byId.values()].sort(compareFrames);
}

/** 连续、同方向、尚无帧的分段合成一行，避免一条大消息刷出几十行 */
function mergeWaitingRows(rows) {
  const out = [];
  for (const row of rows) {
    const last = out[out.length - 1];
    if (row.frames.length || !last || last.frames.length ||
      last.direction !== row.direction || last.parseStatus !== row.parseStatus) {
      out.push(row);
      continue;
    }
    out[out.length - 1] = {
      ...last,
      packet: { ...last.packet, payload: (last.packet.payload || '') + (row.packet.payload || '') },
      size: last.size + row.size,
      mergedCount: last.mergedCount + 1,
    };
  }
  return out;
}

/**
 * @typedef {{id: string, timestamp: string, direction: string, size: number, mergedCount: number,
 *   frames: { frameId: string, _index: number }[], parseStatus: string, packet: object | null,
 *   captureSeq: number, originalIndex: number, progress?: { have: number, want: number }}} TimelineRow
 */

/**
 * 把帧挂到其最后一个字节所在的抓包行。
 * @param {{ frames?: any[], packets?: any[], active?: boolean, needMore?: Record<string, { have: number, want: number }> }} input
 *   needMore：各方向解析器最近一次报告的半包进度
 * @returns {TimelineRow[]}
 */
export function buildTimelineRows({ frames = [], packets = [], active = false, needMore = {} }) {
  const frameIndexById = new Map();
  frames.forEach((frame, index) => frameIndexById.set(frame.frameId, index));

  const byEndPacket = new Map();
  const mergedPacketIds = new Set();
  const captureIdsByEndPacket = new Map();
  const unmapped = [];
  for (const frame of frames) {
    const captureIds = Array.isArray(frame.captureIds) ? frame.captureIds.filter(Boolean) : [];
    for (const id of captureIds) {
      if (id !== frame.endCaptureId) mergedPacketIds.add(id);
    }
    if (!frame.endCaptureId) {
      unmapped.push(frame);
      continue;
    }
    const list = byEndPacket.get(frame.endCaptureId) || [];
    list.push(frame);
    byEndPacket.set(frame.endCaptureId, list);
    const ids = captureIdsByEndPacket.get(frame.endCaptureId) || new Set();
    for (const id of captureIds) ids.add(id);
    ids.add(frame.endCaptureId);
    captureIdsByEndPacket.set(frame.endCaptureId, ids);
  }

  const packetById = new Map(packets.map((packet) => [packet.id, packet]));
  const packetRows = packets.map((packet, originalIndex) => {
    const packetFrames = byEndPacket.get(packet.id) || [];
    const contributingIds = captureIdsByEndPacket.get(packet.id) || new Set([packet.id]);
    let aggregateSize = 0;
    for (const id of contributingIds) {
      aggregateSize += Number(packetById.get(id)?.payloadSize) || 0;
    }
    return {
      id: packet.id,
      packet,
      timestamp: packet.timestamp || '',
      captureSeq: Number(packet.captureSeq) || 0,
      direction: packet.direction || '',
      size: aggregateSize || Number(packet.payloadSize) || 0,
      mergedCount: Math.max(0, contributingIds.size - 1),
      frames: packetFrames.map((frame) => ({
        ...frame,
        _index: frameIndexById.get(frame.frameId) ?? -1,
      })),
      parseStatus: packetFrames.length
        ? packetFrames.some((frame) => frame.parseStatus === 'error')
          ? 'error'
          : 'parsed'
        : mergedPacketIds.has(packet.id)
          ? 'merged'
          : active
            ? 'pending'
            : 'unparsed',
      originalIndex,
    };
  }).filter((row) => {
    // 已合并到后续帧的抓包行不展示
    if (row.frames.length === 0 && row.parseStatus === 'merged') return false;
    // 仅隐藏解析器显式标记的帧
    if (row.frames.length > 0 && row.frames.every(isHiddenDissectorFrame)) return false;
    return true;
  }).map((row) => ({
    ...row,
    frames: row.frames.filter((frame) => !isHiddenDissectorFrame(frame)),
  }));
  packetRows.sort((a, b) => {
    if (a.captureSeq && b.captureSeq && a.captureSeq !== b.captureSeq) {
      return a.captureSeq - b.captureSeq;
    }
    const ta = Date.parse(a.timestamp) || 0;
    const tb = Date.parse(b.timestamp) || 0;
    if (ta !== tb) return ta - tb;
    return a.originalIndex - b.originalIndex;
  });

  // 同方向后面已有帧时，前面的空行是重传/保活等，不会再等到数据
  const passed = new Set();
  for (const row of packetRows.toReversed()) {
    if (row.frames.length) passed.add(row.direction);
    else if (row.parseStatus === 'pending' && passed.has(row.direction)) row.parseStatus = 'unparsed';
  }

  const rows = mergeWaitingRows(packetRows);
  // 只有各方向流尾的分段才是半包；have 小于该行说明进度已过期
  for (const direction of ['out', 'in']) {
    const progress = needMore[direction];
    const tail = rows.findLast((row) => row.direction === direction);
    if (!progress || !tail || tail.frames.length) continue;
    if (progress.want > progress.have && progress.have >= tail.size) tail.progress = progress;
  }

  for (const frame of unmapped) {
    if (isHiddenDissectorFrame(frame)) continue;
    rows.push({
      id: `unmapped-${frame.frameId}`,
      packet: null,
      timestamp: frame.timestamp || '',
      captureSeq: Number(frame.captureSeq) || 0,
      direction: frame.direction || '',
      size: byteLength(frame.wireHex),
      mergedCount: 0,
      frames: [{ ...frame, _index: frameIndexById.get(frame.frameId) ?? -1 }],
      parseStatus: 'unmapped',
      originalIndex: rows.length,
    });
  }
  return rows;
}
