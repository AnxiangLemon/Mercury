import { createBlankRequest, newId, normalizeEnvironments } from './swagger.js'
import { jsonClone } from './objectUtils.js'

/** @typedef {'folder'|'request'} NodeType */
/** @typedef {{ key: string, value: string, enabled: boolean }} KVRow */

/**
 * @typedef {object} TreeNode
 * @property {string} id
 * @property {NodeType} type
 * @property {string} name
 * @property {boolean} [expanded]
 * @property {TreeNode[]} [children]
 */

/**
 * @typedef {object} Environment
 * @property {string} id
 * @property {string} name
 * @property {string} baseUrl
 * @property {{ key: string, value: string }[]} variables
 */

/**
 * @typedef {object} Project
 * @property {string} id
 * @property {string} name
 * @property {string} activeEnvId
 * @property {Environment[]} environments
 * @property {TreeNode[]} tree
 * @property {string[]} [openTabIds]
 * @property {string[]} [pinnedTabIds]
 */

export function emptyRow() {
  return { key: '', value: '', enabled: true }
}

/** 去掉 key/value 皆空的占位行（切换请求时清理旧数据里的默认空行） */
function pruneBlankKvRows(rows) {
  if (!Array.isArray(rows)) return []
  return rows.filter((r) => (r?.key || '').trim() || (r?.value || '').trim())
}

export function pruneRequestBlankKv(req) {
  if (!req) return
  req.params = pruneBlankKvRows(req.params)
  req.headers = pruneBlankKvRows(req.headers)
  req.cookies = pruneBlankKvRows(req.cookies)
  req.formRows = pruneBlankKvRows(req.formRows)
}

export function createEnvironment(name = '默认环境', baseUrl = '') {
  return {
    id: newId('env'),
    name,
    baseUrl,
    variables: [],
  }
}

export function createFolder(name = '新目录') {
  return {
    id: newId('folder'),
    type: 'folder',
    name,
    expanded: true,
    children: [],
  }
}

export function createProject(name = '默认项目') {
  const env = createEnvironment()
  const defaultFolder = createFolder('默认')
  const req = createBlankRequest()
  defaultFolder.children = [req]
  return {
    id: newId('proj'),
    name,
    activeEnvId: env.id,
    environments: [env],
    tree: [defaultFolder],
    openTabIds: [req.id],
    pinnedTabIds: [],
  }
}

/** 规范化项目的已打开标签页 */
export function normalizeProjectTabs(proj, preferredActiveId = '') {
  if (!proj) return
  if (!Array.isArray(proj.openTabIds)) proj.openTabIds = []
  if (!Array.isArray(proj.pinnedTabIds)) proj.pinnedTabIds = []

  const valid = new Set()
  walkTree(proj.tree, (n) => {
    if (isRequestNode(n)) valid.add(n.id)
  })

  proj.openTabIds = proj.openTabIds.filter((id) => valid.has(id))
  proj.pinnedTabIds = proj.pinnedTabIds.filter((id) => valid.has(id))

  if (preferredActiveId && valid.has(preferredActiveId) && !proj.openTabIds.includes(preferredActiveId)) {
    proj.openTabIds.push(preferredActiveId)
  }
  if (!proj.openTabIds.length && valid.size) {
    walkTree(proj.tree, (n) => {
      if (!proj.openTabIds.length && isRequestNode(n)) proj.openTabIds.push(n.id)
    })
  }
}

export function findRequestNode(tree, id) {
  let found = null
  walkTree(tree, (n) => {
    if (n.id === id && isRequestNode(n)) found = n
  })
  return found
}

/** 在树中查找节点及其父 children 数组 */
/** ancestor 节点子树中是否包含 targetId（不含自身） */
export function containsNodeId(ancestor, targetId) {
  if (!ancestor || ancestor.id === targetId) return false
  if (ancestor.type === 'folder' && ancestor.children) {
    for (const c of ancestor.children) {
      if (c.id === targetId) return true
      if (containsNodeId(c, targetId)) return true
    }
  }
  return false
}

export function findNodeContext(tree, id, parent = null, list = tree) {
  for (let i = 0; i < list.length; i++) {
    const node = list[i]
    if (node.id === id) {
      return { node, parent, list, index: i }
    }
    if (node.type === 'folder' && node.children) {
      const found = findNodeContext(tree, id, node, node.children)
      if (found) return found
    }
  }
  return null
}

export function isRequestNode(node) {
  return node != null && node.type !== 'folder'
}

export function normalizeTree(nodes) {
  for (const node of nodes || []) {
    if (!node.type) {
      if (node.method != null || node.url != null || node.params) {
        node.type = 'request'
      } else {
        node.type = 'folder'
      }
    }
    if (node.type === 'folder') {
      if (!node.children) node.children = []
      normalizeTree(node.children)
    }
  }
}

export function walkTree(nodes, fn) {
  for (const node of nodes || []) {
    fn(node)
    if (node.type === 'folder' && node.children) {
      walkTree(node.children, fn)
    }
  }
}

export function countRequests(tree) {
  let n = 0
  walkTree(tree, (node) => {
    if (isRequestNode(node)) n++
  })
  return n
}

/** 校验完整的导入项目，避免部分结构损坏时替换当前工作区。 */
export function normalizeSavedProject(project, preferredActiveId = '', { ensureEnvironment = true } = {}) {
  if (!project || typeof project.id !== 'string' || !project.id || !Array.isArray(project.tree)) {
    throw new Error('项目缺少标识或请求列表')
  }
  const ids = new Set()
  function checkNodes(nodes) {
    for (const item of nodes) {
      if (!item || typeof item.id !== 'string' || !item.id || ids.has(item.id)) {
        throw new Error('请求或目录标识缺失或重复')
      }
      ids.add(item.id)
      if (item.type && !['request', 'folder'].includes(item.type)) throw new Error('请求节点类型无效')
      if (item.children != null) {
        if (!Array.isArray(item.children)) throw new Error('子目录必须是列表')
        checkNodes(item.children)
      }
    }
  }
  checkNodes(project.tree)
  normalizeTree(project.tree)
  project.environments = normalizeEnvironments(project.environments ?? [])
  if (ensureEnvironment && !project.environments.length) project.environments.push(createEnvironment())
  if (!project.environments.some(e => e.id === project.activeEnvId)) project.activeEnvId = project.environments[0]?.id ?? ''
  normalizeProjectTabs(project, preferredActiveId)
  return project
}

/** 规范化 v2 工作区数据，恢复实际存在的项目与标签。 */
export function normalizeCollection(raw) {
  if (!Array.isArray(raw?.projects) || !raw.projects.length) return null
  const active = raw.projects.find(p => p?.id === raw.activeProjectId) ?? raw.projects[0]
  const ids = new Set()
  for (const p of raw.projects) {
    normalizeSavedProject(p, p === active ? raw.activeId : '')
    if (ids.has(p.id)) throw new Error('项目标识重复')
    ids.add(p.id)
  }
  return {
    version: 2,
    activeProjectId: active.id,
    activeId: active.openTabIds.includes(raw.activeId) ? raw.activeId : (active.openTabIds[0] ?? ''),
    projects: raw.projects,
  }
}

export function getActiveEnvironment(project) {
  if (!project) return null
  return (
    project.environments.find((e) => e.id === project.activeEnvId) ||
    project.environments[0]
  )
}

/** 解析 URL 用于语法高亮 */
export function parseUrlParts(url) {
  const text = url || ''
  const m = text.match(/^(https?:)(\/\/)([^/?#]*)(.*)$/i)
  if (m) {
    return {
      protocol: m[1],
      slashes: m[2],
      host: m[3],
      path: m[4] || '',
      hasScheme: true,
    }
  }
  return {
    protocol: '',
    slashes: '',
    host: '',
    path: text,
    hasScheme: false,
  }
}

/** KV 行 ↔ 批量编辑文本（启用状态由界面勾选框控制） */
/** @typedef {'equal'|'colon'} BulkEditMode */

export function kvRowsToBulkText(rows, mode = 'equal') {
  const sep = mode === 'colon' ? ':' : '='
  const lines = []
  for (const row of rows || []) {
    if (!row.key?.trim() && !row.value?.trim()) continue
    const key = (row.key || '').trim()
    const val = row.value ?? ''
    lines.push(`${key}${sep}${val}`)
  }
  return lines.join('\n')
}

export function bulkTextToKvRows(text, mode = 'equal', existingRows = []) {
  const enabledByKey = new Map()
  for (const row of existingRows || []) {
    if (row.key?.trim()) enabledByKey.set(row.key.trim(), row.enabled !== false)
  }

  const sep = mode === 'colon' ? ':' : '='
  const lines = (text || '').split(/\r?\n/).map((l) => l.trim()).filter(Boolean)
  const rows = []
  for (const line of lines) {
    let key = ''
    let value = ''
    const idx = line.indexOf(sep)
    if (idx >= 0) {
      key = line.slice(0, idx).trim()
      value = line.slice(idx + 1)
    } else {
      key = line.trim()
    }
    const enabled = enabledByKey.has(key) ? enabledByKey.get(key) : true
    rows.push({ key, value, enabled })
  }
  if (!rows.length) return rows
  return rows
}

export function cloneTreeNodeWithNewIds(node) {
  const clone = jsonClone(node)
  const reassign = (n) => {
    n.id = newId(n.type === 'folder' ? 'folder' : 'req')
    if (n.type === 'folder') {
      if (!n.children) n.children = []
      n.children.forEach(reassign)
    }
  }
  reassign(clone)
  return clone
}

/** 将 Swagger 解析树按目录名合并到现有项目树（同名文件夹合并子节点） */
export function mergeSwaggerTrees(target, source) {
  if (!Array.isArray(target) || !Array.isArray(source)) return target
  for (const node of source) {
    if (node.type === 'folder') {
      let folder = target.find((n) => n.type === 'folder' && n.name === node.name)
      if (!folder) {
        target.push(cloneTreeNodeWithNewIds(node))
      } else {
        if (!folder.children) folder.children = []
        mergeSwaggerTrees(folder.children, node.children || [])
        folder.expanded = true
      }
    } else if (isRequestNode(node)) {
      target.push(cloneTreeNodeWithNewIds(node))
    }
  }
  normalizeTree(target)
  return target
}

/** 替换环境变量 {{var}}，支持连字符等字符 */
export function applyVariables(text, variables = []) {
  if (!text || !variables.length) return text
  // 变量值里也可能引用其他变量（如 api={{host}}/v1），最多展开几层，防止循环引用
  let out = text
  for (let depth = 0; depth < 5; depth++) {
    const next = out.replace(/\{\{([^}]+)\}\}/g, (_, name) => {
      const key = name.trim()
      const v = variables.find((x) => x.key === key)
      return v ? String(v.value ?? '') : `{{${key}}}`
    })
    if (next === out) break
    out = next
  }
  return out
}
