import { computed, nextTick, onScopeDispose, ref, shallowRef, watch } from 'vue'
import { historyHost, historyLoading, loadSniffSessionsFromBackend } from '../useSniffSessions'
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
const unavailable = { message: '详情与搜索片段不一致，内容可能已变更、截断或使用旧编码' }

export function useSniffSearchNavigation(proxy, { activeFilter, searchText, mainRef, historyControls }) {
  const target = shallowRef(null)
  const selectedId = computed(() => proxy.selected.value?.id)
  const pending = ref(false)
  const error = ref('')
  let previous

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

  // 读取失败后重试、滚动淘汰旧帧时，只处理目标帧刚出现或刚消失的情况。
  watch(() => target.value?.side === 'messages' && !pending.value ? proxy.wsMessages.value : null, (frames, old) => {
    const hit = target.value
    if (!frames || !old || selectedId.value !== hit.id) return
    if ((frameIndex(frames, hit) < 0) !== (frameIndex(old, hit) < 0)) selectFrame(hit, frames)
  })

  async function openSearchMatch(result) {
    const [side, tab] = panes[result.match.scope] || []
    const hit = { ...result, side, tab }
    const current = () => target.value === hit
    previous ??= {
      filter: activeFilter.value, text: searchText.value,
      host: historyHost.value, draft: historyControls?.value?.host, follow: proxy.followTail.value,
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
      if (row?.id !== hit.id || (hit.seq && row.seq && row.seq !== hit.seq)) {
        error.value = '会话已被清理或无法读取，请重新搜索'
        return
      }
      // 在加载详情前确定子页，避免定位正文时顺带读取整份原始报文。
      setHttpPane(hit)
      await proxy.onRowClick(row)
      if (!current() || selectedId.value !== hit.id) return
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
    target.value = null
    previous = null
    pending.value = false
  }

  async function returnToSearch() {
    const saved = previous
    if (!saved) return
    const restoreHost = historyHost.value !== saved.host || (pending.value && saved.host && historyLoading.value)
    if (target.value?.id === selectedId.value) proxy.closeDetail()
    dismissSearch()
    activeFilter.value = saved.filter
    searchText.value = saved.text
    proxy.followTail.value = saved.follow
    if (restoreHost) await loadSniffSessionsFromBackend({ host: saved.host })
    if (!target.value && historyControls?.value && saved.draft != null) historyControls.value.host = saved.draft
    return !target.value
  }

  onScopeDispose(dismissSearch)
  return { searchTarget: target, searchPosition, openSearchMatch, returnToSearch, dismissSearch }
}
