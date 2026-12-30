import { applyVariables } from './requestModel.js'

/** @typedef {'none'|'bearer'|'basic'|'apiKey'} AuthType */

export function createDefaultAuth() {
  return {
    type: 'none',
    token: '',
    username: '',
    password: '',
    key: '',
    value: '',
    keyIn: 'header',
  }
}

export function normalizeAuth(auth) {
  if (!auth || typeof auth !== 'object') return createDefaultAuth()
  return {
    ...createDefaultAuth(),
    ...auth,
    type: auth.type || 'none',
    keyIn: auth.keyIn === 'query' ? 'query' : 'header',
  }
}

/** btoa 只接受 Latin-1，Basic 用户名/密码含中文时会直接抛错。 */
function base64Utf8(text) {
  const bytes = new TextEncoder().encode(text)
  let binary = ''
  for (const byte of bytes) binary += String.fromCharCode(byte)
  return btoa(binary)
}

/** @returns {{ headers: Record<string,string>, queryParams: { key:string, value:string }[] }} */
export function applyAuth(auth, vars = []) {
  const normalized = normalizeAuth(auth)
  /** @type {Record<string, string>} */
  const headers = {}
  const queryParams = []
  if (normalized.type === 'none') return { headers, queryParams }

  if (normalized.type === 'bearer') {
    const token = applyVariables(normalized.token || '', vars)
    if (token) headers.Authorization = `Bearer ${token}`
  } else if (normalized.type === 'basic') {
    const user = applyVariables(normalized.username || '', vars)
    const pass = applyVariables(normalized.password || '', vars)
    if (user || pass) {
      headers.Authorization = `Basic ${base64Utf8(`${user}:${pass}`)}`
    }
  } else if (normalized.type === 'apiKey') {
    const key = (normalized.key || '').trim()
    const val = applyVariables(normalized.value || '', vars)
    if (key && val) {
      if (normalized.keyIn === 'query') queryParams.push({ key, value: val })
      else headers[key] = val
    }
  }
  return { headers, queryParams }
}

/** 从 Authorization 头推断 auth 配置 */
export function authFromAuthorization(value) {
  if (!value) return null
  const v = value.trim()
  if (/^bearer\s+/i.test(v)) {
    return { type: 'bearer', token: v.replace(/^bearer\s+/i, '') }
  }
  if (/^basic\s+/i.test(v)) {
    try {
      const decoded = atob(v.replace(/^basic\s+/i, ''))
      const idx = decoded.indexOf(':')
      if (idx >= 0) {
        return {
          type: 'basic',
          username: decoded.slice(0, idx),
          password: decoded.slice(idx + 1),
        }
      }
    } catch {
      /* ignore */
    }
  }
  return null
}
