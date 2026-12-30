import { ElNotification } from 'element-plus'
import { nextTick } from 'vue'

/** 错误通知：右下角 Notification（见 Element Plus Notification 文档） */
/** @type {Record<string, any>} */
const APP_ERROR_NOTIFICATION_DEFAULTS = {
  type: 'error',
  position: 'bottom-right',
  offset: 24,
  showClose: true,
  duration: 5000,
  customClass: 'app-toast',
}

// 不让一串相同错误遮住工作区。更早的消息仍可从底栏回看。
const visibleErrors = new Map()
const maxVisibleErrors = 2

export function closeErrorNotifications(message = '') {
  if (message) return visibleErrors.get(message)?.close()
  for (const notification of visibleErrors.values()) notification.close()
}

function parseErrorNotificationContent(text) {
  const trimmed = String(text ?? '').trim()
  const matched = trimmed.match(/^(.{1,32}?失败)[：:]\s*([\s\S]+)$/)
  if (matched) {
    return { title: matched[1], message: matched[2].trim() }
  }
  return { title: '操作失败', message: trimmed }
}

/**
 * 仅用于错误：右下角 Notification 弹出（不替代状态栏，由 notification.js 统一写入）。
 * @param {string} message
 * @param {Record<string, any>} [overrides]
 */
export function showErrorNotification(message, overrides = {}) {
  const text = String(message ?? '').trim()
  if (!text) return null
  const previous = visibleErrors.get(text)
  if (previous) {
    visibleErrors.delete(text)
    visibleErrors.set(text, previous)
    return previous
  }
  if (visibleErrors.size >= maxVisibleErrors) {
    visibleErrors.values().next().value.close()
  }

  const { title, message: body } = parseErrorNotificationContent(text)
  let instance
  const notification = {
    close() {
      if (visibleErrors.get(text) === notification) visibleErrors.delete(text)
      cancelAnimationFrame(frame)
      instance?.close()
    },
  }
  visibleErrors.set(text, notification)
  // 同一帧内先合并，再挂载。Element Plus 挂载前测得的高度为 0，会导致卡片重叠。
  const frame = requestAnimationFrame(() => {
    instance = ElNotification({
      ...APP_ERROR_NOTIFICATION_DEFAULTS,
      title,
      message: body,
      ...overrides,
      onClose(vm) {
        if (visibleErrors.get(text) === notification) visibleErrors.delete(text)
        overrides.onClose?.(vm)
      },
    })
    nextTick(() => ElNotification.updateOffsets('bottom-right'))
  })
  return notification
}
