import { normalizeCollection, normalizeSavedProject, walkTree, isRequestNode } from './requestModel.js'
import { jsonClone } from './objectUtils.js'

const EXPORT_SCHEMA_COLLECTION = 'mercury-request-collection'
const EXPORT_SCHEMA_PROJECT = 'mercury-request-project'
const EXPORT_SCHEMA_REQUEST = 'mercury-request-item'

export function serializeRequest(request) {
  return {
    exportSchema: EXPORT_SCHEMA_REQUEST,
    version: 1,
    exportedAt: new Date().toISOString(),
    request: jsonClone(request),
  }
}

export function serializeCollection(collection) {
  return {
    exportSchema: EXPORT_SCHEMA_COLLECTION,
    version: 2,
    exportedAt: new Date().toISOString(),
    activeProjectId: collection.activeProjectId,
    activeId: collection.activeId,
    projects: jsonClone(collection.projects ?? []),
  }
}

export function serializeProject(project) {
  return {
    exportSchema: EXPORT_SCHEMA_PROJECT,
    version: 2,
    exportedAt: new Date().toISOString(),
    project: jsonClone(project),
  }
}

/**
 * @returns {{ type: 'collection' | 'project' | 'request', collection?: any, project?: any, request?: any }}
 */
export function parseExportFile(input) {
  const raw = typeof input === 'string' ? JSON.parse(input) : input
  if (!raw || typeof raw !== 'object') {
    throw new Error('不是有效的备份文件')
  }

  if (raw.exportSchema === EXPORT_SCHEMA_REQUEST && raw.request && typeof raw.request === 'object' && !Array.isArray(raw.request)) {
    return { type: 'request', request: { ...raw.request, type: 'request' } }
  }

  if (raw.exportSchema === EXPORT_SCHEMA_PROJECT && raw.project) {
    // Do not synthesize an empty default environment before the user chooses merge or replace.
    normalizeSavedProject(raw.project, '', { ensureEnvironment: false })
    return { type: 'project', project: raw.project }
  }

  if (raw.exportSchema === EXPORT_SCHEMA_COLLECTION || (raw.version >= 2 && Array.isArray(raw.projects))) {
    const collection = normalizeCollection(raw)
    if (!collection) throw new Error('备份数据无效')
    return { type: 'collection', collection }
  }

  throw new Error('不是有效的 Mercury 接口备份（需包含项目或工作区数据）')
}

/** Apply the native import limits to the final UTF-8 file, including JSON and Base64 overhead. */
export function encodeRequestExport(data, kind = 'backup') {
  const maxMiB = kind === 'openapi' ? 64 : 128
  const text = typeof data === 'string' ? data : JSON.stringify(data, null, 2)
  if (text.length > maxMiB * 1024 * 1024 || new Blob([text]).size > maxMiB * 1024 * 1024) {
    throw new Error('导出文件超过 ' + maxMiB + ' MiB，无法重新导入。请分项目或分请求导出，或移除大附件。')
  }
  return text
}

/** 统计项目内请求数 */
export function countProjectRequests(project) {
  let n = 0
  walkTree(project?.tree, (node) => {
    if (isRequestNode(node)) n++
  })
  return n
}
