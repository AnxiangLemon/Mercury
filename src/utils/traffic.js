import { APP_NAME, APP_VERSION } from '../appInfo.js'

const methods = new Set(['GET', 'HEAD', 'OPTIONS', 'POST', 'PUT', 'PATCH', 'DELETE', 'TRACE', 'CONNECT'])
const versions = new Set(['HTTP/1.0', 'HTTP/1.1', 'HTTP/2', 'HTTP/2.0', 'HTTP/3', 'h2', 'h3'])

// Mercury v3 used short protocol labels. Match its HAR representation.
const legacyProtocols = new Map([['HTTP1','HTTP/1.1'],['HTTP2','HTTP/2.0'],['HTTP3','HTTP/3']])
export const phaseLabels = Object.freeze({blocked:'准备',dns:'DNS',connect:'连接',ssl:'TLS',send:'发送',wait:'等待',receive:'接收'})

export function record(row) {
  let host = '', path = '', url = ''
  try {
    const parsed = new URL(row.url)
    if (['http:', 'https:', 'ws:', 'wss:'].includes(parsed.protocol)) {
      host = parsed.host
      path = parsed.pathname
      url = parsed.origin + path
    }
  } catch { /* Only show valid HTTP URLs, without userinfo, query, or fragment. */ }
  const date = new Date(row.at ?? '')
  const at = Number.isFinite(date.getTime()) ? date.toISOString() : ''
  const status = Number(row.statusCode)
  const protocol = legacyProtocols.get(row.protocol) ?? row.protocol
  return {
    id: row.id, at, host, path, url,
    method: methods.has(row.method) ? row.method : 'OTHER',
    protocol: versions.has(protocol) ? protocol : '',
    status: Number.isInteger(status) && status >= 100 && status < 600 ? status : 0,
    ms: Number.isFinite(row.durationMs) && row.durationMs >= 0 ? Math.round(row.durationMs * 10) / 10 : null,
    bytes: Number.isSafeInteger(row.bytes) && row.bytes >= 0 ? row.bytes : null,
    contentType: row.contentType || '', phases: row.phases || {},
  }
}

export function filterRows(rows, query, status, method = '', host = '') {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean)
  return rows.filter(r => {
    if (method && r.method !== method) return false
    if (host && r.host !== host) return false
    // A transport can fail after a valid HTTP status has already arrived.
    if (status !== 'all' && !(status === '0' && r.failed) && Math.floor(r.status / 100) !== Number(status)) return false
    if (!words.length) return true
    const text = [r.method, r.url, r.status, r.protocol, r.contentType].join(' ').toLowerCase()
    return words.every(word => text.includes(word))
  })
}

/** Rebuild from an allowlist. Never serialize the original objects. */
export function anonymousHar(rows) {
  const hosts = new Map()
  const entries = rows.map(r => {
    if (!hosts.has(r.host)) hosts.set(r.host, 'site-' + (hosts.size + 1) + '.invalid')
    const httpVersion = versions.has(r.protocol) ? r.protocol : ''
    const timings = {}
    let hasPhase = false
    for (const key of ['blocked', 'dns', 'connect', 'ssl', 'send', 'wait', 'receive']) {
      const ms = r.phases?.[key]
      const valid = Number.isFinite(ms) && ms >= 0
      hasPhase ||= valid
      timings[key] = valid ? ms : -1
    }
    if (!hasPhase) {
      timings.send = 0
      timings.wait = 0
      timings.receive = 0
      timings._mercuryUnattributed = Number.isFinite(r.ms) && r.ms >= 0 ? r.ms : 0
    }
    // Sniff displays the total transferred bytes. HAR content.size is response-only.
    const response = Object.hasOwn(r, 'responseBytes') ? r.responseBytes : r.bytes
    const size = Number.isSafeInteger(response) && response >= 0 ? response : -1
    const sizes = { headersSize: -1, bodySize: -1 }
    const empty = { cookies: [], headers: [], httpVersion, ...sizes }
    return {
      startedDateTime: r.at || '1970-01-01T00:00:00.000Z',
      time: r.ms ?? -1,
      request: { ...empty, method: methods.has(r.method) ? r.method : 'OTHER', url: 'https://' + hosts.get(r.host) + '/', queryString: [] },
      response: { ...empty, status: r.status, statusText: '', redirectURL: '', content: { size, mimeType: '' } },
      cache: {}, timings,
    }
  })
  return { log: { version: '1.2', creator: { name: APP_NAME, version: APP_VERSION }, entries } }
}

export function statistics(rows) {
  const times = rows.map(r=>r.ms).filter(Number.isFinite).sort((a,b)=>a-b)
  const total = times.reduce((sum,v)=>sum+v,0)
  return {
    mean: times.length ? Math.round(total*10/times.length)/10 : null,
    p95: times.length ? times[Math.ceil(times.length*.95)-1] : null,
    errors: rows.filter(r=>r.failed || !r.status || r.status >= 400).length,
    sites: new Set(rows.map(r=>r.host).filter(Boolean)).size,
  }
}


export function compareMetrics(first, second, archive = false, { capture = false, totalBytes = false } = {}) {
  const measured = n => Number.isFinite(n) && n >= 0 ? n : null
  const row = (key, name, unit, a, b) => ({
    key, name, unit, a, b,
    delta: a == null || b == null ? null : Math.round((b - a) * 100) / 100,
  })
  const result = [row('ms', '总耗时', 'ms', measured(first.ms), measured(second.ms))]
  for (const [key, label] of Object.entries(phaseLabels)) {
    const a = measured(first.phases?.[key]), b = measured(second.phases?.[key])
    if (a == null && b == null) continue
    result.push(row(key, key === 'blocked' && archive ? '排队' : label, 'ms', a, b))
  }
  if (capture) {
    result.push(row('requestBytes', '请求大小', 'B', measured(first.requestBytes), measured(second.requestBytes)))
    result.push(row('responseBytes', '响应大小', 'B', measured(first.responseBytes), measured(second.responseBytes)))
  }
  result.push(row('bytes', capture || totalBytes ? '收发合计' : '响应大小', 'B', measured(first.bytes), measured(second.bytes)))
  return result
}
