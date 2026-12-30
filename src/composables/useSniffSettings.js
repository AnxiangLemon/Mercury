import { ref } from 'vue'
import { Events } from '@/desktop/runtime'
import * as GoApp from '@/desktop/api'
import { toastError, toastSuccess } from '@/utils/notification'

/** 抓包设置弹窗：任意模块都可以带着页签或新规则打开 */
export const sniffSettingsDialog = ref({ open: false, tab: 'rules', rule: null })
/** 停在断点上的请求/响应，由后端推送 */
export const pausedFlows = ref([])
export const breakpointDialogOpen = ref(false)

export function openSniffSettings(tab = 'rules', rule = null) {
  sniffSettingsDialog.value = { open: true, tab, rule }
}

export function createRule(patch = {}) {
  return {
    id: crypto.randomUUID(), name: '', enabled: true, method: '', match: '', regex: false, action: 'rewrite',
    edits: [], target: '', file: '', body: '', status: 200, contentType: '', onRequest: true, onResponse: false,
    ...patch,
  }
}

export async function bypassSslHost(host) {
  try {
    await GoApp.BypassSniffHost(host)
    toastSuccess(`已放行 ${host}，新连接不再解密`)
  } catch (e) {
    toastError(e?.message || String(e))
  }
}

function applyPaused(list) {
  const known = new Set(pausedFlows.value.map((flow) => flow.id))
  pausedFlows.value = list || []
  if (!pausedFlows.value.length) breakpointDialogOpen.value = false
  else if (pausedFlows.value.some((flow) => !known.has(flow.id))) breakpointDialogOpen.value = true
}

let bound = false
export async function initBreakpoints() {
  if (bound) return
  bound = true
  Events.On('sniff-breakpoints', ({ data }) => applyPaused(data))
  applyPaused(await GoApp.ListBreakpoints())
}
