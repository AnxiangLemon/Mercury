import * as Native from '../../desktop/api.js'
import {
  applyVariables,
  isRequestNode,
  normalizeCollection,
  normalizeProjectTabs,
  normalizeTree,
  walkTree,
} from '../../utils/requestModel.js'
import { normalizeAuth, applyAuth } from '../../utils/requestAuth.js'

export function responseStorageKey(projectId, requestId) {
  return `${projectId}:${requestId}`
}

export function formatStatusLabel(res) {
  if (!res) return ''
  const code = res.statusCode
  const status = res.status || ''
  if (status && String(status).startsWith(String(code))) return status
  if (status) return `${code} ${status}`.trim()
  return String(code ?? '')
}

export async function loadCollection() {
  const raw = await Native.LoadRequestCollection()
  if (!raw?.trim()) return null
  const data = JSON.parse(raw)
  if (!Array.isArray(data?.projects)) throw new Error('请求集合格式无效')
  // 与原生存储的版本检查一致。旧文件可以不带版本号。
  const { version = 0, projects, activeProjectId, activeId, ...extraFields } = data
  if (!Number.isInteger(version) || version < 0 || version > 2) throw new Error('不支持的请求集合版本')
  // 仅在原工作区保存时带回额外偏好，不改变备份导入的字段或格式。
  return { ...normalizeCollection({ projects, activeProjectId, activeId }), extraFields }
}

export function normalizeProjects(projects, savedActiveId) {
  for (const p of projects) {
    normalizeTree(p.tree)
    normalizeProjectTabs(p, savedActiveId)
    walkTree(p.tree, (n) => {
      if (isRequestNode(n)) n.auth = normalizeAuth(n.auth)
    })
  }
}

export function ensureActiveRequest(projects, activeProjectId, activeId) {
  if (activeId.value) return
  const proj = projects.value.find((p) => p.id === activeProjectId.value) ?? projects.value[0]
  if (!proj) return
  walkTree(proj.tree, (n) => {
    if (!activeId.value && isRequestNode(n)) activeId.value = n.id
  })
}

/** 查询参数：先替换环境变量，再做 URL 编码。 */
export function buildQueryString(params, variables = []) {
  const parts = []
  for (const row of params || []) {
    if (!row.enabled || !row.key?.trim()) continue
    const key = applyVariables(row.key.trim(), variables)
    const value = applyVariables(row.value ?? '', variables)
    parts.push(`${encodeURIComponent(key)}=${encodeURIComponent(value)}`)
  }
  return parts.join('&')
}

function resolveUrl(baseUrl, path, params, variables) {
  let url = applyVariables((path || '').trim(), variables)
  if (!url) return ''
  if (!/^https?:\/\//i.test(url)) {
    const base = applyVariables((baseUrl || '').trim().replace(/\/$/, ''), variables)
    url = base ? `${base}${url.startsWith('/') ? url : `/${url}`}` : url
  }
  const q = buildQueryString(params, variables)
  if (!q) return url
  const sep = url.includes('?') ? '&' : '?'
  return `${url}${sep}${q}`
}

function buildCookieString(rows, variables) {
  const parts = []
  for (const row of rows || []) {
    if (!row.enabled || !row.key?.trim()) continue
    const key = applyVariables(row.key.trim(), variables)
    const value = applyVariables(row.value ?? '', variables)
    parts.push(`${key}=${value}`)
  }
  return parts.join('; ')
}

function hasHeader(headers, name) {
  const target = name.toLowerCase()
  return Object.keys(headers).some((key) => key.toLowerCase() === target)
}

/**
 * 统一构造一次请求（发送与“复制为 cURL”共用，避免两边行为不一致）。
 * @returns {{ url: string, headers: Record<string,string>, body: string, bodyBase64: string }}
 */
export function buildRequestData(req, env) {
  const variables = env?.variables ?? []
  /** @type {Record<string, string>} */
  const headers = {}
  const authResult = applyAuth(req?.auth, variables)
  Object.assign(headers, authResult.headers)

  for (const row of req?.headers || []) {
    if (!row.enabled || !row.key?.trim()) continue
    if (row.key.trim().toLowerCase() === 'cookie') continue
    headers[row.key.trim()] = applyVariables(row.value ?? '', variables)
  }

  const cookieFromTab = buildCookieString(req?.cookies, variables)
  const cookieFromHeader = (req?.headers || [])
    .filter((r) => r.enabled && r.key?.trim().toLowerCase() === 'cookie' && r.value?.trim())
    .map((r) => applyVariables(r.value.trim(), variables))
    .join('; ')
  const cookieMerged = [cookieFromHeader, cookieFromTab].filter(Boolean).join('; ')
  if (cookieMerged) {
    // 用户可能自己写了 cookie 小写 header，先移除再统一写入。
    for (const key of Object.keys(headers)) {
      if (key.toLowerCase() === 'cookie') delete headers[key]
    }
    headers.Cookie = cookieMerged
  }

  const method = (req?.method || 'GET').toUpperCase()
  let body = ''
  let bodyBase64 = ''
  if ((method !== 'GET' && method !== 'HEAD') || req?.settings?.bodyOnGet) {
    if (req?.bodyType === 'json') {
      body = applyVariables(req.body || '', variables)
      if (!hasHeader(headers, 'content-type')) headers['Content-Type'] = 'application/json'
    } else if (req?.bodyType === 'form') {
      body = buildQueryString(req.formRows || [], variables)
      if (!hasHeader(headers, 'content-type')) {
        headers['Content-Type'] = 'application/x-www-form-urlencoded'
      }
    } else if (req?.bodyType === 'raw') {
      body = applyVariables(req.body || '', variables)
    } else if (req?.bodyType === 'binary') {
      bodyBase64 = req.bodyBase64 || ''
      if (!hasHeader(headers, 'content-type')) {
        headers['Content-Type'] = 'application/octet-stream'
      }
    }
  }

  const params = [
    ...(req?.params || []),
    ...(authResult.queryParams || []).map((item) => ({ ...item, enabled: true })),
  ]
  const url = resolveUrl(env?.baseUrl, req?.url, params, variables)
  return { url, headers, body, bodyBase64 }
}
