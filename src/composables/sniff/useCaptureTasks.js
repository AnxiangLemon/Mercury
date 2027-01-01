import { computed, onScopeDispose, ref, shallowRef } from 'vue'
import * as api from '@/desktop/api'
import { sniffDiagnosticRecord } from '@/utils/sniffTraffic'

export function newCaptureTask() {
  return {
    name: '', port: 8890, hostFilter: '', enableMitm: false,
    durationSeconds: 300, maxSessions: 1000, cleanupSeconds: 1800,
  }
}

export function taskCountdown(date, now) {
  const seconds = Math.ceil((Date.parse(date) - now) / 1000)
  if (!(seconds > 0)) return ''
  const parts = [Math.floor(seconds / 60) % 60, seconds % 60]
  if (seconds >= 3600) parts.unshift(Math.floor(seconds / 3600))
  return parts.map(n => String(n).padStart(2, '0')).join(':')
}

function capturing(task, now) {
  return task?.phase === 'running' && !(Date.parse(task.expiresAt) <= now) && !(task.count >= task.maxSessions)
}

function readable(task, now, listError) {
  if (task?.phase !== 'finished') return !listError && capturing(task, now)
  return !task.awaitingStatus && task.cleanupSeconds !== 0 && !(Date.parse(task.cleanupAt) <= now)
}

function integer(value) {
  return /^\d+$/.test(String(value).trim()) ? Number(value) : NaN
}

function validationError(options, trusted) {
  const { name, port, hostFilter, enableMitm, durationSeconds, maxSessions, cleanupSeconds } = options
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
  if (!(durationSeconds >= 1 && durationSeconds <= 86400)) return '运行时长须为 1 至 86400 之间的整数秒。'
  if (!(maxSessions >= 1 && maxSessions <= 5000)) return '会话上限须为 1 至 5000 之间的整数。'
  if (!(cleanupSeconds >= 0 && cleanupSeconds <= 86400)) return '摘要保留时长须为 0 至 86400 之间的整数秒。'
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
  const opening = computed(() => open.value && selectedId.value === null)
  const selected = computed(() => tasks.value.find(task => task.id === selectedId.value))
  const active = computed(() => tasks.value.find(task => task.phase !== 'finished'))
  const now = ref(Date.now()), listError = ref('')
  const canPreview = computed(() => !listError.value && capturing(selected.value, now.value))
  const canReadPage = computed(() => readable(selected.value, now.value, listError.value))
  const rows = shallowRef([]), cursors = shallowRef([0]), nextBefore = ref(0)
  const preview = shallowRef(null), previewBusy = ref(false), pageBusy = ref(false)
  const action = ref(''), notice = ref(''), cleared = ref(false)
  let visible = false, timer, clockTimer, reading, queued = false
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

  // 停止和清理由后端负责。即使状态请求尚未返回，到期的正文和摘要也不能继续显示。
  function tick() {
    clearTimeout(clockTimer)
    if (!visible) {
      tasks.value = []
      return
    }
    now.value = Date.now()
    // 弹窗关闭后只需要当前监听器的状态，不缓存已结束任务的名称和过滤域名。
    const retained = tasks.value.filter(task => task.phase !== 'finished'
      || (open.value && task.cleanupSeconds !== 0 && !(Date.parse(task.cleanupAt) <= now.value)))
    if (retained.length !== tasks.value.length) tasks.value = retained
    if (selectedId.value && !selected.value) {
      select('')
      cleared.value = true
    }
    // 本机时钟只能决定是否继续展示缓存，不能据此判定监听器已经停止。
    if (selected.value && !canReadPage.value) resetPage()
    else if (!canPreview.value) hidePreview()
    const deadlines = retained.map(task => task.phase === 'running' ? task.expiresAt : task.cleanupAt)
      .map(date => Date.parse(date)).filter(end => end > now.value)
    if (deadlines.length) clockTimer = setTimeout(tick, Math.min(1000, Math.min(...deadlines) - now.value))
  }

  async function loadPage(path = cursors.value) {
    const task = selected.value
    if (!open.value || !readable(task, Date.now(), listError.value) || pageBusy.value) return
    if (path !== cursors.value) hidePreview()
    const token = ++pageVersion
    const before = path.at(-1)
    pageBusy.value = true
    try {
      const page = await api.GetCaptureTaskPage(task.id, before, 100)
      if (token !== pageVersion) return
      if (!readable(selected.value, Date.now(), listError.value)) return resetPage()
      if (!Array.isArray(page?.items) || (page.hasMore && (!Number.isSafeInteger(page.nextBefore)
        || page.nextBefore <= 0 || (before && page.nextBefore >= before)))) throw new Error()
      rows.value = page.items.map(summary)
      cursors.value = path
      nextBefore.value = page.hasMore ? page.nextBefore : 0
      loadedRevision = task.revision
    } catch {
      if (token !== pageVersion) return
      resetPage()
      loadedRevision = task.revision
      notice.value = '无法读取任务摘要，请刷新任务列表。'
      void refresh()
    } finally {
      if (token === pageVersion) pageBusy.value = false
    }
  }

  function select(id) {
    resetPage()
    selectedId.value = id
    notice.value = ''
    cleared.value = false
    if (!id) draft.value = newCaptureTask()
    else return loadPage()
  }

  async function showPreview(row) {
    const task = selected.value
    if (!open.value || !capturing(task, Date.now()) || action.value || listError.value || !rows.value.includes(row)) return
    hidePreview()
    const token = previewVersion
    previewBusy.value = true
    notice.value = ''
    try {
      const result = await api.GetCaptureTaskPreview(task.id, row.id)
      if (token !== previewVersion || !capturing(selected.value, Date.now())) return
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
      tick()
      if (!open.value) return
      const current = selected.value
      if (selectedId.value === null) return void select(tasks.value[0]?.id || '')
      if (!current) return
      if (prior?.phase !== current.phase) return void select(current.id)
      if (loadedRevision !== current.revision) void loadPage()
    } catch {
      if (token !== listVersion) return
      // 两次轮询间任务可能已满额并清理。保留手动停止入口，作废未确认的活动页和版本。
      listError.value = '无法确认临时任务状态，请刷新重试。'
      tick()
    }
  }

  // Sniff 可见时仅轮询活动任务和待确认的停止结果。操作期间作废旧列表，之后合并刷新。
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
      if (visible && (active.value || tasks.value.some(task => task.awaitingStatus))) timer = setTimeout(refresh, 1000)
    })
    return reading
  }

  function setOpen(value) {
    open.value = value
    select(null)
    tick()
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
      tick()
      await refresh()
    }
  }

  function start(trusted) {
    if (!open.value || opening.value || active.value || action.value || listError.value) return
    const { name, port, hostFilter, enableMitm, durationSeconds, maxSessions, cleanupSeconds } = draft.value
    const options = {
      name: name.trim(), port: integer(port), hostFilter: hostFilter.trim(), enableMitm,
      durationSeconds: integer(durationSeconds), maxSessions: integer(maxSessions), cleanupSeconds: integer(cleanupSeconds),
    }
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
      // 停止成功表示后端已完成收尾。列表暂不可用时，旧页立即作废，条目最多再保留配置的时长。
      // 下一次列表读取成功后，以后端的实际结束时间和 cleanupAt 为准。
      const cleanupAt = new Date(Date.now() + task.cleanupSeconds * 1000).toISOString()
      tasks.value = tasks.value.map(item => item.id === task.id
        ? { ...item, phase: 'finished', awaitingStatus: true, cleanupAt } : item)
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
    start, stop, remove, now, canPreview, canReadPage, cleared, opening,
  }
}
