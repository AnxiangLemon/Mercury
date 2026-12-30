import { serialWriter } from '@/utils/durableFlush'
import { computed, reactive } from 'vue'
import * as Native from '../desktop/api.js'
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

/**
 * @typedef {{
 *   id: string,
 *   label: string,
 *   text1: string,
 *   text2: string,
 *   updatedAt: number,
 * }} DiffSlot
 */

const MAX_SLOTS = 20

const state = reactive({
  /** @type {Record<string, DiffSlot>} */
  slots: {},
  activeId: '',
  ready: false,
})

let saveTimer = null
const saveSnapshot = serialWriter(Native.SaveDiffSessions)
let initPromise = null

function makeSlot(id, partial = {}) {
  return {
    id: String(id),
    label: partial.label || String(id),
    text1: partial.text1 || '',
    text2: partial.text2 || '',
    updatedAt: partial.updatedAt || Date.now(),
  }
}

function ensureDefaultSlot() {
  if (Object.keys(state.slots).length) return
  const slot = makeSlot('1')
  state.slots['1'] = slot
  state.activeId = '1'
}

function nextSlotId() {
  let max = 0
  for (const id of Object.keys(state.slots)) {
    const n = Number(id)
    if (Number.isFinite(n) && n > max) max = n
  }
  return String(max + 1)
}

function scheduleSave() {
  clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    persist().catch((err) => console.error('保存 Diff 缓存失败:', err))
  }, 400)
}

async function persist() {
  if (!state.ready) return
  const payload = {
    version: 1,
    activeId: state.activeId,
    slots: Object.values(state.slots),
  }
  await saveSnapshot(JSON.stringify(payload))
  patchPrefSection('layout', { lastDiffTabKey: state.activeId || '' })
}

/** 退出前冲刷 Diff 缓存 */
export async function flushDiffSessions() {
  clearTimeout(saveTimer)
  saveTimer = null
  if (!state.ready) return
  await persist()
}

export function initDiffSessions() {
  if (state.ready) return Promise.resolve()
  if (initPromise) return initPromise
  initPromise = (async () => {
    try {
      const raw = await Native.LoadDiffSessions()
      if (raw) {
        const data = JSON.parse(raw)
        if (!data || typeof data !== 'object' || !Array.isArray(data.slots)) {
          throw new Error('Diff 缓存格式无效，原文件已保留')
        }
        /** @type {Record<string, DiffSlot>} */
        const map = {}
        for (const slot of data.slots || []) {
          if (!slot?.id) continue
          const id = String(slot.id)
          map[id] = makeSlot(id, {
            label: slot.label || id,
            text1: slot.text1 || '',
            text2: slot.text2 || '',
            updatedAt: slot.updatedAt || 0,
          })
        }
        state.slots = map
        const prefKey = getPrefSection('layout')?.lastDiffTabKey
        const active =
          (data.activeId && map[data.activeId] && data.activeId) ||
          (prefKey && map[prefKey] && prefKey) ||
          Object.keys(map)[0] ||
          ''
        state.activeId = active
      }
      ensureDefaultSlot()
      state.ready = true
    } finally {
      // A failed read remains an error and can be retried; never save empty
      // fallback state over an existing cache that could not be loaded.
      initPromise = null
    }
  })()
  return initPromise
}

function selectDiffSlot(id) {
  const slot = state.slots[id]
  if (!slot) return
  state.activeId = id
  patchPrefSection('layout', { lastDiffTabKey: id })
}

/** 新建一组比较；达到上限时返回 null */
function addDiffSlot() {
  if (!state.ready) return null
  if (Object.keys(state.slots).length >= MAX_SLOTS) return null
  const id = nextSlotId()
  state.slots[id] = makeSlot(id)
  state.activeId = id
  scheduleSave()
  return state.slots[id]
}

/** Create a separate comparison without replacing either side of an existing one. */
export async function createDiffComparison(label, left, right) {
  await initDiffSessions()
  if (Object.keys(state.slots).length >= MAX_SLOTS) {
    throw new Error(`最多 ${MAX_SLOTS} 组比较，请先删除一组后重试`)
  }
  const id = nextSlotId()
  const slot = makeSlot(id, {
    label: String(label || '').trim() || '分析方案',
    text1: String(left ?? ''),
    text2: String(right ?? ''),
  })
  state.slots[id] = slot
  state.activeId = id
  scheduleSave()
  return state.slots[id]
}

function removeDiffSlot(id) {
  if (!state.slots[id]) return
  delete state.slots[id]
  if (!Object.keys(state.slots).length) {
    ensureDefaultSlot()
  } else if (state.activeId === id) {
    const keys = Object.keys(state.slots).sort((a, b) => {
      const na = Number(a)
      const nb = Number(b)
      if (Number.isFinite(na) && Number.isFinite(nb)) return na - nb
      return String(a).localeCompare(String(b))
    })
    state.activeId = keys[0] || ''
  }
  scheduleSave()
}

/** 重命名比较组标签 */
function renameDiffSlot(id, label) {
  const slot = state.slots[id]
  const name = String(label || '').trim()
  if (!slot || !name || name === slot.label) return false
  slot.label = name
  slot.updatedAt = Date.now()
  scheduleSave()
  return true
}

/** 标记当前槽位已修改并触发保存 */
function touchActiveSlot() {
  const slot = state.slots[state.activeId]
  if (!slot) return
  slot.updatedAt = Date.now()
  scheduleSave()
}

/**
 * 写入当前（或新建）槽位的一侧文本
 * @param {'left'|'right'} side
 * @param {string} text
 */
export function applyDiffSide(side, text) {
  ensureDefaultSlot()
  const slot = state.slots[state.activeId]
  if (!slot) return
  if (side === 'right') slot.text2 = String(text ?? '')
  else slot.text1 = String(text ?? '')
  slot.updatedAt = Date.now()
  scheduleSave()
}

function getActiveDiffSlot() {
  return state.slots[state.activeId] || null
}

export function useDiffSessions() {
  const slotList = computed(() =>
    Object.values(state.slots).sort((a, b) => {
      const na = Number(a.id)
      const nb = Number(b.id)
      if (Number.isFinite(na) && Number.isFinite(nb)) return na - nb
      return String(a.id).localeCompare(String(b.id))
    })
  )

  const activeId = computed(() => state.activeId)
  const activeSlot = computed(() => state.slots[state.activeId] || null)
  const ready = computed(() => state.ready)
  const canAdd = computed(() => state.ready && Object.keys(state.slots).length < MAX_SLOTS)

  return {
    state,
    slotList,
    activeId,
    activeSlot,
    ready,
    canAdd,
    initDiffSessions,
    selectDiffSlot,
    addDiffSlot,
    removeDiffSlot,
    renameDiffSlot,
    touchActiveSlot,
    applyDiffSide,
    getActiveDiffSlot,
  }
}
