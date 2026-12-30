// Only report numeric measurements. Never forward identifiers, URLs, headers
// or the contents of a request or an event onto this channel.
const kinds = new Set(['WS', 'SSE', 'gRPC'])
const stages = new Set(['open', 'send', 'receive', 'done', 'error', 'close'])
const batches = new Map()
const encoder = new TextEncoder()
export const utf8Length = text => encoder.encode(text).byteLength

function publish(detail) {
  window.dispatchEvent(new CustomEvent('mercury:client-activity', { detail }))
}

function flush(key) {
  const batch = batches.get(key)
  if (!batch) return
  clearTimeout(batch.timer)
  batches.delete(key)
  if (batch.pending) publish(batch.pending)
}

/**
 * First message passes immediately. Coalesce bursts for 100 ms per direction.
 * @param {string} kind
 * @param {string} stage
 * @param {{at?:number,bytes?:number,count?:number,durationMs?:number,status?:number}} metrics
 */
export function clientActivity(kind, stage, metrics = {}) {
  if (typeof window === 'undefined' || !kinds.has(kind) || !stages.has(stage)) return
  const { at, bytes, count, durationMs, status } = metrics
  /** @type {Record<string, any>} */
  const detail = { kind, stage, at: Number.isSafeInteger(at) && at > 0 ? at : Date.now() }
  if (Number.isFinite(durationMs) && durationMs >= 0) detail.durationMs = durationMs
  if (Number.isInteger(status) && status >= 0 && status <= 65535) detail.status = status
  if (stage !== 'send' && stage !== 'receive') {
    flush(kind + ':send')
    flush(kind + ':receive')
    publish(detail)
    return
  }
  if (!Number.isSafeInteger(bytes) || bytes < 0) return
  detail.bytes = bytes
  detail.count = Number.isSafeInteger(count) && count > 0 ? count : 1
  const key = kind + ':' + stage
  const batch = batches.get(key)
  if (batch) {
    if (batch.pending) {
      batch.pending.count += detail.count
      batch.pending.bytes += detail.bytes
      batch.pending.at = detail.at
    } else batch.pending = detail
    return
  }
  batches.set(key, { pending: null, timer: setTimeout(() => flush(key), 100) })
  publish(detail)
}

/** A Tauri command can complete before the last message arrives. Use native
 * totals to include unseen frames without counting delivered messages twice. */
export function streamActivity(kind) {
  let opened = false
  let finished = false
  let received = 0
  let bytes = 0
  const start = performance.now()
  function open(info) {
    if (opened || finished) return
    opened = true
    clientActivity(kind, 'open', { at: info.at, status: info.httpStatus || info.statusCode })
    if (info.sentCount > 0) clientActivity(kind, 'send', { at: info.at, count: info.sentCount, bytes: info.sentBytes })
  }
  function receive(info) {
    if (finished || !opened || !Number.isSafeInteger(info.bytes) || info.bytes < 0) return
    received++
    bytes += info.bytes
    clientActivity(kind, 'receive', { at: info.at, bytes: info.bytes })
  }
  function finish(info) {
    if (finished) return
    const grpc = kind === 'gRPC'
    if (!opened && (grpc ? info.httpStatus : info.stream)) open(info)
    if (!opened && !grpc) return
    finished = true
    if (info.receivedCount > received && info.receivedBytes >= bytes) {
      clientActivity(kind, 'receive', { bytes: info.receivedBytes - bytes, count: info.receivedCount - received })
    }
    const status = grpc ? (info.grpcStatus >= 0 ? info.grpcStatus : info.httpStatus || undefined) : info.statusCode
    const cancelled = info.streamCancelled || info.error === '请求已取消' || (grpc && status === 1)
    const failed = info.error || info.streamError || (grpc && status !== 0)
    clientActivity(kind, cancelled ? 'close' : failed ? 'error' : 'done', {
      status, durationMs: info.timings?.total ?? info.durationMs ?? performance.now() - start,
    })
  }
  return { open, receive, finish }
}
