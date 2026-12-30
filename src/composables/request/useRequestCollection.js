import { ref, computed, watch, onDeactivated, onUnmounted } from 'vue'
import * as Native from '../../desktop/api.js'
import { toastWarning, reportOperationError } from '@/utils/notification'
import { useDebouncedSave } from '@/composables/useDebouncedSave'
import { registerDurableFlush } from '@/utils/durableFlush'
import { createBlankRequest } from '@/utils/swagger'
import {
  createProject,
  createFolder,
  createEnvironment,
  findNodeContext,
  walkTree,
  countRequests,
  isRequestNode,
  normalizeProjectTabs,
  findRequestNode,
  getActiveEnvironment,
  cloneTreeNodeWithNewIds,
} from '@/utils/requestModel'
import { draftToRequest } from '@/utils/requestDraft'
import { sessionToRequest } from '@/utils/captureToRequest'
import {
  loadCollection,
  normalizeProjects,
  ensureActiveRequest,
  responseStorageKey,
} from './helpers'

export function useRequestCollection() {
  const projects = ref([createProject('默认项目')])
  const activeProjectId = ref('')
  const activeId = ref('')
  const activeFolderId = ref('')
  const collectionReady = ref(false)
  const loadError = ref('')
  const responsesByKey = ref({})
  const sidebarFilter = ref('')
  let persistEnabled = false
  let extraFields = {}

  const { scheduleSave: schedulePersist, flushSave: flushPersist } = useDebouncedSave(async () => {
    const payload = JSON.stringify({
      ...extraFields,
      version: 2,
      activeProjectId: activeProjectId.value,
      activeId: activeId.value,
      projects: projects.value,
    })
    await Native.SaveRequestCollection(payload)
  }, { delay: 500, onError: e => reportOperationError('保存请求集合', e) })

  async function initCollection() {
    loadError.value = ''
    try {
      await readProjects()
      persistEnabled = true
      collectionReady.value = true
    } catch (e) {
      loadError.value = '读取请求集合失败，原文件已保留。' + (e?.message || String(e))
    }
  }

  async function readProjects() {
    const saved = await loadCollection()
    extraFields = saved?.extraFields ?? {}

    if (saved?.projects?.length) {
      projects.value = saved.projects
      normalizeProjects(projects.value, saved.activeId)
      activeProjectId.value = saved.activeProjectId ?? projects.value[0]?.id ?? ''
      activeId.value = saved.activeId ?? ''
      ensureActiveRequest(projects, activeProjectId, activeId)
    } else {
      normalizeProjects(projects.value)
      activeProjectId.value = projects.value[0]?.id ?? ''
      ensureActiveRequest(projects, activeProjectId, activeId)
    }
  }

  void initCollection()

  const activeProject = computed(() =>
    projects.value.find((p) => p.id === activeProjectId.value) ?? projects.value[0],
  )

  const activeEnvironment = computed(() => getActiveEnvironment(activeProject.value))

  const baseUrl = computed({
    get: () => activeEnvironment.value?.baseUrl ?? '',
    set(v) {
      if (activeEnvironment.value) activeEnvironment.value.baseUrl = v
    },
  })

  const activeRequest = computed(() => {
    const proj = activeProject.value
    if (!proj || !activeId.value) return null
    return findRequestNode(proj.tree, activeId.value)
  })

  const openTabs = computed(() => {
    const proj = activeProject.value
    if (!proj) return []
    // 标签在读取、导入和切换项目时已整理。渲染时改写数组会触发自动保存。
    const pinned = new Set(proj.pinnedTabIds)
    const order = [
      ...proj.openTabIds.filter((id) => pinned.has(id)),
      ...proj.openTabIds.filter((id) => !pinned.has(id)),
    ]
    return order.map((id) => findRequestNode(proj.tree, id)).filter(Boolean)
  })

  function setResponse(val, key = responseStorageKey(activeProjectId.value, activeId.value)) {
    if (val == null) {
      const next = { ...responsesByKey.value }
      delete next[key]
      responsesByKey.value = next
    } else {
      responsesByKey.value = { ...responsesByKey.value, [key]: val }
    }
  }

  function clearResponsesForIds(projectId, ids) {
    if (!ids?.size) return
    const next = { ...responsesByKey.value }
    let changed = false
    for (const id of ids) {
      const key = responseStorageKey(projectId, id)
      if (key in next) {
        delete next[key]
        changed = true
      }
    }
    if (changed) responsesByKey.value = next
  }

  function persist() {
    if (!persistEnabled) return
    schedulePersist()
  }

  watch(projects, persist, { deep: true })
  watch([activeProjectId, activeId], persist)

  onDeactivated(() => {
    void flushPersist().catch(e => reportOperationError('保存请求集合', e))
  })

  const unregisterFlush = registerDurableFlush(() => flushPersist())
  onUnmounted(() => {
    unregisterFlush()
    void flushPersist().catch(e => reportOperationError('保存请求集合', e))
  })

  function selectProject(id) {
    activeProjectId.value = id
    const proj = projects.value.find((p) => p.id === id)
    if (!proj) return
    normalizeProjectTabs(proj, activeId.value)
    if (!activeId.value || !findRequestNode(proj.tree, activeId.value)) {
      activeId.value = proj.openTabIds[0] ?? ''
      if (!activeId.value) {
        walkTree(proj.tree, (n) => {
          if (!activeId.value && isRequestNode(n)) activeId.value = n.id
        })
        if (activeId.value) ensureTabOpen(activeId.value)
      }
    }
  }

  function ensureTabOpen(id) {
    const proj = activeProject.value
    if (!proj || !id) return
    if (!proj.openTabIds.includes(id)) proj.openTabIds.push(id)
  }

  function pruneTabs(removedIds) {
    const proj = activeProject.value
    if (!proj) return
    proj.openTabIds = proj.openTabIds.filter((id) => !removedIds.has(id))
    proj.pinnedTabIds = proj.pinnedTabIds.filter((id) => !removedIds.has(id))
  }

  function selectEnvironment(envId) {
    const proj = activeProject.value
    if (proj) proj.activeEnvId = envId
  }

  function selectRequest(id) {
    ensureTabOpen(id)
    activeId.value = id
    activeFolderId.value = ''
  }

  function closeTab(id) {
    const proj = activeProject.value
    if (!proj) return
    const idx = proj.openTabIds.indexOf(id)
    if (idx < 0) return
    const wasActive = activeId.value === id
    proj.openTabIds.splice(idx, 1)
    const pinIdx = proj.pinnedTabIds.indexOf(id)
    if (pinIdx >= 0) proj.pinnedTabIds.splice(pinIdx, 1)
    clearResponsesForIds(proj.id, new Set([id]))
    if (wasActive) {
      activeId.value = proj.openTabIds[idx] ?? proj.openTabIds[idx - 1] ?? ''
    }
  }

  function closeOtherTabs(keepId) {
    const proj = activeProject.value
    if (!proj) return
    const pinned = new Set(proj.pinnedTabIds)
    const removed = proj.openTabIds.filter((id) => id !== keepId && !pinned.has(id))
    clearResponsesForIds(proj.id, new Set(removed))
    proj.openTabIds = proj.openTabIds.filter((id) => id === keepId || pinned.has(id))
    if (!proj.openTabIds.includes(keepId)) ensureTabOpen(keepId)
    activeId.value = keepId
  }

  function closeAllTabs() {
    const proj = activeProject.value
    if (!proj) return
    const pinned = new Set(proj.pinnedTabIds)
    const removed = proj.openTabIds.filter((id) => !pinned.has(id))
    clearResponsesForIds(proj.id, new Set(removed))
    proj.openTabIds = proj.openTabIds.filter((id) => pinned.has(id))
    if (proj.openTabIds.length) {
      activeId.value = proj.openTabIds[0]
    } else {
      activeId.value = ''
    }
  }

  function togglePinTab(id) {
    const proj = activeProject.value
    if (!proj) return
    ensureTabOpen(id)
    const idx = proj.pinnedTabIds.indexOf(id)
    if (idx >= 0) proj.pinnedTabIds.splice(idx, 1)
    else proj.pinnedTabIds.push(id)
  }

  function isTabPinned(id) {
    return activeProject.value?.pinnedTabIds?.includes(id) ?? false
  }

  function selectFolder(id) {
    activeFolderId.value = id
    activeId.value = ''
  }

  function getTargetList(parentFolderId) {
    const proj = activeProject.value
    if (!proj) return []
    if (!parentFolderId) return proj.tree
    const ctx = findNodeContext(proj.tree, parentFolderId)
    if (ctx?.node?.type === 'folder') {
      if (!ctx.node.children) ctx.node.children = []
      return ctx.node.children
    }
    return proj.tree
  }

  function addRequest(parentFolderId) {
    const item = createBlankRequest()
    const list = getTargetList(parentFolderId)
    list.push(item)
    ensureTabOpen(item.id)
    activeId.value = item.id
    const ctx = parentFolderId ? findNodeContext(activeProject.value.tree, parentFolderId) : null
    if (ctx?.node) ctx.node.expanded = true
  }

  function addRequestFromDraft(session, parentFolderId) {
    const item = draftToRequest(session)
    const list = getTargetList(parentFolderId)
    list.push(item)
    ensureTabOpen(item.id)
    activeId.value = item.id
    const ctx = parentFolderId ? findNodeContext(activeProject.value.tree, parentFolderId) : null
    if (ctx?.node) ctx.node.expanded = true
    return item
  }

  function addRequestFromSession(session, parentFolderId) {
    const item = sessionToRequest(session)
    const list = getTargetList(parentFolderId)
    list.push(item)
    ensureTabOpen(item.id)
    activeId.value = item.id
    const ctx = parentFolderId ? findNodeContext(activeProject.value.tree, parentFolderId) : null
    if (ctx?.node) ctx.node.expanded = true
    return item
  }

  function addFolder(parentFolderId, name = '新目录') {
    const folder = createFolder(name)
    const list = getTargetList(parentFolderId)
    list.push(folder)
    activeFolderId.value = folder.id
    return folder
  }

  function collectNodeIds(node, ids = []) {
    ids.push(node.id)
    if (node.type === 'folder' && node.children) {
      for (const c of node.children) collectNodeIds(c, ids)
    }
    return ids
  }

  function removeNode(id) {
    const proj = activeProject.value
    if (!proj) return
    const ctx = findNodeContext(proj.tree, id)
    if (!ctx) return
    const removedIds = new Set(collectNodeIds(ctx.node))
    ctx.list.splice(ctx.index, 1)
    if (removedIds.has(activeFolderId.value)) activeFolderId.value = ''

    pruneTabs(removedIds)
    clearResponsesForIds(proj.id, removedIds)
    if (removedIds.has(activeId.value)) {
      if (proj.openTabIds.length) {
        activeId.value = proj.openTabIds[proj.openTabIds.length - 1]
      } else if (!countRequests(proj.tree)) {
        activeId.value = ''
      } else {
        let nextId = ''
        walkTree(proj.tree, (n) => {
          if (!nextId && isRequestNode(n)) nextId = n.id
        })
        activeId.value = nextId
        ensureTabOpen(nextId)
      }
    }
  }

  function duplicateNode(id) {
    const proj = activeProject.value
    if (!proj) return
    const ctx = findNodeContext(proj.tree, id)
    if (!ctx) return
    const clone = cloneTreeNodeWithNewIds(ctx.node)
    if (clone.type === 'request') clone.name = `${clone.name} (副本)`
    if (clone.type === 'folder') clone.name = `${clone.name} (副本)`
    ctx.list.splice(ctx.index + 1, 0, clone)
    if (clone.type === 'request') {
      ensureTabOpen(clone.id)
      activeId.value = clone.id
    }
  }

  function renameNode(id, name) {
    const ctx = findNodeContext(activeProject.value?.tree ?? [], id)
    if (ctx) ctx.node.name = name
  }

  function renameProject(id, name) {
    const p = projects.value.find((x) => x.id === id)
    if (p) p.name = name.trim() || p.name
  }

  function addProject(name = '新项目') {
    const p = createProject(name)
    projects.value.push(p)
    activeProjectId.value = p.id
    const firstId = p.tree[0]?.children?.[0]?.id ?? ''
    activeId.value = firstId
    normalizeProjectTabs(p, firstId)
  }

  function removeProject(id) {
    if (projects.value.length <= 1) {
      toastWarning('至少保留一个项目')
      return
    }
    const idx = projects.value.findIndex((p) => p.id === id)
    if (idx < 0) return
    const [removed] = projects.value.splice(idx, 1)
    const removedIds = new Set()
    walkTree(removed.tree, (node) => removedIds.add(node.id))
    clearResponsesForIds(id, removedIds)
    if (activeProjectId.value === id) {
      activeId.value = ''
      activeFolderId.value = ''
      selectProject(projects.value[0].id)
    }
  }

  function addEnvironment(name = '新环境', baseUrl = '') {
    const proj = activeProject.value
    if (!proj) return
    const env = createEnvironment(name, baseUrl)
    proj.environments.push(env)
    proj.activeEnvId = env.id
  }

  function removeEnvironment(envId) {
    const proj = activeProject.value
    if (!proj || proj.environments.length <= 1) {
      toastWarning('至少保留一个环境')
      return
    }
    const idx = proj.environments.findIndex((e) => e.id === envId)
    if (idx < 0) return
    proj.environments.splice(idx, 1)
    if (proj.activeEnvId === envId) proj.activeEnvId = proj.environments[0].id
  }

  return {
    collectionReady,
    loadError,
    initCollection,
    projects,
    activeProjectId,
    activeProject,
    activeEnvironment,
    activeId,
    activeFolderId,
    activeRequest,
    openTabs,
    baseUrl,
    sidebarFilter,
    responsesByKey,
    setResponse,
    clearResponsesForIds,
    getTargetList,
    ensureTabOpen,
    selectProject,
    selectEnvironment,
    selectRequest,
    closeTab,
    closeOtherTabs,
    closeAllTabs,
    togglePinTab,
    isTabPinned,
    selectFolder,
    addRequest,
    addRequestFromDraft,
    addRequestFromSession,
    addFolder,
    removeNode,
    duplicateNode,
    renameNode,
    renameProject,
    addProject,
    removeProject,
    addEnvironment,
    removeEnvironment,
  }
}
