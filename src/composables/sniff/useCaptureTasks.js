import { computed, onScopeDispose, ref, shallowRef } from 'vue'
import * as api from '@/desktop/api'
import { sniffDiagnosticRecord } from '@/utils/sniffTraffic'

export function newCaptureTask() {
  return { name: '', port: 8890, hostFilter: '', enableMitm: false }
}

function integer(value) {
  return /^\d+$/.test(String(value).trim()) ? Number(value) : NaN
}

function validationError(options, trusted) {
  const { name, port, hostFilter, enableMitm } = options
  if (!name || [...name].length > 60) return '请输入 1 至 60 个字符的任务名称。'
  if (!Number.isInteger(port) || port < 1 || port > 65535) return '监听端口须为 1 至 65535 之间的整数。'
  if (hostFilter) {
    try {
      if (/[\s\\/?#@*%,]/.test(hostFilter)) throw new Error()
      const host = hostFilter.includes(':') && !hostFilter.startsWith('[') ? '[' + hostFilter + ']' : hostFilter
      if ((host.startsWith('[') && !host.endsWith(']')) || !new URL('http://' + host).hostname) throw new Error()
    } catch {
      return '请填写单个域名或 IP 地址，不含协议、端口、路径或通配符。'
    }
  }
  if (enableMitm && !trusted) return 'HTTPS 解密需要已受信任的根证书。'
  return ''
}

function summary(row) {
  return {
    ...sniffDiagnosticRecord(row),
    transport: ['HTTP', 'HTTPS', 'WebSocket', 'SSE'].includes(row.protocol) ? row.protocol : '',
    wsMessageCount: Number.isSafeInteger(row.wsMessageCount) ? row.wsMessageCount : 0,
  }
}

export function useCaptureTasks() {
  const open = ref(false), tasks = shallowRef([]), draft = ref(newCaptureTask())
  const selectedId = ref(null)
  const selected = computed(() => tasks.value.find(task => task.id === selectedId.value))
  const active = computed(() => tasks.value.find(task => task.phase !== 'finished'))
  const rows = shallowRef([]), cursors = shallowRef([0]), nextBefore = ref(0)
  const preview = shallowRef(null), previewBusy = ref(false), pageBusy = ref(false)
  const action = ref(''), notice = ref(''), listError = ref('')
  let visible = false, timer, reading, queued = false
  let listVersion = 0, pageVersion = 0, previewVersion = 0, loadedRevision

  function hidePreview() {
    previewVersion++
    previewBusy.value = false
    preview.value = null
  }

  function resetPage() {
    hidePreview()
    pageVersion++
    pageBusy.value = false
    loadedRevision = null
    rows.value = []
    cursors.value = [0]
    nextBefore.value = 0
  }

  async function loadPage(path = cursors.value) {
    const task = selected.value
    if (!open.value || !task || pageBusy.value) return
    if (path !== cursors.value) hidePreview()
    const token = ++pageVersion
    const before = path.at(-1)
    pageBusy.value = true
    try {
      const page = await api.GetCaptureTaskPage(task.id, before, 100)
      if (token !== pageVersion) return
      if (!Array.isArray(page?.items) || (page.hasMore && (!Number.isSafeInteger(page.nextBefore)
        || page.nextBefore <= 0 || (before && page.nextBefore >= before)))) throw new Error()
      rows.value = page.items.map(summary)
      cursors.value = path
      nextBefore.value = page.hasMore ? page.nextBefore : 0
      loadedRevision = task.revision
    } catch {
      if (token !== pageVersion) return
      resetPage()
      notice.value = '无法读取任务摘要，请刷新任务列表。'
    } finally {
      if (token === pageVersion) pageBusy.value = false
    }
  }

  function select(id) {
    resetPage()
    selectedId.value = id
    notice.value = ''
    if (!id) draft.value = newCaptureTask()
    else return loadPage()
  }

  async function showPreview(row) {
    const task = selected.value
    if (!open.value || task?.phase !== 'running' || action.value || listError.value || !rows.value.includes(row)) return
    hidePreview()
    const token = previewVersion
    previewBusy.value = true
    notice.value = ''
    try {
      const result = await api.GetCaptureTaskPreview(task.id, row.id)
      if (token !== previewVersion) return
      const { request, response, requestTruncated, responseTruncated } = result
      preview.value = { seq: row.seq, request, response, requestTruncated, responseTruncated }
    } catch {
      if (token !== previewVersion) return
      notice.value = '暂无可用的正文预览。'
      void refresh()
    } finally {
      if (token === previewVersion) previewBusy.value = false
    }
  }

  async function readTasks() {
    const token = listVersion
    try {
      const list = await api.ListCaptureTasks()
      if (token !== listVersion) return
      if (!Array.isArray(list)) throw new Error()
      const prior = selected.value
      tasks.value = list
      listError.value = ''
      if (!open.value) return
      const current = selected.value
      if (selectedId.value === null || (selectedId.value && !current)) return void select(list[0]?.id || '')
      if (!current) return
      if (prior?.phase !== current.phase) return void select(current.id)
      if (loadedRevision !== current.revision) void loadPage()
    } catch {
      if (token !== listVersion) return
      hidePreview()
      listError.value = '无法确认临时任务状态，请刷新重试。'
    }
  }

  // 仅在 Sniff 页可见且有活动任务时轮询。操作期间作废旧列表，之后合并刷新。
  function refresh() {
    if (!visible || action.value) return
    if (reading) {
      queued = true
      return reading
    }
    clearTimeout(timer)
    reading = readTasks().finally(() => {
      reading = null
      if (queued) {
        queued = false
        return refresh()
      }
      if (visible && active.value) timer = setTimeout(refresh, 1000)
    })
    return reading
  }

  function setOpen(value) {
    open.value = value
    select(null)
    if (value) return refresh()
  }

  function setVisible(value) {
    if (visible === value) return
    visible = value
    if (visible) return refresh()
    listVersion++
    clearTimeout(timer)
    setOpen(false)
  }

  async function update(kind, perform, errorText) {
    if (!visible || action.value) return
    listVersion++
    action.value = kind
    notice.value = ''
    hidePreview()
    try {
      await perform()
    } catch {
      notice.value = errorText
    } finally {
      action.value = ''
      await refresh()
    }
  }

  function start(trusted) {
    if (!open.value || active.value || action.value) return
    const { name, port, hostFilter, enableMitm } = draft.value
    const options = { name: name.trim(), port: integer(port), hostFilter: hostFilter.trim(), enableMitm }
    notice.value = validationError(options, trusted)
    if (notice.value) return
    return update('start', async () => {
      const task = await api.StartCaptureTask(options)
      tasks.value = [task, ...tasks.value]
      if (open.value) select(task.id)
    }, '启动失败，请检查端口是否被占用、域名格式和证书信任状态。')
  }

  function stop() {
    const task = active.value
    if (task?.phase !== 'running') return
    return update('stop', async () => {
      await api.StopCaptureTask(task.id)
      tasks.value = tasks.value.map(item => item.id === task.id ? { ...item, phase: 'stopping' } : item)
    }, '停止任务失败，请刷新状态后重试。')
  }

  function remove(id) {
    if (selected.value?.id !== id || selected.value?.phase !== 'finished') return
    return update('delete', async () => {
      await api.DeleteCaptureTask(id)
      tasks.value = tasks.value.filter(item => item.id !== id)
      if (selectedId.value === id) select(tasks.value[0]?.id || '')
    }, '删除任务失败，请刷新状态后重试。')
  }

  onScopeDispose(() => setVisible(false))
  return {
    open, tasks, draft, selected, active, rows, cursors, nextBefore, preview, previewBusy, pageBusy,
    action, notice, listError, setVisible, setOpen, refresh, select, loadPage, hidePreview, showPreview,
    start, stop, remove,
  }
}
