import { createBlankRequest, tryPrettyJson } from '@/utils/swagger'
import { normalizeSettings } from '@/utils/requestSettings'
import { createDefaultAuth, authFromAuthorization } from '@/utils/requestAuth'

const SKIP_HEADERS = new Set([
  'host',
  'content-length',
  'connection',
  'transfer-encoding',
  'proxy-connection',
])

function splitUrl(url) {
  if (!url) return { base: '', params: [] }
  try {
    const u = new URL(url)
    const base = `${u.origin}${u.pathname}`
    const params = [...u.searchParams.entries()].map(([key, value]) => ({
      key,
      value,
      enabled: true,
    }))
    return { base, params }
  } catch {
    return { base: url, params: [] }
  }
}

function parseFormBody(body) {
  try {
    const params = new URLSearchParams(body)
    return [...params.entries()].map(([key, value]) => ({ key, value, enabled: true }))
  } catch {
    return []
  }
}

export function sessionToRequest(session) {
  const req = createBlankRequest()
  const method = session.method || 'GET'
  const host = session.host || ''
  const path = session.path || ''
  req.name = `${method} ${host}${path}`.slice(0, 80)
  req.method = method

  const { base, params } = splitUrl(session.url || '')
  req.url = base || session.url || ''
  req.params = params

  let cookieHeader = ''
  req.headers = Object.entries(session.headers || {})
    .filter(([key, value]) => {
      if (key.toLowerCase() === 'cookie') {
        cookieHeader = value
        return false
      }
      return !SKIP_HEADERS.has(key.toLowerCase())
    })
    .map(([key, value]) => ({ key, value, enabled: true }))

  const hdr = session.headers || {}
  const authFromHeader = authFromAuthorization(hdr.Authorization || hdr.authorization)
  if (authFromHeader) {
    req.auth = { ...createDefaultAuth(), ...authFromHeader }
    req.headers = req.headers.filter((r) => r.key?.toLowerCase() !== 'authorization')
  }

  if (cookieHeader) {
    req.cookies = cookieHeader
      .split(';')
      .map((p) => p.trim())
      .filter(Boolean)
      .map((p) => {
        const idx = p.indexOf('=')
        if (idx < 0) return { key: p, value: '', enabled: true }
        return { key: p.slice(0, idx).trim(), value: p.slice(idx + 1), enabled: true }
      })
  }

  req.settings = normalizeSettings(session.settings)
  const body = session.requestBody || ''
  if ((body || session.bodyBase64) && (method === 'GET' || method === 'HEAD')) req.settings.bodyOnGet = true
  if (session.bodyBase64) {
    req.bodyType = 'binary'
    req.bodyBase64 = session.bodyBase64
    req.bodyFileName = 'body.bin'
    req.bodySize = Math.floor((session.bodyBase64.replace(/=+$/, '').length * 3) / 4)
  } else if (body) {
    const ct = (
      session.headers?.['Content-Type'] ||
      session.headers?.['content-type'] ||
      session.contentType ||
      ''
    ).toLowerCase()
    if (ct.includes('json')) {
      req.bodyType = 'json'
      req.body = tryPrettyJson(body)
    } else if (ct.includes('x-www-form-urlencoded')) {
      req.bodyType = 'form'
      req.formRows = parseFormBody(body)
    } else {
      req.bodyType = 'raw'
      req.body = body
    }
  }

  return req
}
