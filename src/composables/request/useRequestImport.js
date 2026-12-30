import { ref } from 'vue'
import * as Native from '../../desktop/api.js'
import { showNotification, toastError, toastWarning } from '@/utils/notification'
import { parseSwagger, newId, exportProjectToOpenAPI } from '@/utils/swagger'
import {
  serializeCollection,
  serializeProject,
  serializeRequest,
  parseExportFile,
  encodeRequestExport,
  countProjectRequests,
} from '@/utils/requestExport'
import {
  normalizeTree,
  normalizeSavedProject,
  findNodeContext,
  walkTree,
  countRequests,
  isRequestNode,
  normalizeProjectTabs,
  findRequestNode,
  mergeSwaggerTrees,
  getActiveEnvironment,
} from '@/utils/requestModel'
import { jsonClone, safeFilename } from '@/utils/objectUtils'
import { normalizeAuth } from '@/utils/requestAuth'
import { parseCurl, parsePostmanCollection } from '@/utils/requestImport'

export function useRequestImport(collection) {
  const {
    projects,
    activeProjectId,
    activeId,
    activeProject,
    getTargetList,
    ensureTabOpen,
  } = collection

  const swaggerImportConfirmOpen = ref(false)
  const swaggerImportMeta = ref({ existingCount: 0, importCount: 0, sourceLabel: 'Swagger' })
  const pendingSwaggerImport = ref(null)
  const backupImportConfirmOpen = ref(false)
  const backupImportMeta = ref({
    kind: 'project',
    existingCount: 0,
    importCount: 0,
    showNewProject: true,
  })
  const pendingBackupImport = ref(null)

  async function saveExportContent(defaultFilename, content, kind = 'backup') {
    try {
      const text = encodeRequestExport(content, kind)
      const path = await Native.SelectExportFile(defaultFilename)
      if (!path) return false
      await Native.WriteExportFile(path, text)
      showNotification({ message: '导出成功', type: 'success' })
      return true
    } catch (e) {
      toastError(e?.message || String(e))
      return false
    }
  }

  function mergeEnvironments(target, source) {
    for (const env of source || []) {
      const existing = target.find((e) => e.name === env.name)
      if (!existing) {
        const copy = jsonClone(env)
        if (target.some(e => e.id === copy.id)) copy.id = newId('env')
        target.push(copy)
      } else {
        if (!existing.baseUrl && env.baseUrl) existing.baseUrl = env.baseUrl
        if (!env.variables?.length) continue
        if (!existing.variables) existing.variables = []
        const keys = new Set(existing.variables.map(v => v.key))
        for (const variable of env.variables) {
          if (!variable.key || keys.has(variable.key)) continue
          existing.variables.push(jsonClone(variable))
          keys.add(variable.key)
        }
      }
    }
  }

  function remapProjectIds(project) {
    const idMap = new Map()
    walkTree(project.tree, (n) => {
      const oldId = n.id
      n.id = newId(n.type === 'folder' ? 'folder' : 'req')
      idMap.set(oldId, n.id)
    })
    project.environments = (project.environments || []).map((e) => {
      const newEnvId = newId('env')
      idMap.set(e.id, newEnvId)
      return { ...e, id: newEnvId }
    })
    if (project.activeEnvId && idMap.has(project.activeEnvId)) {
      project.activeEnvId = idMap.get(project.activeEnvId)
    } else if (project.environments[0]) {
      project.activeEnvId = project.environments[0].id
    }
    project.openTabIds = (project.openTabIds || [])
      .map((id) => idMap.get(id))
      .filter(Boolean)
    project.pinnedTabIds = (project.pinnedTabIds || [])
      .map((id) => idMap.get(id))
      .filter(Boolean)
    project.id = newId('proj')
    return project
  }

  function replaceProjectData(proj, imported) {
    proj.name = imported.name || proj.name
    proj.environments = jsonClone(imported.environments || [])
    proj.activeEnvId = imported.activeEnvId || proj.environments[0]?.id || ''
    proj.tree = jsonClone(imported.tree || [])
    proj.openTabIds = [...(imported.openTabIds || [])]
    proj.pinnedTabIds = [...(imported.pinnedTabIds || [])]
    normalizeSavedProject(proj, activeId.value)
    if (!activeId.value || !findRequestNode(proj.tree, activeId.value)) {
      activeId.value = proj.openTabIds[0] ?? ''
      if (!activeId.value) {
        walkTree(proj.tree, (n) => {
          if (!activeId.value && isRequestNode(n)) activeId.value = n.id
        })
      }
    }
  }

  function applyProjectBackupImport(proj, imported, mode) {
    if (mode === 'newProject') {
      const copy = jsonClone(imported)
      const names = new Set(projects.value.map((p) => p.name))
      let name = copy.name || '导入项目'
      while (names.has(name)) name = `${name} (导入)`
      copy.name = name
      remapProjectIds(copy)
      normalizeSavedProject(copy)
      projects.value.push(copy)
      activeProjectId.value = copy.id
      activeId.value = copy.openTabIds[0] ?? ''
      if (!activeId.value) {
        walkTree(copy.tree, (n) => {
          if (!activeId.value && isRequestNode(n)) activeId.value = n.id
        })
      }
      showNotification({ message: `已导入新项目「${copy.name}」`, type: 'success' })
      return
    }
    if (mode === 'merge') {
      if (imported.environments?.length) mergeEnvironments(proj.environments, imported.environments)
      if (imported.tree?.length) mergeSwaggerTrees(proj.tree, imported.tree)
      normalizeProjectTabs(proj, activeId.value)
    } else {
      replaceProjectData(proj, imported)
    }
    const count = countProjectRequests(imported)
    const msg =
      mode === 'merge'
        ? `已合并导入 ${count} 个接口`
        : `已导入 ${count} 个接口（已替换当前项目数据）`
    showNotification({ message: msg, type: 'success' })
  }

  function applyCollectionBackupImport(collectionData, mode) {
    if (mode === 'replace') {
      projects.value = collectionData.projects || []
      for (const p of projects.value) {
        normalizeTree(p.tree)
        normalizeProjectTabs(p)
      }
      activeProjectId.value =
        collectionData.activeProjectId && projects.value.some((p) => p.id === collectionData.activeProjectId)
          ? collectionData.activeProjectId
          : projects.value[0]?.id ?? ''
      activeId.value = collectionData.activeId ?? ''
      const proj = projects.value.find((p) => p.id === activeProjectId.value)
      if (proj && (!activeId.value || !findRequestNode(proj.tree, activeId.value))) {
        activeId.value = ''
        walkTree(proj.tree, (n) => {
          if (!activeId.value && isRequestNode(n)) activeId.value = n.id
        })
      }
      showNotification({ message: `已替换工作区（${projects.value.length} 个项目）`, type: 'success' })
      return
    }
    const names = new Set(projects.value.map((p) => p.name))
    let added = 0
    for (const raw of collectionData.projects || []) {
      const copy = jsonClone(raw)
      let name = copy.name || '导入项目'
      while (names.has(name)) name = `${name} (导入)`
      names.add(name)
      copy.name = name
      remapProjectIds(copy)
      projects.value.push(copy)
      added++
    }
    showNotification({ message: `已合并 ${added} 个项目到工作区`, type: 'success' })
  }

  async function exportProjectBackup() {
    const proj = activeProject.value
    if (!proj) return
    const safeName = safeFilename(proj.name, 'project')
    await saveExportContent(`${safeName}-mercury-backup.json`, serializeProject(proj))
  }

  async function exportCollectionBackup() {
    await saveExportContent('mercury-request-collection.json', serializeCollection({
      activeProjectId: activeProjectId.value,
      activeId: activeId.value,
      projects: projects.value,
    }))
  }

  async function exportProjectSwagger() {
    const proj = activeProject.value
    if (!proj) return
    const doc = exportProjectToOpenAPI(proj)
    const safeName = safeFilename(proj.name, 'api')
    await saveExportContent(`${safeName}-openapi.json`, doc, 'openapi')
  }

  async function exportRequest(requestId) {
    const proj = activeProject.value
    if (!proj) return
    const node = findRequestNode(proj.tree, requestId)
    if (!node) {
      toastWarning('未找到请求')
      return
    }
    const safeName = safeFilename(node.name, 'request')
    await saveExportContent(`${safeName}-mercury-request.json`, serializeRequest(node))
  }

  function applyTreeImport(proj, parsed, mode, sourceLabel = '接口') {
    if (mode === 'merge' && parsed.environments?.length) {
      mergeEnvironments(proj.environments, parsed.environments)
    } else if (parsed.environments?.length) {
      proj.environments = jsonClone(parsed.environments)
      if (
        parsed.meta?.activeEnvId &&
        proj.environments.some((e) => e.id === parsed.meta.activeEnvId)
      ) {
        proj.activeEnvId = parsed.meta.activeEnvId
      } else if (proj.environments[0]) {
        proj.activeEnvId = proj.environments[0].id
      }
    } else if (parsed.baseUrl) {
      const env = getActiveEnvironment(proj)
      if (env && (mode !== 'merge' || !env.baseUrl)) env.baseUrl = parsed.baseUrl
    }
    if (parsed.variables?.length) {
      const env = getActiveEnvironment(proj)
      if (env) {
        if (!env.variables) env.variables = []
        for (const v of parsed.variables) {
          if (!v.key) continue
          if (!env.variables.some((x) => x.key === v.key)) {
            env.variables.push({ key: v.key, value: v.value ?? '' })
          }
        }
      }
    }
    if (parsed.tree?.length) {
      walkTree(parsed.tree, (n) => {
        if (isRequestNode(n)) n.auth = normalizeAuth(n.auth)
      })
      if (mode === 'merge') {
        mergeSwaggerTrees(proj.tree, parsed.tree)
      } else {
        proj.tree = parsed.tree
      }
      normalizeProjectTabs(proj, activeId.value)
      if (!findRequestNode(proj.tree, activeId.value)) {
        activeId.value = proj.openTabIds[0] ?? ''
      }
    }
    for (const warning of parsed.warnings || []) toastWarning(warning)
    const count = countRequests(parsed.tree)
    const msg =
      mode === 'merge'
        ? `已合并导入 ${count} 个${sourceLabel}接口`
        : `已导入 ${count} 个${sourceLabel}接口（已替换原有接口）`
    showNotification({ message: msg, type: 'success' })
  }

  function applySwaggerImport(proj, parsed, mode) {
    applyTreeImport(proj, parsed, mode, 'Swagger')
  }

  async function importSwagger() {
    try {
      const filePath = await Native.SelectSwaggerFile()
      if (!filePath) return
      const content = await Native.ReadSwaggerFile(filePath)
      const parsed = parseSwagger(content)
      const proj = activeProject.value
      if (!proj) return

      const existingCount = countRequests(proj.tree)
      const importCount = countRequests(parsed.tree)

      if (existingCount > 0) {
        pendingSwaggerImport.value = { proj, parsed, sourceLabel: 'Swagger' }
        swaggerImportMeta.value = { existingCount, importCount, sourceLabel: 'Swagger' }
        swaggerImportConfirmOpen.value = true
        return
      }

      applySwaggerImport(proj, parsed, 'replace')
    } catch (e) {
      toastError(e?.message || String(e))
    }
  }

  async function importPostman() {
    try {
      const filePath = await Native.SelectSwaggerFile()
      if (!filePath) return
      const content = await Native.ReadSwaggerFile(filePath)
      const parsed = parsePostmanCollection(content)
      const proj = activeProject.value
      if (!proj) return

      const existingCount = countRequests(proj.tree)
      const importCount = countRequests(parsed.tree)

      if (existingCount > 0) {
        pendingSwaggerImport.value = { proj, parsed, sourceLabel: 'Postman' }
        swaggerImportMeta.value = { existingCount, importCount, sourceLabel: 'Postman' }
        swaggerImportConfirmOpen.value = true
        return
      }

      applyTreeImport(proj, parsed, 'replace', 'Postman')
    } catch (e) {
      toastError(e?.message || String(e))
    }
  }

  function importCurl(text, parentFolderId) {
    try {
      const item = parseCurl(text)
      item.auth = normalizeAuth(item.auth)
      const list = getTargetList(parentFolderId)
      list.push(item)
      ensureTabOpen(item.id)
      activeId.value = item.id
      const ctx = parentFolderId ? findNodeContext(activeProject.value.tree, parentFolderId) : null
      if (ctx?.node) ctx.node.expanded = true
      showNotification({ message: '已导入 cURL 请求', type: 'success' })
      return item
    } catch (e) {
      toastError(e?.message || String(e))
      return null
    }
  }

  function confirmSwaggerImport(mode) {
    const pending = pendingSwaggerImport.value
    if (!pending) return
    applyTreeImport(pending.proj, pending.parsed, mode, pending.sourceLabel || 'Swagger')
    pendingSwaggerImport.value = null
    swaggerImportConfirmOpen.value = false
  }

  function cancelSwaggerImport() {
    pendingSwaggerImport.value = null
    swaggerImportConfirmOpen.value = false
  }

  async function importBackup() {
    try {
      const filePath = await Native.SelectRequestBackupFile()
      if (!filePath) return
      const content = await Native.ReadRequestBackupFile(filePath)
      const parsed = parseExportFile(content)

      if (parsed.type === 'request') {
        // 单个请求的导出文件：追加到当前项目根目录，重新分配 id 避免与已有请求冲突
        if (!activeProject.value) return
        const item = jsonClone(parsed.request)
        item.id = newId('req')
        item.auth = normalizeAuth(item.auth)
        getTargetList().push(item)
        ensureTabOpen(item.id)
        activeId.value = item.id
        showNotification({ message: `已导入请求「${item.name || '未命名'}」`, type: 'success' })
        return
      }

      if (parsed.type === 'collection') {
        const existingCount = projects.value.length
        const importCount = parsed.collection.projects?.length ?? 0
        if (existingCount > 0 && importCount > 0) {
          pendingBackupImport.value = { kind: 'collection', collection: parsed.collection }
          backupImportMeta.value = {
            kind: 'collection',
            existingCount,
            importCount,
            showNewProject: false,
          }
          backupImportConfirmOpen.value = true
          return
        }
        applyCollectionBackupImport(parsed.collection, 'replace')
        return
      }

      const proj = activeProject.value
      if (!proj) return
      const existingCount = countProjectRequests(proj)
      const importCount = countProjectRequests(parsed.project)
      const hasLocalSettings = proj.environments.some(e => e.baseUrl || e.variables?.length)
      if ((existingCount > 0 && importCount > 0) || hasLocalSettings) {
        pendingBackupImport.value = { kind: 'project', proj, imported: parsed.project }
        backupImportMeta.value = {
          kind: 'project',
          existingCount,
          importCount,
          showNewProject: true,
        }
        backupImportConfirmOpen.value = true
        return
      }
      applyProjectBackupImport(proj, parsed.project, existingCount > 0 ? 'merge' : 'replace')
    } catch (e) {
      toastError(e?.message || String(e))
    }
  }

  function confirmBackupImport(mode) {
    const pending = pendingBackupImport.value
    if (!pending) return
    if (pending.kind === 'collection') {
      applyCollectionBackupImport(pending.collection, mode)
    } else {
      applyProjectBackupImport(pending.proj, pending.imported, mode)
    }
    pendingBackupImport.value = null
    backupImportConfirmOpen.value = false
  }

  function cancelBackupImport() {
    pendingBackupImport.value = null
    backupImportConfirmOpen.value = false
  }

  return {
    swaggerImportConfirmOpen,
    swaggerImportMeta,
    backupImportConfirmOpen,
    backupImportMeta,
    importSwagger,
    importPostman,
    importCurl,
    exportProjectBackup,
    exportCollectionBackup,
    exportProjectSwagger,
    exportRequest,
    importBackup,
    confirmSwaggerImport,
    cancelSwaggerImport,
    confirmBackupImport,
    cancelBackupImport,
  }
}
