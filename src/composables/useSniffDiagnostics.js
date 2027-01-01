import { onScopeDispose, ref, shallowRef } from 'vue'
import { GetCaptureDiagnosticPage } from '@/desktop/api'
import { sameSniffSession, sniffDiagnosticRecord } from '@/utils/sniffTraffic'

// A user-initiated snapshot, independent of Sniff's live list, pause state,
// host filter, revision cursor and asynchronous history synchronization.
export function useSniffDiagnostics() {
  const records = shallowRef([])
  const busy = ref(false), hasMore = ref(false), notice = ref('')
  let generation = 0, cursor = 0

  function clear() {
    generation++
    records.value = []
    cursor = 0
    busy.value = hasMore.value = false
    notice.value = ''
  }

  async function load({ earlier = false, target = null } = {}) {
    if (earlier && (!hasMore.value || busy.value)) return
    const token = ++generation
    const before = earlier ? cursor : 0
    busy.value = true
    notice.value = ''
    try {
      const page = await GetCaptureDiagnosticPage(before, 500, target?.id || '')
      if (token !== generation) return
      if (!Array.isArray(page?.items) || (page.hasMore && (!Number.isSafeInteger(page.nextBefore)
        || page.nextBefore <= 0 || (before && page.nextBefore >= before)))) {
        throw new Error('无法继续读取抓包摘要')
      }
      const rows = earlier ? new Map(records.value.map(row => [row.id, row])) : new Map()
      for (const row of page.items) rows.set(row.id, sniffDiagnosticRecord(row))
      records.value = [...rows.values()]
      hasMore.value = !!page.hasMore
      cursor = page.nextBefore
      if (target && !sameSniffSession(target, rows.get(target.id))) {
        notice.value = '原会话已被清理或替换，当前显示最新的抓包摘要。'
        return
      }
      return target?.id
    } catch {
      if (token === generation) notice.value = '读取抓包摘要失败，请刷新重试。'
    } finally {
      if (token === generation) busy.value = false
    }
  }

  onScopeDispose(clear)
  return { records, busy, hasMore, notice, clear, load }
}
