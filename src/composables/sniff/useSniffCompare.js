import { onScopeDispose, ref, shallowRef, watch } from 'vue'
import { GetCaptureDetail } from '@/desktop/api'
import { toastWarning } from '@/utils/notification'
import { compareSniffDetails } from '@/utils/sniffTraffic'
import { historyDelta, historyHost, historyPageRevision, loadedSniffSession, sniffSessions } from '../useSniffSessions'

function matches(key, row) {
  return row?.id === key.id && (!key.seq || row.seq === key.seq) && (!key.timestamp || row.timestamp === key.timestamp)
}

/** 对比只保存身份和脱敏结果，独立于普通选中、列表索引和会话标记。 */
export function useSniffCompare() {
  const compareMode = ref(false)
  const baseline = shallowRef(null)
  const compareTarget = shallowRef(null)
  const comparison = shallowRef(null)
  let generation = 0

  function closeComparison() {
    generation++
    comparison.value = null
    compareTarget.value = null
  }

  function resetBaseline() {
    closeComparison()
    baseline.value = null
  }

  function toggleComparison() {
    resetBaseline()
    compareMode.value = !compareMode.value
  }

  function swapBaseline() {
    if (!comparison.value) return
    const previous = baseline.value
    baseline.value = compareTarget.value
    compareTarget.value = previous
  }

  async function pickComparison(row, number) {
    if (!compareMode.value || !row?.id || compareTarget.value) return
    const key = { id: row.id, seq: row.seq, timestamp: row.timestamp, number }
    const first = baseline.value
    if (!first) { baseline.value = key; return }
    if (first.id === row.id) { resetBaseline(); return }
    compareTarget.value = key
    const current = ++generation
    // 仅读取现有的有界详情预览，排除 WS 帧，不请求正文分块。
    const results = await Promise.allSettled([first, key].map(async item => {
      const detail = await GetCaptureDetail(item.id, false)
      return matches(item, detail) ? detail : null
    }))
    if (generation !== current) return
    const [a, b] = results.map(result => result.status === 'fulfilled' ? result.value : null)
    if (!a || !b) {
      if (!a) resetBaseline()
      else closeComparison()
      toastWarning(!a ? '基准会话已失效或读取失败，请重新选择' : '对照会话已失效或读取失败，请重新选择')
      return
    }
    comparison.value = compareSniffDetails(a, b)
  }

  function invalidate(test) {
    if (baseline.value && test(baseline.value)) resetBaseline()
    else if (compareTarget.value && test(compareTarget.value)) closeComparison()
  }

  // 翻页或按域名筛选不一定加载到基准，仍可跨页对比，读取时再校验身份。
  watch(historyPageRevision, () => {
    if (!historyHost.value && !sniffSessions.value.length) resetBaseline()
    else invalidate(key => {
      const row = loadedSniffSession(key.id)
      return row && !matches(key, row)
    })
  }, { flush: 'sync' })
  watch(historyDelta, change => {
    if (!baseline.value || !change) return
    invalidate(key => change.ids.has(key.id) && (change.removed || !matches(key, loadedSniffSession(key.id))))
  }, { flush: 'sync' })
  onScopeDispose(resetBaseline)

  return { compareMode, baseline, compareTarget, comparison, pickComparison, swapBaseline, closeComparison, resetBaseline, toggleComparison }
}
