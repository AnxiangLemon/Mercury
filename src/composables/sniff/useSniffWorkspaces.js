import { computed, onScopeDispose, ref, shallowReactive, shallowRef, triggerRef, watch } from 'vue'
import { GetCaptureWorkspaceSummaries } from '@/desktop/api'
import { Events } from '@/desktop/runtime'
import { getPrefSection, isPreferencesReady, patchPrefSection, flushPrefSave } from '@/utils/preferencesStore'
import { sameSniffSession, sniffSessionKey } from '@/utils/sniffTraffic'
import { historyDelta, historyPageRevision, loadedSniffSession, outsideHistoryDelta } from '../useSniffSessions'

const section = 'sniffWorkspaces'
const batchSize = 500
const updateInterval = 120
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
  const updating = ref(false)
  const readCount = ref(0)
  const error = ref('')
  const saveError = ref(false)
  const available = isPreferencesReady()
  let initialized = false
  let pending = null
  let writeVersion = 0
  let updateTimer = null
  let updateRead = null
  // id -> 待核对的会话引用。空数组表示已删除或被替换，不再发起查询。
  const updates = shallowReactive(new Map())
  const members = computed(() => {
    const byId = new Map()
    for (const key of active.value?.keys || []) {
      const keys = byId.get(key.id)
      if (keys) keys.push(key)
      else byId.set(key.id, [key])
    }
    return byId
  })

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

  async function readBatch(keys) {
    const result = await GetCaptureWorkspaceSummaries(keys)
    if (!Array.isArray(result)) throw new Error()
    return new Map(result.map(row => [row.id, row]))
  }

  function cancelUpdates() {
    clearTimeout(updateTimer)
    updateTimer = null
    updateRead = null
    updating.value = false
    updates.clear()
  }

  function readFailed() {
    cancelUpdates()
    summaries.value = null
    error.value = '未能完整读取会话摘要。请检查历史记录后重试，工作区引用已保留。'
  }

  // 只在当前批次全部成功后发布。读取失败或取消时不允许导出或清理部分结果。
  async function refresh(added = null) {
    // 手工加入时一并补读排队的变更，不能沿用失效前的快照。
    const extending = added && summaries.value
    const next = extending ? new Map(summaries.value) : new Map()
    const keys = extending ? [...added] : active.value?.keys || []
    if (extending) {
      for (const [id, refs] of updates) {
        next.delete(id)
        for (const key of refs) keys.push(key)
      }
    }
    cancelUpdates()
    const request = { next, removed: new Set() }
    pending = request
    summaries.value = null
    error.value = ''
    readCount.value = 0
    loading.value = !!keys.length
    try {
      for (let i = 0; i < keys.length; i += batchSize) {
        const batch = keys.slice(i, i + batchSize)
        const rows = await readBatch(batch)
        if (request !== pending) return
        for (const key of batch) {
          const row = rows.get(key.id)
          if (sameSniffSession(key, row) && !request.removed.has(key.id)) next.set(key.id, row)
        }
        readCount.value += batch.length
      }
      summaries.value = next
    } catch {
      if (request === pending) readFailed()
    } finally {
      if (request === pending) {
        pending = null
        loading.value = false
        scheduleUpdates()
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
    cancelUpdates()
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
    for (const key of keys) {
      const refs = updates.get(key.id)
      if (refs?.includes(key)) updates.set(key.id, refs.filter(item => item !== key))
    }
    scheduleUpdates()
    void save()
  }

  function scheduleUpdates() {
    updating.value = updates.size > 0
    if (!updating.value || pending || updateRead || updateTimer != null) return
    updateTimer = setTimeout(flushUpdates, updateInterval)
  }

  // 连续淘汰只触发一次列表投影；实时摘要必须经工作区接口过滤后才能参与筛选。
  async function flushUpdates() {
    updateTimer = null
    if (!updates.size) return
    const request = new Map(updates)
    updateRead = request
    const keys = [...request.values()].flat()
    const rows = new Map()
    try {
      for (let i = 0; i < keys.length; i += batchSize) {
        const batch = await readBatch(keys.slice(i, i + batchSize))
        if (request !== updateRead) return
        for (const [id, row] of batch) rows.set(id, row)
      }
      let changed = false
      for (const [id, refs] of request) {
        // 每次增量生成一个新引用。同一会话在读取期间再次变化时留给下一批。
        if (updates.get(id) !== refs) continue
        updates.delete(id)
        const row = rows.get(id)
        if (refs.some(key => sameSniffSession(key, row))) summaries.value.set(id, row)
        else summaries.value.delete(id)
        changed = true
      }
      if (changed) triggerRef(summaries)
    } catch {
      if (request === updateRead) readFailed()
    } finally {
      if (request === updateRead) {
        updateRead = null
        scheduleUpdates()
      }
    }
  }

  function invalidate(ids, removed, reconcile = false) {
    if (!visible.value || (!pending && !summaries.value)) return
    for (const id of ids) {
      const keys = members.value.get(id)
      if (!keys) continue
      // 校准只覆盖主列表的当前历史范围，缺席不等同于从存储中删除。
      if (reconcile) {
        updates.set(id, [...keys])
        continue
      }
      const latest = !removed && loadedSniffSession(id)
      const key = latest && keys.find(item => sameSniffSession(item, latest))
      if (key) {
        updates.set(id, [key])
      } else if (pending) {
        pending.removed.add(id)
        pending.next.delete(id)
        updates.delete(id)
      } else {
        updates.set(id, [])
      }
    }
    scheduleUpdates()
  }

  // 增量日志重置后，主快照可能只覆盖当前域名或部分历史。只在校准时遍历成员，
  // 跳过已确认未变的版本。范围外、无版本或复用 ID 的引用仍需走工作区摘要接口。
  function* reconcileIds(previousRevision) {
    for (const id of members.value.keys()) {
      const latest = loadedSniffSession(id)
      const before = summaries.value?.get(id)
      if (latest?.revision > 0 && latest.revision <= previousRevision && sameSniffSession(before, latest)
        && before.streaming === latest.streaming && before.statusCode === latest.statusCode
        && !!before.failed === !!(latest.failed || latest.error)) continue
      yield id
    }
  }

  watch(historyDelta, delta => {
    if (!delta) return
    const ids = delta.reconcile ? reconcileIds(delta.previousRevision) : delta.ids
    invalidate(ids, delta.removed, delta.reconcile)
  }, { flush: 'sync' })
  watch(outsideHistoryDelta, delta => {
    if (delta) invalidate(delta.ids, delta.removed, !delta.removed)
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
  const expired = computed(() => updating.value ? [] : entries.value.filter(item => !item.row).map(item => item.key))
  const matches = computed(() => {
    const filter = active.value?.filter
    const text = active.value?.query.trim().toLowerCase()
    return (key, row) => {
      if (filter === 'expired' && row) return false
      if (filter === 'valid' && !row) return false
      if (filter === 'error' && !row?.failed && !(row?.statusCode >= 400)) return false
      if (filter === 'streaming' && !row?.streaming) return false
      return !text || ('#' + key.seq).includes(text) || !!row &&
        [row.url, row.method, row.statusCode, row.contentType].some(field => String(field ?? '').toLowerCase().includes(text))
    }
  })
  const filtered = computed(() => {
    const include = matches.value
    return entries.value.filter(({ key, row }) => include(key, row))
  })
  const validCount = computed(() => filtered.value.reduce((n, item) => n + Number(!!item.row), 0))
  // 导出范围冻结在已确认的筛选结果。命中任一待核对项时整组选区等待，
  // 不因范围外的长连接持续更新而锁住静态会话，也不把新到的行追加进选区。
  const exportCount = computed(() => {
    if (!updating.value || !validCount.value) return validCount.value
    if (filtered.value.length <= updates.size) {
      if (filtered.value.some(item => item.row && updates.has(item.key.id))) return 0
    } else {
      for (const id of updates.keys()) {
        const row = summaries.value?.get(id)
        if (row && matches.value(row, row) && members.value.get(id)?.some(key => sameSniffSession(key, row))) return 0
      }
    }
    return validCount.value
  })
  const exportKeys = computed(() => exportCount.value ? filtered.value.filter(item => item.row).map(item => sniffSessionKey(item.key)) : [])
  const pageRows = computed(() => {
    const start = ((active.value?.page || 1) - 1) * workspacePageSize
    return filtered.value.slice(start, start + workspacePageSize)
  })
  watch(filtered, rows => {
    const group = active.value
    if (group && summaries.value) group.page = Math.min(group.page, Math.max(1, Math.ceil(rows.length / workspacePageSize)))
  })

  return {
    visible, available, groups, active, source, picked, loading, updating, readCount, error, saveError, save,
    expired, filtered, pageRows, exportCount, exportKeys, open, close, select, refresh, create, nameError, rename, removeGroup, add, remove,
  }
}
