import { computed, onScopeDispose, ref, shallowReactive, shallowRef, triggerRef, watch } from 'vue'
import { GetCaptureWorkspaceSummaries } from '@/desktop/api'
import { Events } from '@/desktop/runtime'
import { getPrefSection, isPreferencesReady, patchPrefSection, flushPrefSave } from '@/utils/preferencesStore'
import { sameSniffSession, sniffSessionKey } from '@/utils/sniffTraffic'
import { historyDelta, historyPageRevision, loadedSniffSession } from '../useSniffSessions'

const section = 'sniffWorkspaces'
const batchSize = 500
export const workspacePageSize = 50

function validKey(row) {
  return typeof row?.id === 'string' && row.id.trim() && Number.isSafeInteger(row.seq) && row.seq > 0
    && typeof row.timestamp === 'string' && Number.isFinite(Date.parse(row.timestamp))
}

// A manually re-added session may share an ID with an expired reference.
function uniqueKeys(rows, existing = []) {
  const seen = new Set(existing.map(key => JSON.stringify(key)))
  const keys = []
  for (const row of rows) {
    if (!validKey(row)) continue
    const key = sniffSessionKey(row)
    const identity = JSON.stringify(key)
    if (seen.has(identity)) continue
    seen.add(identity)
    keys.push(key)
  }
  return keys
}

function workspace(name, keys = []) {
  return shallowReactive({ name, keys, query: '', filter: 'all', page: 1, scroll: 0 })
}

export function useSniffWorkspaces() {
  const groups = shallowRef([])
  const active = shallowRef(null)
  const visible = ref(false)
  const source = shallowRef([])
  const picked = shallowRef(null)
  const summaries = shallowRef(null)
  const loading = ref(false)
  const readCount = ref(0)
  const error = ref('')
  const saveError = ref(false)
  const available = isPreferencesReady()
  let initialized = false
  let pending = null
  let writeVersion = 0

  function nameError(value, current = null) {
    const name = typeof value === 'string' ? value.trim().normalize() : ''
    if (!name) return '请输入工作区名称'
    if (Array.from(name).length > 48) return '工作区名称最多 48 个字符'
    if (groups.value.some(item => item !== current && item.name.toLowerCase() === name.toLowerCase())) return '工作区名称已存在'
    return ''
  }

  function restore() {
    const saved = getPrefSection(section)?.groups
    if (!Array.isArray(saved)) return
    for (const group of saved) {
      if (nameError(group?.name) || !Array.isArray(group.keys)) continue
      groups.value.push(workspace(group.name.trim().normalize(), uniqueKeys(group.keys)))
    }
    active.value = groups.value[0] || null
  }

  // Never save a summary, search text, or a reference to a full detail object.
  async function save() {
    if (!available) return
    const version = ++writeVersion
    patchPrefSection(section, { groups: groups.value.map(({ name, keys }) => ({ name, keys })) })
    try {
      await flushPrefSave()
      if (version === writeVersion) saveError.value = false
    } catch {
      if (version === writeVersion) saveError.value = true
    }
  }

  // Publish only a complete snapshot. During a failed or cancelled read nothing
  // is eligible for cleanup or export, including entries from earlier batches.
  async function refresh(added = null) {
    const keys = added && summaries.value ? added : active.value?.keys || []
    const next = added && summaries.value ? new Map(summaries.value) : new Map()
    const request = { next, removed: new Set(), changed: new Set() }
    pending = request
    summaries.value = null
    error.value = ''
    readCount.value = 0
    loading.value = !!keys.length
    try {
      for (let i = 0; i < keys.length; i += batchSize) {
        const batch = keys.slice(i, i + batchSize)
        request.changed.clear()
        const result = await GetCaptureWorkspaceSummaries(batch)
        if (request !== pending) return
        if (!Array.isArray(result)) throw new Error()
        const rows = new Map(result.map(row => [row.id, row]))
        for (const key of batch) {
          const row = rows.get(key.id)
          // 实时增量可能先于旧批次抵达，不能让旧摘要恢复已被替换的引用。
          if (request.changed.has(key.id) && !sameSniffSession(key, loadedSniffSession(key.id))) continue
          if (sameSniffSession(key, row) && !request.removed.has(key.id)) next.set(key.id, row)
        }
        readCount.value += batch.length
      }
      summaries.value = next
    } catch {
      if (request === pending) error.value = '未能完整读取会话摘要。请检查历史记录后重试，工作区引用已保留。'
    } finally {
      if (request === pending) {
        pending = null
        loading.value = false
      }
    }
  }

  function open(rows, session = null) {
    if (!initialized && available) {
      restore()
      initialized = true
    }
    // Freeze the displayed list before live arrivals change the count.
    source.value = rows.filter(validKey).map(sniffSessionKey)
    picked.value = validKey(session) ? sniffSessionKey(session) : null
    visible.value = true
    return refresh()
  }

  function close() {
    visible.value = false
    pending = null
    loading.value = false
    summaries.value = null
    source.value = []
    picked.value = null
  }

  function select(group) {
    active.value = group
    return refresh()
  }

  function create(name) {
    if (!available || nameError(name)) return
    const group = workspace(name.trim().normalize())
    groups.value = [...groups.value, group]
    void select(group)
    void save()
  }

  function rename(name) {
    if (!active.value || nameError(name, active.value)) return
    active.value.name = name.trim().normalize()
    void save()
  }

  function removeGroup() {
    const index = groups.value.indexOf(active.value)
    if (index < 0) return
    groups.value = groups.value.filter(item => item !== active.value)
    void select(groups.value[index] || groups.value.at(-1) || null)
    void save()
  }

  function add(rows) {
    if (!active.value) return 0
    const keys = uniqueKeys(rows, active.value.keys)
    if (!keys.length) return 0
    active.value.keys = [...keys, ...active.value.keys]
    void save()
    void refresh(keys)
    return keys.length
  }

  function remove(keys) {
    if (!active.value || !summaries.value || !keys.length) return
    const removed = new Set(keys)
    active.value.keys = active.value.keys.filter(key => !removed.has(key))
    void save()
  }

  function invalidate(ids, removed) {
    if (!visible.value) return
    const map = pending?.next || summaries.value
    let changed = false
    for (const id of ids) {
      pending?.changed.add(id)
      if (!removed && (!map?.has(id) || sameSniffSession(map.get(id), loadedSniffSession(id)))) continue
      pending?.removed.add(id)
      if (map?.delete(id)) changed = true
    }
    if (changed && !pending) triggerRef(summaries)
  }

  watch(historyDelta, delta => {
    if (delta) invalidate(delta.ids, delta.removed)
  }, { flush: 'sync' })
  // A pruned reference may be outside the main list's loaded range.
  watch(visible, (shown, _, onCleanup) => {
    if (shown) onCleanup(Events.On('sniff-history-pruned', ({ data }) => invalidate(data || [], true)))
  }, { flush: 'sync' })
  watch(historyPageRevision, () => {
    if (visible.value) void refresh()
  }, { flush: 'sync' })
  onScopeDispose(close)

  const entries = computed(() => {
    if (!summaries.value || !active.value) return []
    return active.value.keys.map(key => {
      const row = summaries.value.get(key.id)
      return { key, row: sameSniffSession(key, row) ? row : null }
    })
  })
  const expired = computed(() => entries.value.filter(item => !item.row).map(item => item.key))
  const filtered = computed(() => {
    if (!active.value) return []
    const { query, filter } = active.value
    const text = query.trim().toLowerCase()
    return entries.value.filter(({ key, row }) => {
      if (filter === 'expired' && row) return false
      if (filter === 'valid' && !row) return false
      if (filter === 'error' && !row?.failed && !(row?.statusCode >= 400)) return false
      if (filter === 'streaming' && !row?.streaming) return false
      return !text || ('#' + key.seq).includes(text) || !!row &&
        [row.url, row.method, row.statusCode, row.contentType].some(field => String(field ?? '').toLowerCase().includes(text))
    })
  })
  const exportKeys = computed(() => filtered.value.filter(item => item.row).map(item => sniffSessionKey(item.key)))
  const pageRows = computed(() => {
    const start = ((active.value?.page || 1) - 1) * workspacePageSize
    return filtered.value.slice(start, start + workspacePageSize)
  })
  watch(filtered, rows => {
    const group = active.value
    if (group && summaries.value) group.page = Math.min(group.page, Math.max(1, Math.ceil(rows.length / workspacePageSize)))
  })

  return {
    visible, available, groups, active, source, picked, loading, readCount, error, saveError, save,
    expired, filtered, pageRows, exportKeys, open, close, select, refresh, create, nameError, rename, removeGroup, add, remove,
  }
}
