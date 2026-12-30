import { createBlankRequest, newId, tryPrettyJson } from './swagger.js'
import { createFolder } from './requestModel.js'
import { createDefaultAuth, authFromAuthorization } from './requestAuth.js'

function parseHeaderLine(line) {
  const idx = line.indexOf(':')
  if (idx < 0) return { key: line.trim(), value: '' }
  return { key: line.slice(0, idx).trim(), value: line.slice(idx + 1).trim() }
}

function safeDecode(text) {
  try {
    return decodeURIComponent(text.replace(/\+/g, ' '))
  } catch {
    return text
  }
}

/**
 * 拆分 URL 与查询参数。保留协议与主机（不依赖环境 baseUrl），
 * 也保留 {{base_url}} 这类变量前缀，否则导入后请求目标会丢失。
 */
function splitUrlParts(rawUrl) {
  const text = String(rawUrl ?? '').trim()
  if (!text) return { url: '', params: [] }
  const hashIdx = text.indexOf('#')
  const beforeHash = hashIdx >= 0 ? text.slice(0, hashIdx) : text
  const hash = hashIdx >= 0 ? text.slice(hashIdx) : ''
  const qIdx = beforeHash.indexOf('?')
  if (qIdx < 0) return { url: text, params: [] }
  const params = []
  for (const part of beforeHash.slice(qIdx + 1).split('&')) {
    if (!part) continue
    const eq = part.indexOf('=')
    const key = eq >= 0 ? part.slice(0, eq) : part
    const value = eq >= 0 ? part.slice(eq + 1) : ''
    params.push({ key: safeDecode(key), value: safeDecode(value), enabled: true })
  }
  return { url: `${beforeHash.slice(0, qIdx)}${hash}`, params }
}

function parseCookieString(value) {
  return String(value || '')
    .split(';')
    .map((p) => p.trim())
    .filter(Boolean)
    .map((p) => {
      const idx = p.indexOf('=')
      if (idx < 0) return { key: p, value: '', enabled: true }
      return { key: p.slice(0, idx).trim(), value: p.slice(idx + 1), enabled: true }
    })
}

/** 处理各终端的续行符：bash `\`、cmd `^`、PowerShell 反引号 */
function normalizeCurlInput(input) {
  let text = String(input || '').replace(/\r\n?/g, '\n')
  if (/\^\n/.test(text) || /\^"/.test(text)) {
    // Chrome「复制为 cURL (cmd)」：^ 是 cmd 转义符，去掉后即普通双引号写法
    text = text.replace(/\^\n/g, ' ').replace(/\^(.)/g, '$1')
  }
  return text.replace(/\\\n/g, ' ').replace(/`\n/g, ' ').trim()
}

const ANSI_C_ESCAPES = {
  n: '\n', t: '\t', r: '\r', '\\': '\\', "'": "'", '"': '"',
  a: '\x07', b: '\b', e: '\x1b', f: '\f', v: '\v',
}

function decodeAnsiC(text) {
  return text.replace(/\\(x[0-9a-fA-F]{1,2}|u[0-9a-fA-F]{4}|[0-7]{1,3}|.)/g, (m, c) => {
    if (c[0] === 'x' || c[0] === 'u') return String.fromCharCode(parseInt(c.slice(1), 16))
    if (/^[0-7]+$/.test(c)) return String.fromCharCode(parseInt(c, 8))
    return ANSI_C_ESCAPES[c] ?? m
  })
}

/** 按 POSIX shell 规则切词：引号段与相邻文本拼成同一参数，引号内空白与换行原样保留 */
function tokenizeCurl(str) {
  const tokens = []
  let cur = ''
  let has = false
  let i = 0
  while (i < str.length) {
    const ch = str[i]
    if (/\s/.test(ch)) {
      if (has) tokens.push(cur)
      cur = ''
      has = false
      i++
      continue
    }
    has = true
    if (ch === "'") {
      const end = str.indexOf("'", i + 1)
      const stop = end < 0 ? str.length : end
      cur += str.slice(i + 1, stop)
      i = stop + 1
    } else if (ch === '$' && str[i + 1] === "'") {
      let j = i + 2
      let raw = ''
      while (j < str.length && str[j] !== "'") {
        if (str[j] === '\\' && j + 1 < str.length) {
          raw += str[j] + str[j + 1]
          j += 2
        } else {
          raw += str[j++]
        }
      }
      cur += decodeAnsiC(raw)
      i = j + 1
    } else if (ch === '"') {
      let j = i + 1
      while (j < str.length && str[j] !== '"') {
        if (str[j] === '\\' && j + 1 < str.length && '"\\$`'.includes(str[j + 1])) {
          cur += str[j + 1]
          j += 2
        } else {
          cur += str[j++]
        }
      }
      i = j + 1
    } else if (ch === '\\' && i + 1 < str.length) {
      cur += str[i + 1]
      i += 2
    } else {
      cur += ch
      i++
    }
  }
  if (has) tokens.push(cur)
  return tokens
}

/** 带参数、但与请求内容无关的 curl 选项：跳过其参数值，避免被误当成 URL */
const CURL_FLAGS_WITH_VALUE = new Set([
  '-o', '--output', '-x', '--proxy', '-U', '--proxy-user', '-m', '--max-time',
  '--connect-timeout', '-w', '--write-out', '-E', '--cert', '--key', '--cacert',
  '--capath', '--resolve', '--connect-to', '-r', '--range', '-c', '--cookie-jar',
  '-T', '--upload-file', '--retry', '--retry-delay', '--retry-max-time', '-K',
  '--config', '--interface', '--limit-rate', '-y', '--speed-time', '-Y',
  '--speed-limit', '--max-redirs', '--cert-type', '--key-type', '--pass',
  '--ciphers', '--tls-max', '--dns-servers', '--local-port', '-z', '--time-cond',
  '--proxy-header', '--unix-socket', '--abstract-unix-socket',
])

function looksLikeFormBody(body) {
  return /^[^=&\s{[]+=[^&\s]*(&[^=&\s]+=[^&\s]*)*$/.test(body.trim())
}

function findHeader(headers, name) {
  const target = name.toLowerCase()
  const key = Object.keys(headers).find((k) => k.toLowerCase() === target)
  return key ? headers[key] : undefined
}

function kvFromAssignment(part) {
  const eq = part.indexOf('=')
  return eq >= 0
    ? { key: part.slice(0, eq), value: part.slice(eq + 1), enabled: true }
    : { key: part, value: '', enabled: true }
}

/**
 * 解析 cURL 命令为请求对象（支持 bash / cmd / PowerShell 复制格式）
 * @param {string} input
 */
export function parseCurl(input) {
  const text = normalizeCurlInput(input)
  if (!text) throw new Error('请输入 cURL 命令')

  const tokens = tokenizeCurl(text)
  if (/^curl(\.exe)?$/i.test(tokens[0] || '')) tokens.shift()

  let method = ''
  const headers = {}
  const dataParts = []
  let url = ''
  let basicUser = ''
  let basicPass = ''
  const formRows = []
  const cookieParts = []
  let useGetQuery = false
  let isJsonFlag = false

  for (let i = 0; i < tokens.length; i++) {
    let t = tokens[i]
    let inlineValue
    // 支持 --flag=value 写法
    const eqMatch = /^(--[a-z0-9-]+)=([\s\S]*)$/i.exec(t)
    if (eqMatch) {
      t = eqMatch[1]
      inlineValue = eqMatch[2]
    }
    const next = () => (inlineValue !== undefined ? inlineValue : tokens[++i] ?? '')

    if (t === '-X' || t === '--request') {
      method = next().toUpperCase()
    } else if (/^-X[A-Za-z]+$/.test(t)) {
      method = t.slice(2).toUpperCase()
    } else if (t === '-H' || t === '--header') {
      const { key, value } = parseHeaderLine(next())
      if (!key) continue
      if (key.toLowerCase() === 'cookie') cookieParts.push(value)
      else headers[key] = value
    } else if (['-d', '--data', '--data-raw', '--data-binary', '--data-ascii'].includes(t)) {
      dataParts.push(next())
    } else if (t === '--json') {
      dataParts.push(next())
      isJsonFlag = true
    } else if (t === '--data-urlencode' || t === '-F' || t === '--form' || t === '--form-string') {
      formRows.push(kvFromAssignment(next()))
    } else if (t === '-G' || t === '--get') {
      useGetQuery = true
    } else if (t === '-I' || t === '--head') {
      method = 'HEAD'
    } else if (t === '-u' || t === '--user') {
      const cred = next()
      const idx = cred.indexOf(':')
      basicUser = idx >= 0 ? cred.slice(0, idx) : cred
      basicPass = idx >= 0 ? cred.slice(idx + 1) : ''
    } else if (t === '-b' || t === '--cookie') {
      const v = next()
      if (v.includes('=')) cookieParts.push(v)
    } else if (t === '-A' || t === '--user-agent') {
      headers['User-Agent'] = next()
    } else if (t === '-e' || t === '--referer') {
      headers.Referer = next()
    } else if (t === '--url') {
      url = next()
    } else if (CURL_FLAGS_WITH_VALUE.has(t)) {
      next()
    } else if (/^https?:\/\//i.test(t)) {
      url = t
    } else if (!t.startsWith('-') && !url) {
      url = t
    }
  }

  if (!url) throw new Error('未找到 URL')

  const body = dataParts.join('&')
  if (!method) method = useGetQuery ? 'GET' : (body || formRows.length ? 'POST' : 'GET')
  if (isJsonFlag) {
    if (!findHeader(headers, 'content-type')) headers['Content-Type'] = 'application/json'
    if (!findHeader(headers, 'accept')) headers.Accept = 'application/json'
  }

  const req = createBlankRequest()
  req.method = method

  const { url: path, params } = splitUrlParts(url)
  req.url = path
  req.params = params
  req.name = `${method} ${path}`.slice(0, 80)

  if (useGetQuery) {
    const extra = [...formRows]
    if (body) extra.push(...splitUrlParts(`?${body}`).params)
    req.params = [...req.params, ...extra]
    req.bodyType = 'none'
  } else if (formRows.length && !body) {
    req.bodyType = 'form'
    req.formRows = formRows
  } else if (body) {
    const ct = (findHeader(headers, 'content-type') || '').toLowerCase()
    const trimmed = body.trim()
    if (ct.includes('json') || (!ct && (trimmed.startsWith('{') || trimmed.startsWith('[')))) {
      req.bodyType = 'json'
      req.body = tryPrettyJson(body)
    } else if (ct.includes('x-www-form-urlencoded') || (!ct && looksLikeFormBody(body))) {
      // curl -d 未指定 Content-Type 时默认按 urlencoded 发送
      req.bodyType = 'form'
      req.formRows = splitUrlParts(`?${body}`).params
    } else {
      req.bodyType = 'raw'
      req.body = body
    }
  }

  const headerRows = Object.entries(headers).map(([key, value]) => ({ key, value, enabled: true }))
  const authFromHeader = authFromAuthorization(findHeader(headers, 'authorization'))
  if (authFromHeader) {
    req.auth = { ...createDefaultAuth(), ...authFromHeader }
    req.headers = headerRows.filter((r) => r.key.toLowerCase() !== 'authorization')
  } else {
    if (basicUser || basicPass) {
      req.auth = { ...createDefaultAuth(), type: 'basic', username: basicUser, password: basicPass }
    }
    req.headers = headerRows
  }

  if (cookieParts.length) req.cookies = parseCookieString(cookieParts.join('; '))

  return req
}

/* ---------------------------- Postman ---------------------------- */

function postmanValue(list, key) {
  if (Array.isArray(list)) return list.find((x) => x?.key === key)?.value
  return list?.[key]
}

function postmanUrlToString(urlObj) {
  if (!urlObj) return ''
  if (typeof urlObj === 'string') return urlObj
  if (urlObj.raw) return urlObj.raw
  const protocol = urlObj.protocol ? `${urlObj.protocol}://` : ''
  const host = Array.isArray(urlObj.host) ? urlObj.host.join('.') : (urlObj.host || '')
  const port = urlObj.port ? `:${urlObj.port}` : ''
  const pathParts = Array.isArray(urlObj.path) ? urlObj.path : (urlObj.path ? [urlObj.path] : [])
  const path = pathParts.length ? `/${pathParts.join('/')}` : ''
  return `${protocol}${host}${port}${path}`
}

function escapeRegExp(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
}

function postmanUrlToParts(urlObj) {
  let raw = postmanUrlToString(urlObj)
  // Postman 路径变量 :id —— Mercury 没有独立的路径变量，用其值（或 {{id}}）代入
  const pathVars = (typeof urlObj === 'object' && urlObj?.variable) || []
  for (const v of pathVars) {
    if (!v?.key) continue
    const replacement = v.value != null && v.value !== '' ? String(v.value) : `{{${v.key}}}`
    raw = raw.replace(new RegExp(`/:${escapeRegExp(v.key)}(?=[/?#]|$)`, 'g'), `/${replacement}`)
  }
  const parts = splitUrlParts(raw)
  // 结构化 query 才包含被禁用的参数，优先使用（保留启用状态）
  if (typeof urlObj === 'object' && Array.isArray(urlObj?.query) && urlObj.query.length) {
    parts.params = urlObj.query.map((q) => ({
      key: q?.key ?? '',
      value: q?.value ?? '',
      enabled: q?.disabled !== true,
    }))
  }
  return parts
}

const SUPPORTED_POSTMAN_AUTH = new Set(['noauth', 'bearer', 'basic', 'apikey', 'inherit'])

function postmanAuthToAuth(auth) {
  const a = createDefaultAuth()
  if (!auth || auth.type === 'noauth') return a
  if (auth.type === 'bearer') {
    return { ...a, type: 'bearer', token: postmanValue(auth.bearer, 'token') ?? '' }
  }
  if (auth.type === 'basic') {
    return {
      ...a,
      type: 'basic',
      username: postmanValue(auth.basic, 'username') ?? '',
      password: postmanValue(auth.basic, 'password') ?? '',
    }
  }
  if (auth.type === 'apikey') {
    const inVal = postmanValue(auth.apikey, 'in') ?? 'header'
    return {
      ...a,
      type: 'apiKey',
      key: postmanValue(auth.apikey, 'key') ?? '',
      value: postmanValue(auth.apikey, 'value') ?? '',
      keyIn: inVal === 'query' ? 'query' : 'header',
    }
  }
  return a
}

function postmanBodyToRequest(body) {
  if (!body || body.disabled) return { bodyType: 'none', body: '' }
  const mode = body.mode
  if (mode === 'raw') {
    const raw = body.raw || ''
    const lang = body.options?.raw?.language || ''
    const trimmed = raw.trim()
    if (lang === 'json' || (!lang && (trimmed.startsWith('{') || trimmed.startsWith('[')))) {
      return { bodyType: 'json', body: tryPrettyJson(raw) }
    }
    return { bodyType: 'raw', body: raw }
  }
  if (mode === 'urlencoded' || mode === 'formdata') {
    const rows = (body[mode] || []).map((r) => ({
      key: r.key || '',
      value: r.type === 'file' ? `[file: ${[].concat(r.src || []).join(', ')}]` : (r.value ?? ''),
      enabled: r.disabled !== true,
    }))
    return { bodyType: 'form', formRows: rows, body: '' }
  }
  if (mode === 'graphql') {
    let variables
    try {
      variables = body.graphql?.variables ? JSON.parse(body.graphql.variables) : undefined
    } catch {
      variables = undefined
    }
    const payload = { query: body.graphql?.query || '' }
    if (variables !== undefined) payload.variables = variables
    return { bodyType: 'json', body: JSON.stringify(payload, null, 2) }
  }
  return { bodyType: 'none', body: '' }
}

function collectScripts(events) {
  const scripts = {}
  for (const ev of events || []) {
    if (ev?.disabled) continue
    const exec = ev?.script?.exec
    const code = Array.isArray(exec) ? exec.join('\n') : (exec || '')
    if (!code.trim()) continue
    if (ev.listen === 'prerequest' || ev.listen === 'test') scripts[ev.listen] = code
  }
  return Object.keys(scripts).length ? scripts : null
}

function postmanItemToRequest(item, inheritedAuth, stats) {
  const r = typeof item.request === 'string' ? { url: item.request } : (item.request || {})
  const req = createBlankRequest()
  req.id = newId('req')
  req.name = item.name || '未命名'
  req.method = (r.method || 'GET').toUpperCase()

  const { url, params } = postmanUrlToParts(r.url)
  req.url = url
  req.params = params

  const rawHeaders = Array.isArray(r.header) ? r.header : []
  req.headers = rawHeaders
    .filter((h) => h?.key && h.key.toLowerCase() !== 'cookie')
    .map((h) => ({ key: h.key, value: h.value ?? '', enabled: h.disabled !== true }))

  const cookieHeader = rawHeaders.find((h) => h?.key?.toLowerCase() === 'cookie' && h.disabled !== true)
  if (cookieHeader?.value) req.cookies = parseCookieString(cookieHeader.value)

  const bodyInfo = postmanBodyToRequest(r.body)
  req.bodyType = bodyInfo.bodyType
  req.body = bodyInfo.body || ''
  if (bodyInfo.formRows) req.formRows = bodyInfo.formRows
  if (r.body?.mode === 'file') stats.unsupportedBodies++

  // 请求未声明 auth（或声明为 inherit）时继承文件夹 / Collection 的 auth
  const auth = r.auth && r.auth.type !== 'inherit' ? r.auth : inheritedAuth
  req.auth = postmanAuthToAuth(auth)
  if (auth?.type && !SUPPORTED_POSTMAN_AUTH.has(auth.type)) stats.unsupportedAuth.add(auth.type)

  const description = typeof r.description === 'string' ? r.description : r.description?.content
  if (description) req.description = description

  const scripts = collectScripts(item.event)
  if (scripts) {
    // Mercury 不执行 Postman 脚本；原样保存，避免数据丢失并提示用户
    req.postmanScripts = scripts
    stats.scriptedRequests.push(req.name)
  }

  return req
}

function parsePostmanItems(items, inheritedAuth, stats) {
  const tree = []
  for (const item of items || []) {
    if (Array.isArray(item?.item)) {
      const folder = createFolder(item.name || '文件夹')
      const folderAuth = item.auth && item.auth.type !== 'inherit' ? item.auth : inheritedAuth
      if (collectScripts(item.event)) stats.scriptedFolders++
      folder.children = parsePostmanItems(item.item, folderAuth, stats)
      tree.push(folder)
    } else if (item?.request) {
      tree.push(postmanItemToRequest(item, inheritedAuth, stats))
    }
  }
  return tree
}

/**
 * 解析 Postman Collection v2.0 / v2.1
 * @param {string|object} input
 */
export function parsePostmanCollection(input) {
  let doc
  try {
    doc = typeof input === 'string' ? JSON.parse(input.replace(/^﻿/, '')) : input
  } catch {
    throw new Error('文件不是有效的 JSON')
  }
  if (Array.isArray(doc?.requests) && !doc?.item) {
    throw new Error('暂不支持 Postman Collection v1，请在 Postman 中导出为 v2.1')
  }
  if (!Array.isArray(doc?.item) || !doc.item.length) {
    throw new Error('不是有效的 Postman Collection（缺少 item）')
  }
  const stats = {
    scriptedRequests: [],
    scriptedFolders: 0,
    collectionScripts: !!collectScripts(doc.event),
    unsupportedBodies: 0,
    unsupportedAuth: new Set(),
  }
  const tree = parsePostmanItems(doc.item, doc.auth, stats)
  const variables = (doc.variable || [])
    .filter((v) => v?.key && v.disabled !== true)
    .map((v) => ({ key: v.key, value: v.value == null ? '' : String(v.value) }))

  const warnings = []
  const scriptCount = stats.scriptedRequests.length
  if (scriptCount || stats.scriptedFolders || stats.collectionScripts) {
    warnings.push(
      `${scriptCount} 个请求带有 Postman 脚本（Pre-request / Tests）。Mercury 不执行脚本，脚本里 pm.*.set 生成的变量需在环境变量中手动填写`,
    )
  }
  if (stats.unsupportedAuth.size) {
    warnings.push(`以下认证类型暂不支持，已按 No Auth 导入：${[...stats.unsupportedAuth].join(', ')}`)
  }
  if (stats.unsupportedBodies) {
    warnings.push(`${stats.unsupportedBodies} 个请求使用文件 Body，需导入后手动选择文件`)
  }

  return {
    tree,
    // URL 里保留了 {{base_url}} 等变量，不再改写环境 baseUrl，避免影响项目里已有请求
    baseUrl: '',
    variables,
    warnings,
    infoTitle: doc.info?.name,
  }
}
