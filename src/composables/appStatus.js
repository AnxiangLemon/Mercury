import { reactive } from 'vue'
import { APP_VERSION } from '../appInfo.js'

export const STATUS_TYPE = {
  IDLE: 'idle',
  INFO: 'info',
  SUCCESS: 'success',
  WARNING: 'warning',
  ERROR: 'error',
  LOADING: 'loading',
}

const idleMessage = `v${APP_VERSION}`
const durations = { success: 3000, info: 4000, warning: 6000, error: 8000 }
const historyLimit = 20

export const appStatus = reactive({
  message: idleMessage,
  type: STATUS_TYPE.IDLE,
  id: 0,
  announcedByToast: false,
  /** Data 选区提示，显示在状态栏右侧，不覆盖操作消息 */
  selection: '',
})

// 只保留本次运行的操作结果，选区和高频进度不进入历史。
export const recentMessages = reactive([])
let timer
let paused = false
let remaining = 0
let deadline = 0

function scheduleDismiss(delay) {
  clearTimeout(timer)
  remaining = delay
  if (paused || !delay) return
  deadline = Date.now() + delay
  timer = setTimeout(dismissStatus, delay)
}

export function pauseStatus(value) {
  if (paused === value) return
  paused = value
  if (!remaining) return
  if (paused) {
    clearTimeout(timer)
    remaining = Math.max(1, deadline - Date.now())
  } else {
    scheduleDismiss(remaining)
  }
}

export function dismissStatus() {
  if (appStatus.type === STATUS_TYPE.LOADING || appStatus.type === STATUS_TYPE.IDLE) return
  scheduleDismiss(0)
  appStatus.id++
  appStatus.type = STATUS_TYPE.IDLE
  appStatus.announcedByToast = false
  appStatus.message = idleMessage
}

export function clearRecentMessages() {
  recentMessages.length = 0
  dismissStatus()
}

export function setSelectionHint(message = '') {
  const text = String(message ?? '').trim().replace(/\s+/g, ' ')
  appStatus.selection = text.length > 100 ? `${text.slice(0, 100)}…` : text
}

export function clearSelectionHint() {
  appStatus.selection = ''
}

export function setAppStatus({
  message,
  type = STATUS_TYPE.INFO,
  announcedByToast = false,
}) {
  const text = String(message ?? '').trim()
  if (!text) return
  const repeat = appStatus.type === type && appStatus.message === text
  const progress = type === STATUS_TYPE.LOADING && appStatus.type === type
  if (!repeat && !progress) appStatus.id++
  appStatus.message = text
  appStatus.type = type
  appStatus.announcedByToast = announcedByToast
  scheduleDismiss(durations[type] || 0)
  if (type === STATUS_TYPE.LOADING || type === STATUS_TYPE.IDLE) return

  if (repeat && recentMessages[0]?.id === appStatus.id) {
    recentMessages[0].count++
    recentMessages[0].time = Date.now()
  } else {
    recentMessages.unshift({ id: appStatus.id, type, message: text, time: Date.now(), count: 1 })
    if (recentMessages.length > historyLimit) recentMessages.pop()
  }
}

/** 进度更新复用当前消息，不重新播放动画。 */
export function setLoadingProgress(message) {
  setAppStatus({ message, type: STATUS_TYPE.LOADING })
}

export function clearLoadingIfStuck(fallbackMessage, fallbackType = STATUS_TYPE.WARNING) {
  if (appStatus.type === STATUS_TYPE.LOADING) {
    setAppStatus({ message: fallbackMessage, type: fallbackType })
  }
}

export function setAppStatusFromNotify(title, detail, type = STATUS_TYPE.INFO) {
  const t = String(title ?? '').trim()
  const d = String(detail ?? '').trim()
  const message = t && d ? `${t} · ${d}` : t || d
  if (message) {
    setAppStatus({ message, type })
  }
}

export function formatNotifyMessage(options) {
  if (typeof options === 'string') return options
  const title = options?.title?.trim?.() ?? ''
  const message = options?.message?.trim?.() ?? ''
  if (title && message) return `${title} · ${message}`
  return title || message || ''
}
