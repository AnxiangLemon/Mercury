import { phaseLabels, record } from './traffic.js'

function size(n) {
  return Number.isSafeInteger(n) && n >= 0 ? n : null
}

/** 摘要和详情共用诊断记录格式。bytes 是收发合计，connect 已包含 TLS。 */
export function sniffTrafficRecord(row) {
  const request = size(row.requestSize), response = size(row.responseSize)
  const bytes = size(row.totalSize) ?? (request == null || response == null ? null : request + response)
  const phases = {}
  for (const key of Object.keys(phaseLabels)) {
    const value = row.timings?.[key]
    if (Number.isFinite(value) && value >= 0) phases[key] = value
  }
  const mime = String(row.contentType || '').split(';', 1)[0].trim()
  return record({
    id: row.id, at: row.timestamp, url: row.url, method: row.method, statusCode: row.statusCode,
    protocol: row.httpVersion, durationMs: row.duration, bytes, phases,
    contentType: /^[\w.+-]+\/[\w.+-]+$/.test(mime) ? mime : '',
  })
}

export function sniffSessionKey(row) {
  return { id: row.id, seq: row.seq, timestamp: row.timestamp }
}

export function sameSniffSession(key, row) {
  return !!key?.id && row?.id === key.id && (!key.seq || row.seq === key.seq)
    && (!key.timestamp || row.timestamp === key.timestamp)
}

export function sniffDiagnosticRecord(row) {
  return {
    ...sniffTrafficRecord(row),
    seq: size(row.seq), timestamp: row.timestamp, streaming: !!row.streaming,
    failed: row.failed === true || !!row.error,
    requestBytes: size(row.requestSize), responseBytes: size(row.responseSize),
  }
}

// 仅返回变化类型和字段名，不把字段值、正文或原始详情留在弹窗状态里。
function headerChanges(before, after) {
  const fields = headers => new Map(Object.entries(headers || {}).map(([key, value]) => [key.toLowerCase(), value]))
  const a = fields(before), b = fields(after)
  const changes = []
  let omitted = 0
  for (const key of new Set([...a.keys(), ...b.keys()])) {
    const kind = !a.has(key) ? 'added' : !b.has(key) ? 'removed' : a.get(key) !== b.get(key) ? 'changed' : ''
    if (!kind) continue
    if (changes.length >= 16) { omitted++; continue }
    const name = /^[a-z0-9_-]{1,80}$/.test(key) ? key : '自定义字段'
    changes.push({ kind, name })
  }
  return { changes, omitted }
}

const previewLimit = 64 * 1024

function compareBody(first, second, side) {
  const key = side + 'Body'
  const empty = row => row[side + 'Size'] === 0 && !row[key] && !row[key + 'Hex']
  if (first.tunneled || second.tunneled || first.wsMessageCount || second.wsMessageCount) return '隧道及 WS 消息不参与正文对比'
  const partial = row => row[key + 'Lazy'] || row[key + 'Truncated'] || (side === 'response' && row.streaming)
  if (empty(first) && empty(second)) return partial(first) || partial(second) ? '暂无可比正文' : '均为空'
  const hasBytes = row => !!row[key + 'Hex'] || empty(row)
  if (hasBytes(first) && hasBytes(second)) {
    const hex = row => (row[key + 'Hex'] || '').slice(0, previewLimit * 2).toLowerCase()
    const a = hex(first), b = hex(second)
    const length = Math.min(a.length, b.length)
    let index = 0
    while (index < length && a[index] === b[index]) index++
    // 较短一端可能只是截断的前缀，不能把缺失的后续字节判为不同。
    if (index < length || (a.length !== b.length && !partial(a.length < b.length ? first : second))) {
      return '第 ' + (Math.floor(index / 2) + 1) + ' 个字节不同'
    }
    if (!length) return '暂无可比正文'
    const limited = row => partial(row) || row[key + 'Hex']?.length > length
    return limited(first) || limited(second) ? '仅预览范围一致' : '已保留字节一致'
  }
  const text = row => !row[key + 'Binary'] && !row[key + 'DecodeFailed'] && typeof row[key] === 'string'
    && !/^\[binary \d+ bytes/i.test(row[key]) && (row[key].length || empty(row))
  if (!text(first) || !text(second)) return '无可比预览'
  const a = first[key], b = second[key]
  const length = Math.min(a.length, b.length, previewLimit)
  let line = 1
  for (let i = 0; i < length; i++) {
    if (a[i] !== b[i]) return '文本预览第 ' + line + ' 行不同'
    if (a[i] === '\n') line++
  }
  return a.length !== b.length && length < previewLimit ? '文本预览长度不同' : '仅预览范围一致'
}

export function compareSniffDetails(first, second) {
  return {
    rows: [sniffDiagnosticRecord(first), sniffDiagnosticRecord(second)],
    sections: [
      { label: '请求', headers: headerChanges(first.headers, second.headers), body: compareBody(first, second, 'request') },
      { label: '响应', headers: headerChanges(first.responseHeaders, second.responseHeaders), body: compareBody(first, second, 'response') },
    ],
  }
}
