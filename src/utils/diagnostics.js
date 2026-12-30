/** Presentation helpers for metadata. Do not copy unknown fields into a report. */
const protocols = new Set(['WS', 'SSE', 'gRPC'])
export const eventNames = {
  open: '连接', send: '发送', receive: '接收', done: '完成', error: '错误', close: '关闭',
}
const validCount = n => Number.isSafeInteger(n) && n >= 0
export function activityRow(input, id) {
  if (!input || !protocols.has(input.kind) || !Object.hasOwn(eventNames, input.stage)) return null
  const { kind, stage, at, status, durationMs, bytes, count } = input
  if (!Number.isFinite(at) || at < 0 || at > 8.64e15 || typeof stage !== 'string') return null
  return {
    id, kind, stage, at,
    status: validCount(status) && status <= 65535 ? status : null,
    count: validCount(count) && count > 0 ? count : 1,
    durationMs: Number.isFinite(durationMs) && durationMs >= 0 ? Math.round(durationMs * 10) / 10 : null,
    bytes: validCount(bytes) ? bytes : null,
  }
}

export function summarizeEvents(rows) {
  let sent = 0, received = 0, faults = 0, bytes = 0, measured = false
  for (const e of rows) {
    if (e.stage === 'send') sent += e.count
    if (e.stage === 'receive') received += e.count
    if (e.stage === 'error') faults++
    if ((e.stage === 'send' || e.stage === 'receive') && e.bytes != null) {
      measured = true
      bytes += e.bytes
    }
  }
  return { sent, received, faults, bytes: measured ? bytes : null }
}

export function activityReport(items) {
  const rows = items.map((e,i) => activityRow(e,i)).filter(Boolean).sort((a,b)=>a.at-b.at)
  const start = rows[0]?.at ?? 0
  return {
    type: 'mercury-client-activity', version: 1,
    events: rows.map(({at,kind,stage,status,count,durationMs,bytes}) =>
      ({ offsetMs: at-start, kind, stage, status, count, durationMs, bytes })),
  }
}

export function traceReport(trace) {
  const origin = trace.bins[0]?.startMs ?? 0
  return {
    type: 'mercury-traffic-stats', version: 1, format: trace.format,
    packets: trace.packets, bytes: trace.bytes, capturedBytes: trace.capturedBytes,
    truncated: trace.truncated, untimed: trace.untimed,
    durationMs: trace.firstMs == null || trace.lastMs == null ? null : trace.lastMs - trace.firstMs,
    links: trace.links.map(({type,packets,bytes})=>({ type, packets, bytes })),
    bins: trace.bins.map(({startMs,endMs,packets,bytes})=>
      ({ startMs:startMs-origin, endMs:endMs-origin, packets, bytes })),
  }
}

const counters = ['received', 'sent', 'rxPackets', 'txPackets', 'discarded', 'errors']

// Restart the baseline after suspend, a changed network, or a reset counter.
export function usageInterval(previous, current) {
  if (!previous || !current || !current.adapters || previous.generation !== current.generation ||
      previous.physical !== current.physical || previous.adapters !== current.adapters) return null
  const durationMs = current.tickMs - previous.tickMs
  if (!Number.isFinite(durationMs) || durationMs <= 0 || durationMs > 10_000) return null
  const diff = {}
  for (const key of counters) {
    if (!validCount(previous[key]) || !validCount(current[key]) || current[key] < previous[key]) return null
    diff[key] = current[key] - previous[key]
  }
  return {
    durationMs, received: diff.received, sent: diff.sent, rxPackets: diff.rxPackets, txPackets: diff.txPackets,
    discarded: diff.discarded, errors: diff.errors, rxRate: diff.received*1000/durationMs, txRate: diff.sent*1000/durationMs,
  }
}

export function usageReport(rows) {
  let offsetMs = 0
  return {
    type: 'mercury-network-usage', version: 1,
    intervals: rows.map(({durationMs,received,sent,rxPackets,txPackets,discarded,errors})=>{
      const entry = { offsetMs, durationMs, received, sent, rxPackets, txPackets, discarded, errors }
      offsetMs += durationMs
      return entry
    }),
  }
}

export function quantity(n) {
  return Number.isFinite(n) ? n.toLocaleString('zh-CN',{maximumFractionDigits:2}) : '—'
}

export function size(n) {
  if (!Number.isFinite(n) || n < 0) return '—'
  const units = ['B','KiB','MiB','GiB','TiB','PiB']
  let index = 0
  while (n >= 1024 && index < units.length - 1) { n /= 1024; index++ }
  return quantity(n) + ' ' + units[index]
}
