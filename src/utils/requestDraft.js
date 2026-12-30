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

export function draftToRequest(draft) {
  const req = createBlankRequest()
  const method = draft.method || 'GET'
  const host = draft.host || ''
  const path = draft.path || ''
  req.name = `${method} ${host}${path}`.slice(0, 80)
  req.method = method

  const { base, params } = splitUrl(draft.url || '')
  req.url = base || draft.url || ''
  req.params = params

  let cookieHeader = ''
  req.headers = Object.entries(draft.headers || {})
    .filter(([key, value]) => {
      if (key.toLowerCase() === 'cookie') {
        cookieHeader = value
        return false
      }
      return !SKIP_HEADERS.has(key.toLowerCase())
    })
    .map(([key, value]) => ({ key, value, enabled: true }))

  const hdr = draft.headers || {}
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

  req.settings = normalizeSettings(draft.settings)
  const body = draft.requestBody || ''
  if ((body || draft.bodyBase64) && (method === 'GET' || method === 'HEAD')) req.settings.bodyOnGet = true
  if (draft.bodyBase64) {
    req.bodyType = 'binary'
    req.bodyBase64 = draft.bodyBase64
    req.bodyFileName = 'body.bin'
    req.bodySize = Math.floor((draft.bodyBase64.replace(/=+$/, '').length * 3) / 4)
  } else if (body) {
    const ct = (
      draft.headers?.['Content-Type'] ||
      draft.headers?.['content-type'] ||
      draft.contentType ||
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
