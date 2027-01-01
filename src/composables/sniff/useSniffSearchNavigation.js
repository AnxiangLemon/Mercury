import { computed, nextTick, onScopeDispose, ref, shallowRef, watch } from 'vue'
import { historyHost, loadedSniffRange, loadSniffSessionsFromBackend, snapshotGeneration } from '../useSniffSessions'
import { sameSniffSession, sniffSessionKey } from '@/utils/sniffTraffic'
import { searchRange } from '@/utils/sniffSearch'
import { wsFrameId } from '@/utils/sniff'

const panes = {
  url: ['req', 'overview'],
  reqHeader: ['req', 'raw'],
  respHeader: ['res', 'raw'],
  reqBody: ['req', 'body'],
  respBody: ['res', 'body'],
  ws: ['messages'],
}
const loading = { message: '正在定位…' }
const replaced = { message: '原会话已被清理或替换，请重新搜索' }
const unavailable = { message: '详情与搜索片段不一致，内容可能已变更、截断或使用旧编码' }

export function useSniffSearchNavigation(proxy, { activeFilter, searchText, mainRef, historyControls }) {
  const target = shallowRef(null)
  const selectedId = computed(() => proxy.selected.value?.id)
  const pending = ref(false)
  const error = ref('')
  let previous
  let generation = 0
  let pendingDetailKey = null

  // onRowClick 先展示摘要。取消定位会丢弃在途详情，此时不能留下只有摘要的空面板。
  function cancelPendingDetail() {
    if (pendingDetailKey && proxy.detailLoading.value && sameSniffSession(pendingDetailKey, proxy.selected.value)) {
      proxy.closeDetail()
    }
    pendingDetailKey = null
  }

  function setHttpPane({ side, tab }) {
    if (!tab) return
    proxy.sideTab.value = side
    const request = side === 'req'
    const subTab = request ? proxy.reqTab : proxy.resTab
    subTab.value = tab
  }

  function frameIndex(frames, hit) {
    // 帧号 0 在 SearchMatch 序列化时会省略，不能用数组下标代替保留帧号。
    return frames.findIndex((frame, i) => wsFrameId(frame, i) === (hit.match.index ?? 0))
  }

  function selectFrame(hit, frames) {
    const i = frameIndex(frames, hit)
    if (i < 0) {
      proxy.selectedWsIndex.value = -1
      return
    }
    proxy.selectWsFrame(i)
    if (hit.mode === 'hex' || frames[i].type === 2) proxy.wsViewMode.value = 'hex'
    nextTick(() => {
      if (target.value === hit && proxy.selectedWsIndex.value === i) {
        mainRef.value?.querySelector('.ws-msg-row.active')?.scrollIntoView({ block: 'center' })
      }
    })
  }

  // 重试才读到原命中时补定位。稳定帧号仍有效的手动选区由消息列表维护。
  watch(() => target.value?.side === 'messages' && !pending.value ? proxy.wsMessages.value : null, (frames, old) => {
    const hit = target.value
    if (!frames || !old || selectedId.value !== hit.id || proxy.selectedWsFrame.value) return
    if ((frameIndex(frames, hit) < 0) !== (frameIndex(old, hit) < 0)) selectFrame(hit, frames)
  })

  async function openSearchMatch(result) {
    cancelPendingDetail()
    generation++
    const [side, tab] = panes[result.match.scope] || []
    const hit = { ...result, side, tab }
    const current = () => target.value === hit
    previous ??= {
      filter: activeFilter.value, text: searchText.value,
      host: historyHost.value, draft: historyControls?.value?.host, follow: proxy.followTail.value,
      range: historyHost.value ? loadedSniffRange() : null,
    }
    target.value = hit
    pending.value = true
    error.value = ''
    activeFilter.value = 'all'
    searchText.value = ''
    try {
      await nextTick()
      if (!current()) return
      const row = await proxy.revealSession(hit.id, current)
      if (!current()) return
      if (!sameSniffSession(hit, row)) {
        error.value = replaced.message
        return
      }
      // 在加载详情前确定子页，避免定位正文时顺带读取整份原始报文。
      setHttpPane(hit)
      proxy.autoSelectWsTail.value = side !== 'messages'
      pendingDetailKey = sniffSessionKey(row)
      const opened = await proxy.onRowClick(row, { key: pendingDetailKey, current })
      if (!current()) return
      pendingDetailKey = null
      if (opened === false) {
        error.value = replaced.message
        return
      }
      if (selectedId.value !== hit.id) return
      if (side === 'messages') {
        proxy.sideTab.value = 'messages'
        selectFrame(hit, proxy.wsMessages.value)
        return
      }
      setHttpPane(hit)
      if (tab !== 'body') return
      const request = side === 'req'
      const viewMode = request ? proxy.reqViewMode : proxy.resViewMode
      // onRowClick 已根据详情和旧快照的正文类型决定默认视图。
      if (hit.mode === 'hex') viewMode.value = 'hex'
      if (viewMode.value === 'hex') return
      const preview = request ? proxy.reqBodyPreview : proxy.resBodyPreview
      const source = request ? proxy.reqBodySource : proxy.resBodySource
      if (preview.value && !searchRange(source.value, hit.match, hit.mode)) await proxy.loadFullBody(side)
    } catch {
      if (current()) error.value = '读取搜索命中失败，请重试'
    } finally {
      if (current()) pending.value = false
    }
  }

  /** @type {import('vue').ComputedRef<{message?: string, range?: {start: number, end: number}}>} */
  const searchPosition = computed(() => {
    const hit = target.value
    if (!hit) return {}
    if (error.value) return { message: error.value }
    if (pending.value) return loading
    if (!selectedId.value) return { message: '当前会话已关闭或被清理' }
    const { side, tab, match, mode } = hit
    if (selectedId.value !== hit.id || side !== proxy.sideTab.value) return {}
    if (!sameSniffSession(hit, proxy.selected.value)) return replaced
    const request = side === 'req'
    if (tab && (request ? proxy.reqTab : proxy.resTab).value !== tab) return {}
    let range
    if (tab === 'overview') {
      const selected = proxy.selected.value
      range = searchRange(selected.url, match, mode)
      if (range) {
        const prefix = String(selected.method).length + 1
        return { range: { start: prefix + range.start, end: prefix + range.end } }
      }
    } else if (tab === 'raw') {
      if ((request ? proxy.reqRawLoading : proxy.resRawLoading).value) return loading
      range = searchRange((request ? proxy.reqPaneContent : proxy.resPaneContent).value, match, mode)
    } else if (tab === 'body') {
      const view = (request ? proxy.reqViewMode : proxy.resViewMode).value
      if (view === 'hex') {
        if ((request ? proxy.reqHexLoading : proxy.resHexLoading).value) return loading
        range = searchRange((request ? proxy.reqHexFlow : proxy.resHexFlow).value?.hex, match, mode, view)
      } else {
        if ((request ? proxy.reqBodyLoading : proxy.resBodyLoading).value) return loading
        range = searchRange((request ? proxy.reqBodySource : proxy.resBodySource).value, match, mode)
      }
    } else if (side === 'messages') {
      const i = frameIndex(proxy.wsMessages.value, hit)
      if (i < 0) return { message: proxy.wsReadFailed.value ? '消息读取失败，请重试' : '该消息已被淘汰或未保留' }
      if (i !== proxy.selectedWsIndex.value) return {}
      if (proxy.wsHexLoading.value) return loading
      const view = proxy.wsViewMode.value
      range = searchRange((view === 'hex' ? proxy.selectedWsHexDisplay : proxy.selectedWsText).value, match, mode, view)
    }
    return range ? { range } : unavailable
  })

  function dismissSearch() {
    cancelPendingDetail()
    generation++
    proxy.autoSelectWsTail.value = true
    target.value = null
    previous = null
    pending.value = false
  }

  async function returnToSearch() {
    const saved = previous
    if (!saved) return
    const returning = ++generation
    const current = () => returning === generation
    if (historyHost.value !== saved.host) {
      const restore = loadSniffSessionsFromBackend({ host: saved.host, ...saved.range, current })
      const snapshot = snapshotGeneration()
      const restored = await restore
      if (!current() || snapshot !== snapshotGeneration()) return false
      // 读取失败只会发出提示。保留原定位和返回入口，避免界面显示尚未生效的筛选。
      if (!restored) {
        if (historyControls?.value) historyControls.value.host = historyHost.value
        error.value = '恢复原域名筛选失败，请再次点击“返回搜索结果”重试'
        return false
      }
    }
    if (sameSniffSession(target.value, proxy.selected.value)) proxy.closeDetail()
    dismissSearch()
    activeFilter.value = saved.filter
    searchText.value = saved.text
    proxy.followTail.value = saved.follow
    if (historyControls?.value && saved.draft != null) historyControls.value.host = saved.draft
    return true
  }

  onScopeDispose(dismissSearch)
  return { searchTarget: target, searchPosition, openSearchMatch, returnToSearch, dismissSearch }
}
