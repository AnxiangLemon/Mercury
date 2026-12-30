import { formatJsonText } from './jsonEditor.js'

/** @typedef {{ key: string, value: string, enabled: boolean }} KVRow */
/** @typedef {{ id: string, name: string, method: string, url: string, params: KVRow[], headers: KVRow[], bodyType: string, body: string }} RequestItem */
/** @typedef {{ id: string, name: string, items: RequestItem[] }} RequestFolder */

const HTTP_METHODS = new Set([
  'get', 'post', 'put', 'patch', 'delete', 'head', 'options', 'trace',
])

let _id = 0
export function newId(prefix = 'req') {
  _id += 1
  return `${prefix}-${Date.now()}-${_id}`
}

// Only follow JSON Pointers into this document. Imported files do not grant
// access to the network, sibling files or inherited JavaScript properties.
function localResolver(doc, warnings) {
  return function resolve(item) {
    const seen = new Set()
    while (item && Object.hasOwn(item, '$ref')) {
      const ref = item.$ref
      if (typeof ref !== 'string' || !ref.startsWith('#/')) {
        warnings.add('已跳过非本地文档引用')
        return {}
      }
      if (seen.has(ref) || seen.size >= 32) {
        warnings.add('已跳过循环或过深的文档引用')
        return {}
      }
      seen.add(ref)
      let pointer
      try { pointer = decodeURIComponent(ref.slice(2)) } catch { pointer = null }
      item = doc
      for (const part of pointer?.split('/') || []) {
        const key = part.replace(/~1/g, '/').replace(/~0/g, '~')
        item = item && Object.hasOwn(item, key) ? item[key] : null
      }
      if (pointer == null || !item || typeof item !== 'object') {
        warnings.add('已跳过无法解析的文档引用')
        return {}
      }
    }
    return item ?? {}
  }
}

function exampleValue(item, resolve) {
  if (item.example != null) return item.example
  if (Array.isArray(item.examples)) return item.examples[0] ?? item.default
  for (const entry of Object.values(item.examples || {})) {
    const example = resolve(entry)
    if (example.value != null) return example.value
  }
  const schema = resolve(item.schema)
  return item.default ?? schema.example ?? schema.examples?.[0] ?? schema.default
}

function operationParams(shared, own, resolve) {
  const expand = (items) => (items || []).map(item => {
    const p = resolve(item)
    return { ...p, in: p.in || p.In, example: exampleValue(p, resolve) }
  })
  const params = expand(own)
  // Operation parameters override matching path parameters. Preserve repeated
  // query keys inside the same list for Mercury's round-trip export.
  const key = p => JSON.stringify([p.in, p.name])
  const overrides = new Set(params.map(key))
  return [...expand(shared).filter(p => !overrides.has(key(p))), ...params]
}

function rowsFromParams(params = []) {
  const rows = []
  for (const p of params) {
    const loc = p.in || p.In
    if (loc === 'query') {
      rows.push({
        key: p.name || '',
        value: p.example != null ? String(p.example) : (p.default != null ? String(p.default) : ''),
        enabled: !(p.required === false && !p.name),
      })
    }
  }
  return rows
}

function headerRowsFromParams(params = []) {
  const rows = []
  for (const p of params) {
    const loc = p.in || p.In
    if (loc === 'header') {
      rows.push({
        key: p.name || '',
        value: p.example != null ? String(p.example) : '',
        enabled: true,
      })
    }
  }
  return rows
}

function cookieRowsFromParams(params = []) {
  const rows = []
  for (const p of params) {
    const loc = p.in || p.In
    if (loc === 'cookie') {
      rows.push({
        key: p.name || '',
        value: p.example != null ? String(p.example) : (p.default != null ? String(p.default) : ''),
        enabled: true,
      })
    }
  }
  return rows
}

function bodyFromOpenAPI3(op, resolve) {
  if (!op.requestBody) return { bodyType: 'none', body: '' }
  const rb = resolve(op.requestBody)
  const content = rb.content || {}
  if (content['application/json']) {
    const ex = exampleValue(content['application/json'], resolve)
    if (ex != null) return { bodyType: 'json', body: JSON.stringify(ex, null, 2) }
    return { bodyType: 'json', body: '{\n  \n}' }
  }
  if (content['application/x-www-form-urlencoded']) {
    const schema = resolve(content['application/x-www-form-urlencoded'].schema)
    const props = schema.properties || {}
    const formRows = Object.entries(props).map(([key, s]) => ({
      key,
      value: String(exampleValue(resolve(s), resolve) ?? ''),
      enabled: true,
    }))
    return {
      bodyType: 'form',
      body: '',
      formRows: formRows.length ? formRows : [],
    }
  }
  return { bodyType: 'raw', body: '' }
}

function bodyFromSwagger2(params) {
  for (const p of params) {
    if (p.in === 'body') {
      if (p.example != null) {
        return { bodyType: 'json', body: JSON.stringify(p.example, null, 2) }
      }
      return { bodyType: 'json', body: '{\n  \n}' }
    }
  }
  return { bodyType: 'none', body: '' }
}

function resolveBaseUrl(doc) {
  if (doc.openapi) {
    const servers = doc.servers || []
    if (servers[0]?.url) return servers[0].url.replace(/\/$/, '')
  }
  if (doc.swagger) {
    const scheme = (doc.schemes && doc.schemes[0]) || 'https'
    const host = doc.host || ''
    const base = doc.basePath || ''
    if (host) return `${scheme}://${host}${base}`.replace(/\/$/, '')
  }
  return ''
}

function parsePaths(doc, baseUrl, resolve) {
  const paths = doc.paths || {}
  const tree = []

  const addToTag = (tagPath, item) => {
    const parts = (tagPath || '默认').split('/').filter(Boolean)
    let list = tree
    for (const part of parts) {
      let folder = list.find((n) => n.type === 'folder' && n.name === part)
      if (!folder) {
        folder = { id: newId('folder'), type: 'folder', name: part, expanded: true, children: [] }
        list.push(folder)
      }
      list = folder.children
    }
    list.push(item)
  }

  for (const [path, entry] of Object.entries(paths)) {
    const pathItem = resolve(entry)
    const sharedParams = pathItem.parameters || []
    for (const [method, op] of Object.entries(pathItem)) {
      if (!HTTP_METHODS.has(method)) continue
      const operation = typeof op === 'object' ? op : {}
      const tags = operation.tags?.length ? operation.tags : ['默认']
      const allParams = operationParams(sharedParams, operation.parameters, resolve)
      const pathParams = allParams.filter((p) => (p.in || p.In) === 'path')
      let url = path
      for (const p of pathParams) {
        const placeholder = `{${p.name}}`
        const val = p.example != null ? String(p.example) : (p.default != null ? String(p.default) : placeholder)
        url = url.replace(placeholder, val)
      }
      const bodyInfo = doc.openapi
        ? bodyFromOpenAPI3(operation, resolve)
        : bodyFromSwagger2(allParams)

      const relUrl = url.startsWith('http') ? url.replace(baseUrl, '') || url : url

      const item = {
        id: newId('req'),
        type: 'request',
        name: operation.summary || operation.operationId || `${method.toUpperCase()} ${path}`,
        method: method.toUpperCase(),
        url: relUrl.startsWith('/') || !relUrl.includes('://') ? relUrl : url,
        params: rowsFromParams(allParams),
        headers: headerRowsFromParams(allParams),
        cookies: cookieRowsFromParams(allParams),
        bodyType: bodyInfo.bodyType,
        body: bodyInfo.body,
        formRows: bodyInfo.formRows,
      }

      addToTag(tags[0], item)
    }
  }

  return { baseUrl, tree }
}

/** Swagger 扩展和旧版备份允许省略环境标识。写进工作区前补齐，重载不再改变。 */
export function normalizeEnvironments(items) {
  if (!Array.isArray(items)) throw new Error('项目环境格式无效')
  const ids = new Set()
  return items.map((env, index) => {
    if (!env || typeof env !== 'object' || Array.isArray(env)) throw new Error('项目环境格式无效')
    const variables = env.variables ?? []
    if (!Array.isArray(variables) || variables.some(v => !v || typeof v.key !== 'string')) {
      throw new Error('项目环境变量格式无效')
    }
    let id = typeof env.id === 'string' ? env.id : ''
    while (!id || ids.has(id)) id = newId('env')
    ids.add(id)
    return { ...env, id, name:env.name ?? ('环境 ' + (index + 1)), baseUrl:env.baseUrl ?? '', variables }
  })
}

function readMercuryExtensions(doc) {
  const environments = doc['x-mercury-environments'] ?? doc['x-ltoolbox-environments']
  const meta = doc['x-mercury-meta'] ?? doc['x-ltoolbox-meta'] ?? {}
  return {
    environments: environments == null ? null : normalizeEnvironments(environments),
    meta: typeof meta === 'object' && meta ? meta : {},
  }
}

/**
 * 解析 Swagger 2.0 / OpenAPI 3.x JSON
 * @param {string|Record<string, any>} input
 */
export function parseSwagger(input) {
  const doc = typeof input === 'string' ? JSON.parse(input) : input
  if (!doc || (!doc.openapi && !doc.swagger)) {
    throw new Error('不是有效的 Swagger / OpenAPI 文档')
  }
  const baseUrl = resolveBaseUrl(doc)
  const warnings = new Set()
  const { tree } = parsePaths(doc, baseUrl, localResolver(doc, warnings))
  const ext = readMercuryExtensions(doc)
  return {
    baseUrl,
    tree,
    environments: ext.environments,
    meta: ext.meta,
    infoTitle: doc.info?.title,
    ...(warnings.size ? { warnings: [...warnings] } : {}),
  }
}

function enabledRows(rows) {
  return (rows || []).filter((r) => r.enabled && r.key?.trim())
}

function rowsToOpenAPIParams(rows, loc) {
  return enabledRows(rows).map((r) => ({
    name: r.key.trim(),
    in: loc,
    schema: { type: 'string' },
    example: r.value ?? '',
  }))
}

function requestToOperation(req) {
  const parameters = [
    ...rowsToOpenAPIParams(req.params, 'query'),
    ...rowsToOpenAPIParams(req.headers, 'header'),
    ...rowsToOpenAPIParams(req.cookies, 'cookie'),
  ]
  const op = {
    summary: req.name || '',
    tags: req._tags || ['默认'],
    parameters,
  }
  if (req.bodyType === 'json' && req.body?.trim()) {
    let example = undefined
    try {
      example = JSON.parse(req.body)
    } catch {
      /* keep undefined */
    }
    op.requestBody = {
      content: {
        'application/json': {
          schema: { type: 'object' },
          ...(example !== undefined ? { example } : {}),
        },
      },
    }
  } else if (req.bodyType === 'form') {
    op.requestBody = {
      content: {
        'application/x-www-form-urlencoded': {
          schema: { type: 'object' },
        },
      },
    }
  } else if (req.bodyType === 'raw' && req.body?.trim()) {
    op.requestBody = {
      content: {
        'text/plain': { schema: { type: 'string' }, example: req.body },
      },
    }
  }
  if (req.url?.includes('?')) {
    /* query already in params from stored rows */
  }
  return op
}

/** 请求 URL → OpenAPI path：去掉查询串，以及 https://host 或 {{base_url}} 这类前缀 */
export function openApiPathFromUrl(url) {
  let path = String(url || '').split(/[?#]/)[0].trim()
  path = path.replace(/^[a-z][a-z0-9+.-]*:\/\/[^/]*/i, '').replace(/^\{\{[^}]+\}\}/, '')
  if (!path.startsWith('/')) path = `/${path}`
  return path
}

function walkTreeForExport(nodes, folderPath, pathsMap, tagSet) {
  for (const node of nodes || []) {
    if (node.type === 'folder') {
      const next = folderPath ? `${folderPath}/${node.name}` : node.name
      walkTreeForExport(node.children, next, pathsMap, tagSet)
    } else if (node.method != null) {
      const tag = folderPath || '默认'
      tagSet.add(tag)
      const pathKey = openApiPathFromUrl(node.url)
      const method = (node.method || 'GET').toLowerCase()
      if (!HTTP_METHODS.has(method)) continue
      if (!pathsMap[pathKey]) pathsMap[pathKey] = {}
      const req = { ...node, _tags: [tag] }
      if (!pathsMap[pathKey][method]) {
        pathsMap[pathKey][method] = requestToOperation(req)
      }
    }
  }
}

/**
 * 将项目导出为 OpenAPI 3.0（环境变量写入 x-mercury-* 扩展）
 * @param {import('./requestModel').Project} project
 */
export function exportProjectToOpenAPI(project) {
  if (!project) throw new Error('无项目数据')
  const pathsMap = {}
  const tagSet = new Set()
  walkTreeForExport(project.tree, '', pathsMap, tagSet)

  const env = project.environments?.find((e) => e.id === project.activeEnvId) || project.environments?.[0]
  const baseUrl = (env?.baseUrl || '').trim() || 'https://api.example.com'

  const doc = {
    openapi: '3.0.3',
    info: {
      title: project.name || 'API',
      version: '1.0.0',
      description: '由 Mercury 导出，环境变量见 x-mercury-environments',
    },
    servers: [{ url: baseUrl }],
    tags: [...tagSet].map((name) => ({ name })),
    paths: pathsMap,
    'x-mercury-environments': project.environments || [],
    'x-mercury-meta': {
      activeEnvId: project.activeEnvId,
      openTabIds: project.openTabIds || [],
      pinnedTabIds: project.pinnedTabIds || [],
    },
  }
  return doc
}

export function createBlankRequest() {
  return {
    id: newId('req'),
    type: 'request',
    name: '新请求',
    method: 'GET',
    url: '',
    params: [],
    headers: [],
    cookies: [],
    auth: {
      type: 'none',
      token: '',
      username: '',
      password: '',
      key: '',
      value: '',
      keyIn: 'header',
    },
    bodyType: 'none',
    body: '',
  }
}

export function formatBytes(n) {
  if (n == null || n < 0) return '0 B'
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`
  return `${(n / (1024 * 1024)).toFixed(2)} MB`
}

export function tryPrettyJson(text) {
  if (!text || typeof text !== 'string') return text
  const trimmed = text.trim()
  if (!trimmed.startsWith('{') && !trimmed.startsWith('[')) return text
  try {
    // 按 token 格式化，不经过 JSON.stringify，避免大整数精度丢失
    return formatJsonText(trimmed)
  } catch {
    return text
  }
}
