import { ref, shallowRef } from 'vue'
import { activityRow } from '@/utils/diagnostics'
import { SelectExportFile, WriteExportFile } from '@/desktop/api'
import { toastError, toastSuccess } from '@/utils/notification'

// Listen before the diagnostics page opens so the first Client session is visible.
export const events = shallowRef([])
export const paused = ref(false)
export const eventLimit = ref(2000)
export const evicted = ref(0)
let sequence = 0

function append(e) {
  if (paused.value) return
  const row = activityRow(e.detail, ++sequence)
  if (!row) return
  const next = [row, ...events.value]
  if (next.length > eventLimit.value) {
    evicted.value += next.length - eventLimit.value
    next.length = eventLimit.value
  }
  events.value = next
}

export function startActivityLog() {
  window.addEventListener('mercury:client-activity', append)
  return () => window.removeEventListener('mercury:client-activity', append)
}

export function clearActivityLog() {
  events.value = []
  evicted.value = 0
}

export function setEventLimit(n) {
  if (![500, 2000, 10000].includes(n)) return
  eventLimit.value = n
  if (events.value.length > n) {
    evicted.value += events.value.length - n
    events.value = events.value.slice(0,n)
  }
}

export async function saveReport(filename, data) {
  try {
    const text = JSON.stringify(data)
    const path = await SelectExportFile(filename)
    if (!path) return false
    await WriteExportFile(path, text)
    toastSuccess('摘要已导出')
    return true
  } catch (e) {
    toastError(String(e))
    return false
  }
}
