import { ref, reactive, computed } from 'vue'
import { Events } from '../desktop/runtime.js'
import * as Native from '../desktop/api.js'

/*
 * 便签数据由 Rust 端持有（notesstore）。前端保留一份本地副本用于即时渲染：
 * - 所有修改仍以不可变方式写入 notes.value；
 * - 保存时把本地副本与「Rust 已确认的基线」做字段级 diff，生成细粒度操作提交给 NotesApply；
 * - Rust 端被 MCP 等其它来源修改时推送 notes:changed，前端拉取快照并重放尚未提交的本地修改。
 * 这样 AI 与界面同时修改同一便签的不同字段不会互相覆盖。
 */

const SAVE_DELAY_MS = 500
const ORDER_STEP = 1024

export const NOTE_VIEW = {
  ACTIVE: 'active',
  PROJECTS: 'projects',
  TRASH: 'trash', // 内部 key 保持兼容；便签删除后进入回收站
}

export const NOTE_KIND = { NOTE: 'note', PROJECT: 'project' }

export const PROJECT_STATUS = [
  { value: 'active', label: '进行中' },
  { value: 'paused', label: '暂停' },
  { value: 'blocked', label: '受阻' },
  { value: 'done', label: '已完成' },
]
const STATUS_VALUES = new Set(PROJECT_STATUS.map((s) => s.value))

export function projectStatusLabel(value) {
  return PROJECT_STATUS.find((s) => s.value === value)?.label || ''
}

export const notes = ref([])
export const ready = ref(false)
export const noteSaveState = ref('saved')
export const noteSaveError = ref('')

export const filter = reactive({
  view: NOTE_VIEW.ACTIVE,
})

let saveTimer = null
let initPromise = null
let revision = 0
let savedRevision = 0
/** Rust 已确认的状态：id -> note */
let baseline = new Map()
/** 串行化 flush 与远端重同步 */
let syncChain = Promise.resolve()

function runExclusive(fn) {
  const run = syncChain.then(fn, fn)
  syncChain = run.catch(() => {})
  return run
}

function genId(prefix = 'n') {
  const rand = Math.random().toString(36).slice(2, 10)
  return `${prefix}_${Date.now().toString(36)}${rand}`
}

function str(v) {
  return typeof v === 'string' ? v : ''
}

function normalizeTodo(raw, idx = 0) {
  const now = Date.now()
  const done = !!raw?.done
  const archived = !!raw?.archived
  return {
    id: typeof raw?.id === 'string' && raw.id ? raw.id : genId('t'),
    text: str(raw?.text),
    done,
    pinned: !!raw?.pinned && !done && !archived,
    archived,
    archivedAt: archived && Number.isFinite(raw?.archivedAt) ? raw.archivedAt : 0,
    createdAt: Number.isFinite(raw?.createdAt) ? raw.createdAt : now,
    doneAt: Number.isFinite(raw?.doneAt) ? raw.doneAt : 0,
    order: Number.isFinite(raw?.order) ? raw.order : (idx + 1) * ORDER_STEP,
    by: str(raw?.by),
  }
}

function normalizeTodos(list) {
  if (!Array.isArray(list)) return []
  return list.map((t, i) => normalizeTodo(t, i))
}

function normalizeLog(raw) {
  return {
    id: typeof raw?.id === 'string' && raw.id ? raw.id : genId('l'),
    at: Number.isFinite(raw?.at) && raw.at > 0 ? raw.at : Date.now(),
    text: str(raw?.text),
    by: str(raw?.by),
  }
}

function normalizeNote(raw, idx = 0) {
  const now = Date.now()
  const kind = raw?.kind === NOTE_KIND.PROJECT ? NOTE_KIND.PROJECT : NOTE_KIND.NOTE
  let status = str(raw?.status)
  if (!STATUS_VALUES.has(status)) status = kind === NOTE_KIND.PROJECT ? 'active' : ''
  return {
    id: typeof raw?.id === 'string' && raw.id ? raw.id : genId('n'),
    kind,
    title: str(raw?.title),
    content: str(raw?.content),
    pinned: !!raw?.pinned,
    createdAt: Number.isFinite(raw?.createdAt) ? raw.createdAt : now,
    updatedAt: Number.isFinite(raw?.updatedAt) ? raw.updatedAt : (Number.isFinite(raw?.createdAt) ? raw.createdAt : now),
    deletedAt: Number.isFinite(raw?.deletedAt) ? raw.deletedAt : 0,
    order: Number.isFinite(raw?.order) ? raw.order : (idx + 1) * ORDER_STEP,
    key: str(raw?.key),
    path: str(raw?.path),
    status,
    nextStep: str(raw?.nextStep),
    todos: normalizeTodos(raw?.todos),
    log: Array.isArray(raw?.log) ? raw.log.map(normalizeLog) : [],
  }
}

// ---- diff / 操作 ----

const NOTE_FIELDS = ['kind', 'title', 'content', 'pinned', 'updatedAt', 'deletedAt', 'order', 'key', 'path', 'status', 'nextStep']
const TODO_FIELDS = ['text', 'done', 'pinned', 'archived', 'archivedAt', 'doneAt', 'order']
const LOG_FIELDS = ['at', 'text']

function changedFields(prev, next, fields) {
  let patch = null
  for (const f of fields) {
    if (prev[f] !== next[f]) {
      patch ??= {}
      patch[f] = next[f]
    }
  }
  return patch
}

function plain(obj) {
  return JSON.parse(JSON.stringify(obj))
}

function diffChildren(ops, noteId, prevList, nextList, kind, fields) {
  const prevMap = new Map((prevList || []).map((x) => [x.id, x]))
  const nextIds = new Set()
  const cap = kind === 'Todo' ? 'todo' : 'log'
  for (const item of nextList || []) {
    nextIds.add(item.id)
    const prev = prevMap.get(item.id)
    if (!prev) {
      ops.push({ op: `add${kind}`, noteId, [cap]: plain(item) })
    } else if (prev !== item) {
      const patch = changedFields(prev, item, fields)
      if (patch) ops.push({ op: `patch${kind}`, noteId, id: item.id, patch })
    }
  }
  for (const id of prevMap.keys()) {
    if (!nextIds.has(id)) ops.push({ op: `remove${kind}`, noteId, id })
  }
}

function diffOps(base, list) {
  const ops = []
  const seen = new Set()
  for (const n of list) {
    seen.add(n.id)
    const prev = base.get(n.id)
    if (!prev) {
      ops.push({ op: 'createNote', note: plain(n) })
      continue
    }
    if (prev === n) continue
    const patch = changedFields(prev, n, NOTE_FIELDS)
    if (patch) ops.push({ op: 'patchNote', noteId: n.id, patch })
    if (prev.todos !== n.todos) diffChildren(ops, n.id, prev.todos, n.todos, 'Todo', TODO_FIELDS)
    if (prev.log !== n.log) diffChildren(ops, n.id, prev.log, n.log, 'Log', LOG_FIELDS)
  }
  for (const id of base.keys()) {
    if (!seen.has(id)) ops.push({ op: 'purgeNote', noteId: id })
  }
  return ops
}

/** 在快照上重放尚未提交的本地操作（语义与 Rust 端 applyOp 一致，缺失目标忽略）。 */
function applyOpsLocal(list, ops) {
  let next = list.slice()
  const idxOf = (id) => next.findIndex((n) => n.id === id)
  const childOp = (op, key, fn) => {
    const i = idxOf(op.noteId)
    if (i < 0) return
    next[i] = { ...next[i], [key]: fn(next[i][key] || []) }
  }
  for (const op of ops) {
    switch (op.op) {
      case 'createNote':
        if (idxOf(op.note.id) < 0) next = [normalizeNote(op.note), ...next]
        break
      case 'patchNote': {
        const i = idxOf(op.noteId)
        if (i >= 0) next[i] = { ...next[i], ...op.patch }
        break
      }
      case 'purgeNote':
        next = next.filter((n) => n.id !== op.noteId)
        break
      case 'addTodo':
        childOp(op, 'todos', (l) => (l.some((t) => t.id === op.todo.id) ? l : [...l, normalizeTodo(op.todo)]))
        break
      case 'patchTodo':
        childOp(op, 'todos', (l) => l.map((t) => (t.id === op.id ? { ...t, ...op.patch } : t)))
        break
      case 'removeTodo':
        childOp(op, 'todos', (l) => l.filter((t) => t.id !== op.id))
        break
      case 'addLog':
        childOp(op, 'log', (l) => (l.some((e) => e.id === op.log.id) ? l : [...l, normalizeLog(op.log)]))
        break
      case 'patchLog':
        childOp(op, 'log', (l) => l.map((e) => (e.id === op.id ? { ...e, ...op.patch } : e)))
        break
      case 'removeLog':
        childOp(op, 'log', (l) => l.filter((e) => e.id !== op.id))
        break
    }
  }
  return next
}

function toBaseline(list) {
  return new Map(list.map((n) => [n.id, n]))
}

function scheduleSave() {
  if (!ready.value) return
  revision++
  noteSaveState.value = 'pending'
  clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    void flushSave()
  }, SAVE_DELAY_MS)
}

export function flushSave() {
  clearTimeout(saveTimer)
  saveTimer = null
  if (!ready.value) return Promise.resolve(false)
  if (savedRevision === revision) return Promise.resolve(true)
  return runExclusive(async () => {
    try {
      while (savedRevision !== revision) {
        const writingRevision = revision
        const list = notes.value
        const ops = diffOps(baseline, list)
        noteSaveState.value = 'saving'
        if (ops.length) await Native.NotesApply(JSON.stringify(ops))
        baseline = toBaseline(list)
        savedRevision = writingRevision
      }
      noteSaveState.value = 'saved'
      noteSaveError.value = ''
      return true
    } catch (e) {
      noteSaveState.value = 'error'
      noteSaveError.value = e?.message || String(e)
      console.error('flushSave notes', e)
      return false
    }
  })
}

async function loadSnapshot() {
  const raw = await Native.NotesSnapshot()
  const data = raw?.trim() ? JSON.parse(raw) : {}
  const list = Array.isArray(data?.notes) ? data.notes : []
  return list.map((n, i) => normalizeNote(n, i))
}

/** Rust 端被其它来源修改：拉取快照，并重放本地尚未提交的修改。 */
function resyncFromBackend() {
  if (!ready.value) return Promise.resolve()
  return runExclusive(async () => {
    try {
      const fresh = await loadSnapshot()
      const pending = diffOps(baseline, notes.value)
      baseline = toBaseline(fresh)
      notes.value = pending.length ? applyOpsLocal(fresh, pending) : fresh
      if (pending.length && savedRevision === revision) revision++
    } catch (e) {
      console.error('resync notes', e)
    }
  }).then(() => {
    if (savedRevision !== revision) scheduleSave()
  })
}

let eventsBound = false
function bindRemoteEvents() {
  if (eventsBound) return
  eventsBound = true
  Events.On('notes:changed', (ev) => {
    const payload = Array.isArray(ev?.data) ? ev.data[0] : ev?.data
    if (payload?.source === 'ui') return
    void resyncFromBackend()
  })
}

export async function initNotes() {
  if (initPromise) return initPromise
  initPromise = (async () => {
    try {
      const list = await loadSnapshot()
      notes.value = list
      baseline = toBaseline(list)
      noteSaveState.value = 'saved'
      noteSaveError.value = ''
    } catch (e) {
      console.error('initNotes', e)
      notes.value = []
      baseline = new Map()
      noteSaveState.value = 'error'
      noteSaveError.value = '加载便签失败，原件已保留。' + (e?.message || String(e))
      initPromise = null
      return
    }
    bindRemoteEvents()
    ready.value = true
  })()
  return initPromise
}

function maxOrder() {
  let m = 0
  for (const n of notes.value) {
    if (!n.deletedAt && n.order > m) m = n.order
  }
  return m
}

function maxTodoOrder(todos) {
  let m = 0
  for (const t of todos) {
    if (t.order > m) m = t.order
  }
  return m
}

function findNoteIndex(id) {
  return notes.value.findIndex((n) => n.id === id)
}

function isNoteArchived(id) {
  const idx = findNoteIndex(id)
  return idx >= 0 && !!notes.value[idx].deletedAt
}

function replaceNoteAt(idx, nextNote) {
  const next = notes.value.slice()
  nextNote = { ...nextNote, updatedAt: Date.now() }
  next[idx] = nextNote
  notes.value = next
  scheduleSave()
  return nextNote
}

export function createNote(patch = {}) {
  const now = Date.now()
  const note = normalizeNote({
    id: genId('n'),
    title: '',
    content: '',
    pinned: false,
    createdAt: now,
    deletedAt: 0,
    order: maxOrder() + ORDER_STEP,
    todos: [],
    ...patch,
  })
  notes.value = [note, ...notes.value]
  scheduleSave()
  return note
}

export function updateNote(id, patch) {
  const idx = findNoteIndex(id)
  if (idx < 0) return null
  const restoring = patch.deletedAt === 0
  if (isNoteArchived(id) && !restoring) return null
  const current = notes.value[idx]
  let changed = false
  for (const key of Object.keys(patch)) {
    if (key === 'todos') {
      if (patch.todos !== current.todos) {
        changed = true
        break
      }
      continue
    }
    if (current[key] !== patch[key]) {
      changed = true
      break
    }
  }
  if (!changed) return current
  const merged = {
    ...current,
    ...patch,
    todos: patch.todos != null ? normalizeTodos(patch.todos) : current.todos,
  }
  return replaceNoteAt(idx, merged)
}

export function deleteNote(id) {
  return updateNote(id, { deletedAt: Date.now(), pinned: false })
}

export function restoreNote(id) {
  return updateNote(id, { deletedAt: 0 })
}

export function togglePin(id) {
  if (isNoteArchived(id)) return null
  const n = notes.value.find((x) => x.id === id)
  if (!n) return null
  return updateNote(id, { pinned: !n.pinned })
}

export function purgeNote(id) {
  const idx = findNoteIndex(id)
  if (idx < 0) return false
  const next = notes.value.slice()
  next.splice(idx, 1)
  notes.value = next
  scheduleSave()
  return true
}

export function emptyTrash() {
  const next = notes.value.filter((n) => !n.deletedAt)
  if (next.length === notes.value.length) return 0
  const removed = notes.value.length - next.length
  notes.value = next
  scheduleSave()
  return removed
}

/** 待办排序：置顶 → 普通；已完成沉底（均在同一 tab 内） */
export function sortTodos(todos, { archived = false } = {}) {
  return (todos || [])
    .filter((t) => !!t.archived === archived)
    .slice()
    .sort((a, b) => {
      if (archived) return (b.archivedAt || 0) - (a.archivedAt || 0)
      if (a.done !== b.done) return a.done ? 1 : -1
      if (!a.done && a.pinned !== b.pinned) return a.pinned ? -1 : 1
      return a.order - b.order
    })
}

export function addTodo(noteId, text = '') {
  if (isNoteArchived(noteId)) return null
  const idx = findNoteIndex(noteId)
  if (idx < 0) return null
  const note = notes.value[idx]
  const trimmed = String(text ?? '').trim()
  const now = Date.now()
  const todo = normalizeTodo({
    id: genId('t'),
    text: trimmed,
    done: false,
    pinned: false,
    createdAt: now,
    order: maxTodoOrder(note.todos) + ORDER_STEP,
  })
  const todos = [...note.todos, todo]
  replaceNoteAt(idx, { ...note, todos })
  return todo
}

export function updateTodo(noteId, todoId, patch) {
  if (isNoteArchived(noteId)) return null
  const idx = findNoteIndex(noteId)
  if (idx < 0) return null
  const note = notes.value[idx]
  const tIdx = note.todos.findIndex((t) => t.id === todoId)
  if (tIdx < 0) return null
  const current = note.todos[tIdx]
  const next = { ...current, ...patch }
  next.createdAt = current.createdAt
  if (patch.done === true && !current.done) {
    next.doneAt = Date.now()
  } else {
    next.doneAt = current.doneAt
  }

  const merged = normalizeTodo(next, tIdx)
  if (merged.done || merged.archived) merged.pinned = false
  const todos = note.todos.slice()
  todos[tIdx] = merged
  replaceNoteAt(idx, { ...note, todos })
  return merged
}

export function toggleTodoDone(noteId, todoId) {
  const note = notes.value.find((n) => n.id === noteId)
  const todo = note?.todos?.find((t) => t.id === todoId)
  if (!todo) return null
  return updateTodo(noteId, todoId, { done: !todo.done })
}

export function toggleTodoPin(noteId, todoId) {
  const note = notes.value.find((n) => n.id === noteId)
  const todo = note?.todos?.find((t) => t.id === todoId)
  if (!todo || todo.done || todo.archived) return null
  return updateTodo(noteId, todoId, { pinned: !todo.pinned })
}

export function archiveTodo(noteId, todoId) {
  const note = notes.value.find((n) => n.id === noteId)
  const todo = note?.todos?.find((t) => t.id === todoId)
  if (!todo || todo.archived) return null
  return updateTodo(noteId, todoId, { archived: true, archivedAt: Date.now(), pinned: false })
}

export function unarchiveTodo(noteId, todoId) {
  const note = notes.value.find((n) => n.id === noteId)
  const todo = note?.todos?.find((t) => t.id === todoId)
  if (!todo || !todo.archived) return null
  return updateTodo(noteId, todoId, { archived: false, archivedAt: 0 })
}

export function removeTodo(noteId, todoId) {
  if (isNoteArchived(noteId)) return false
  const idx = findNoteIndex(noteId)
  if (idx < 0) return false
  const note = notes.value[idx]
  const todos = note.todos.filter((t) => t.id !== todoId)
  if (todos.length === note.todos.length) return false
  replaceNoteAt(idx, { ...note, todos })
  return true
}

export function reorderTodo(noteId, dragId, targetId, before = true) {
  if (isNoteArchived(noteId)) return false
  const idx = findNoteIndex(noteId)
  if (idx < 0 || !dragId || !targetId || dragId === targetId) return false
  const note = notes.value[idx]
  const list = sortTodos(note.todos, { archived: false }).filter((t) => !t.done)
  const dragIdx = list.findIndex((t) => t.id === dragId)
  const targetIdx = list.findIndex((t) => t.id === targetId)
  if (dragIdx < 0 || targetIdx < 0) return false

  const insertAt = before ? targetIdx : targetIdx + 1
  const ordered = list.slice()
  const [drag] = ordered.splice(dragIdx, 1)
  const adjusted = dragIdx < insertAt ? insertAt - 1 : insertAt
  ordered.splice(adjusted, 0, drag)

  const orderMap = new Map(ordered.map((t, i) => [t.id, (i + 1) * ORDER_STEP]))
  const todos = note.todos.map((t) =>
    orderMap.has(t.id) ? { ...t, order: orderMap.get(t.id) } : t
  )
  replaceNoteAt(idx, { ...note, todos })
  return true
}

// ---- 进度日志 ----

/** 进度日志：新 → 旧 */
export function sortLogs(log) {
  return (log || []).slice().sort((a, b) => (b.at || 0) - (a.at || 0))
}

export function latestLog(note) {
  return sortLogs(note?.log)[0] || null
}

export function addLog(noteId, text) {
  if (isNoteArchived(noteId)) return null
  const idx = findNoteIndex(noteId)
  if (idx < 0) return null
  const trimmed = String(text ?? '').trim()
  if (!trimmed) return null
  const entry = normalizeLog({ id: genId('l'), at: Date.now(), text: trimmed })
  const note = notes.value[idx]
  replaceNoteAt(idx, { ...note, log: [...(note.log || []), entry] })
  return entry
}

export function removeLog(noteId, logId) {
  if (isNoteArchived(noteId)) return false
  const idx = findNoteIndex(noteId)
  if (idx < 0) return false
  const note = notes.value[idx]
  const log = (note.log || []).filter((e) => e.id !== logId)
  if (log.length === (note.log || []).length) return false
  replaceNoteAt(idx, { ...note, log })
  return true
}

/** 便签 ↔ 项目切换；转为项目时默认状态为进行中。 */
export function setNoteKind(id, kind) {
  const n = notes.value.find((x) => x.id === id)
  if (!n || n.kind === kind) return n || null
  const patch = { kind }
  if (kind === NOTE_KIND.PROJECT && !n.status) patch.status = 'active'
  return updateNote(id, patch)
}

export function todoProgress(note) {
  const active = (note?.todos || []).filter((t) => !t.archived)
  const total = active.length
  const done = active.filter((t) => t.done).length
  const archived = (note?.todos || []).filter((t) => t.archived).length
  return { done, total, archived }
}

function pad2(n) {
  return n < 10 ? `0${n}` : `${n}`
}

/** 未完成显示创建时间，已完成显示完成时间 */
export function formatTodoDisplayTime(todo) {
  const ts = todo?.done ? (todo.doneAt || todo.createdAt) : todo?.createdAt
  if (!Number.isFinite(ts) || ts <= 0) return ''
  const d = new Date(ts)
  const now = new Date()
  const sameYear = d.getFullYear() === now.getFullYear()
  const date = sameYear
    ? `${pad2(d.getMonth() + 1)}/${pad2(d.getDate())}`
    : `${d.getFullYear()}/${pad2(d.getMonth() + 1)}/${pad2(d.getDate())}`
  return `${date} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`
}

/**
 * 将 dragId 放置到 targetId 之前（before=true）或之后（before=false），
 * 采用稀疏 order 的中点插入；若两侧紧邻则做局部重排避让。
 * list 为参与排序的当前列表（置顶区或普通区）。
 */
function reorderInList(dragId, targetId, before, list) {
  if (!dragId || !targetId || dragId === targetId) return false
  const dragIdx = list.findIndex((n) => n.id === dragId)
  const targetIdx = list.findIndex((n) => n.id === targetId)
  if (dragIdx < 0 || targetIdx < 0) return false

  const insertAt = before ? targetIdx : targetIdx + 1
  const adjacentLeft = insertAt - 1 === dragIdx ? insertAt - 2 : insertAt - 1
  const adjacentRight = insertAt === dragIdx ? insertAt + 1 : insertAt
  const prev = list[adjacentLeft]
  const next = list[adjacentRight]
  let newOrder
  if (!prev) {
    newOrder = (next?.order ?? ORDER_STEP) - ORDER_STEP
  } else if (!next) {
    newOrder = prev.order + ORDER_STEP
  } else {
    const gap = next.order - prev.order
    if (gap > 1) {
      newOrder = prev.order + Math.floor(gap / 2)
    } else {
      const all = list.slice()
      const drag = all.splice(dragIdx, 1)[0]
      const adjustedInsert = dragIdx < insertAt ? insertAt - 1 : insertAt
      all.splice(adjustedInsert, 0, drag)
      const newOrders = new Map(all.map((n, i) => [n.id, (i + 1) * ORDER_STEP]))
      notes.value = notes.value.map((n) =>
        newOrders.has(n.id) ? { ...n, order: newOrders.get(n.id) } : n
      )
      scheduleSave()
      return true
    }
  }
  setOrder(dragId, newOrder)
  return true
}

/** 仅更新排序字段，不修改其它便签属性。 */
function setOrder(id, order) {
  const idx = findNoteIndex(id)
  if (idx < 0 || notes.value[idx].order === order) return false
  const next = notes.value.slice()
  next[idx] = { ...notes.value[idx], order }
  notes.value = next
  scheduleSave()
  return true
}

/** 普通便签排序（非置顶区）。 */
export function reorderNote(dragId, targetId, before = true) {
  return reorderInList(dragId, targetId, before, normalList.value)
}

/** 置顶便签排序（置顶区内部）。 */
export function reorderPinnedNote(dragId, targetId, before = true) {
  return reorderInList(dragId, targetId, before, pinnedList.value)
}

function matchesView(n) {
  if (filter.view === NOTE_VIEW.TRASH) return !!n.deletedAt
  if (filter.view === NOTE_VIEW.PROJECTS) return !n.deletedAt && n.kind === NOTE_KIND.PROJECT
  return !n.deletedAt
}

const showPinnedSection = () => filter.view !== NOTE_VIEW.TRASH

const visibleList = computed(() => notes.value.filter(matchesView))

export const pinnedList = computed(() =>
  visibleList.value
    .filter((n) => n.pinned && showPinnedSection())
    .slice()
    .sort((a, b) => a.order - b.order)
)

export const normalList = computed(() =>
  visibleList.value
    .filter((n) => !(n.pinned && showPinnedSection()))
    .slice()
    .sort((a, b) => a.order - b.order)
)

export const counts = computed(() => {
  let active = 0
  let trash = 0
  let projects = 0
  for (const n of notes.value) {
    if (n.deletedAt) trash++
    else {
      active++
      if (n.kind === NOTE_KIND.PROJECT) projects++
    }
  }
  return { active, trash, projects, total: notes.value.length }
})
