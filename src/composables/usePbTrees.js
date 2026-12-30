import { serialWriter } from '@/utils/durableFlush'
import { computed, reactive } from 'vue'
import * as Native from '../desktop/api.js'
import { DATA_TABS } from '@/components/Data/dataTabs'
import { setPbSource } from '@/composables/pbSource'
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

/**
 * @typedef {{
 *   id: string,
 *   label: string,
 *   sourceTabKey: string,
 *   sourceTabLabel: string,
 *   updatedAt: number,
 *   nodes: any[],
 *   text: string,
 *   hex: string,
 * }} PbSlot
 */

const state = reactive({
  /** @type {Record<string, PbSlot>} */
  slots: Object.create(null),
  activeId: '',
  ready: false,
  loadError: '',
})

/** 原始 Hex 随缓存保存，供重新编辑；过大则不保存 */
const MAX_SLOT_HEX = 2 << 20

let saveTimer = null
let revision = 0
let savedRevision = 0
const saveSnapshot = serialWriter(Native.SavePbTrees)
let labelCache = null

function defaultLabel(id) {
  return DATA_TABS.find((t) => t.key === id)?.label ?? id
}

async function resolveLabel(id, fallback) {
  if (fallback) return fallback
  try {
    if (!labelCache) {
      labelCache = (await Native.GetDataTabLabels()) || {}
    }
    return labelCache[id] || defaultLabel(id)
  } catch {
    return defaultLabel(id)
  }
}

function scheduleSave() {
  revision++
  patchPrefSection('layout', { lastPbTabKey: state.activeId || '' })
  clearTimeout(saveTimer)
  saveTimer = setTimeout(() => {
    persist().catch((err) => console.error('保存 PB 缓存失败:', err))
  }, 400)
}

async function persist() {
  if (!state.ready || savedRevision === revision) return
  const writing = revision
  const payload = {
    version: 1,
    activeId: state.activeId,
    slots: Object.values(state.slots),
  }
  await saveSnapshot(JSON.stringify(payload))
  savedRevision = writing
}

/** 退出前冲刷 PB 缓存 */
export async function flushPbTrees() {
  clearTimeout(saveTimer)
  saveTimer = null
  if (!state.ready) return
  await persist()
}

// Validate an entire slot before exposing it. A partial load must never turn
// into a valid, but incomplete, snapshot when the user closes the window.
function validateNodes(nodes) {
  if (!Array.isArray(nodes) || !nodes.length) throw Error('缺少节点')
  const ids = new Set()
  const stack = [nodes]
  while (stack.length) {
    for (const node of stack.pop()) {
      if (!node?.id || typeof node.label !== 'string' || ids.has(node.id)) {
        throw Error('节点标识缺失、重复或标签格式无效')
      }
      ids.add(node.id)
      if (node.children == null) continue
      if (!Array.isArray(node.children)) throw Error('子节点必须为数组')
      if (node.children.length) stack.push(node.children)
    }
  }
}

let initPromise = null
export function initPbTrees() {
  if (state.ready) return Promise.resolve()
  if (initPromise) return initPromise
  initPromise = (async () => {
    const raw = await Native.LoadPbTrees()
    if (raw) {
      const data = JSON.parse(raw)
      if (!Array.isArray(data?.slots)) throw new Error('缓存槽位格式无效')
      /** @type {Record<string, PbSlot>} */
      const map = Object.create(null)
      for (const slot of data.slots) {
        if (!slot?.id || Object.hasOwn(map, slot.id)) throw Error('槽位标识缺失或重复')
        validateNodes(slot.nodes)
        map[slot.id] = {
          ...slot,
          id: String(slot.id),
          label: slot.label || defaultLabel(slot.id),
          sourceTabKey: slot.sourceTabKey || slot.id,
          sourceTabLabel: slot.sourceTabLabel || slot.label || defaultLabel(slot.id),
          updatedAt: slot.updatedAt || 0,
          nodes: slot.nodes,
          text: slot.text || '',
          hex: slot.hex || '',
        }
      }
      state.slots = map
      const prefKey = getPrefSection('layout')?.lastPbTabKey
      const active =
        (data.activeId && map[data.activeId] && data.activeId) ||
        (prefKey && map[prefKey] && prefKey) ||
        Object.keys(map)[0] ||
        ''
      state.activeId = String(active)
      const cur = map[active]
      if (cur) setPbSource(cur.sourceTabKey, cur.sourceTabLabel)
    }
    state.loadError = ''
    state.ready = true
  })().catch(error => {
    state.loadError = '读取 PB 缓存失败，已保留原文件。' + (error?.message || String(error))
    throw error
  }).finally(() => { initPromise = null })
  return initPromise
}

/**
 * UnPB 成功后写入/更新对应 Data Tab 的槽位
 * @param {{ nodes: any[], text?: string, hex?: string, source?: { tabKey: string, tabLabel: string } }} payload
 */
export async function upsertPbTree(payload) {
  await initPbTrees()
  const nodes = payload?.nodes ?? []
  if (!nodes.length) return null

  const tabKey = String(payload?.source?.tabKey || state.activeId || '1')
  const tabLabel = await resolveLabel(tabKey, payload?.source?.tabLabel)
  const text = String(payload?.text || formatNodesPlain(nodes))
  const source = String(payload?.hex || '').replace(/\s+/g, '')

  state.slots[tabKey] = {
    id: tabKey,
    label: tabLabel,
    sourceTabKey: tabKey,
    sourceTabLabel: tabLabel,
    updatedAt: Date.now(),
    nodes,
    text,
    hex: source.length <= MAX_SLOT_HEX ? source : '',
  }
  state.activeId = tabKey
  setPbSource(tabKey, tabLabel)
  scheduleSave()
  return state.slots[tabKey]
}

function selectPbSlot(id) {
  const slot = state.slots[id]
  if (!slot || state.activeId === id) return
  state.activeId = id
  setPbSource(slot.sourceTabKey, slot.sourceTabLabel)
  scheduleSave()
}

function removePbSlot(id) {
  if (!state.slots[id]) return
  delete state.slots[id]
  if (state.activeId === id) {
    const keys = Object.keys(state.slots)
    state.activeId = keys[0] || ''
    const cur = state.slots[state.activeId]
    if (cur) setPbSource(cur.sourceTabKey, cur.sourceTabLabel)
    else setPbSource('', '')
  }
  scheduleSave()
}

function getActivePbSlot() {
  return state.slots[state.activeId] || null
}

/** 将树格式化为纯文本（Diff / 兜底） */
export function formatNodesPlain(nodes, indent = 0) {
  if (!Array.isArray(nodes) || !nodes.length) return ''
  const lines = []
  const pad = '  '.repeat(indent)
  for (const node of nodes) {
    lines.push(`${pad}${node?.label ?? ''}`)
    if (Array.isArray(node?.children) && node.children.length) {
      const child = formatNodesPlain(node.children, indent + 1)
      if (child) lines.push(child)
    }
  }
  return lines.join('\n')
}

export function usePbTrees() {
  const slotList = computed(() =>
    Object.values(state.slots).sort((a, b) => {
      const na = Number(a.id)
      const nb = Number(b.id)
      if (Number.isFinite(na) && Number.isFinite(nb)) return na - nb
      return String(a.id).localeCompare(String(b.id))
    })
  )

  const activeNodes = computed(() => state.slots[state.activeId]?.nodes ?? [])
  const activeText = computed(() => state.slots[state.activeId]?.text || formatNodesPlain(activeNodes.value))
  const activeId = computed(() => state.activeId)
  const ready = computed(() => state.ready)

  return {
    state,
    slotList,
    activeNodes,
    activeText,
    activeId,
    ready,
    initPbTrees,
    upsertPbTree,
    selectPbSlot,
    removePbSlot,
    getActivePbSlot,
    formatNodesPlain,
  }
}
