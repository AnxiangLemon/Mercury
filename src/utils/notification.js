import { setAppStatus, formatNotifyMessage, STATUS_TYPE } from '@/composables/appStatus'
import { formatOperationError } from '@/utils/errorMessage'
import { showErrorNotification } from '@/utils/appMessage'

function normalizeText(message) {
  if (typeof message === 'string') return message.trim()
  return formatNotifyMessage(message).trim()
}

/** 操作结果 → FooterBar 状态栏（成功 / 提示 / 警告 / 信息） */
export function showNotification(options, type = STATUS_TYPE.INFO) {
  const message = formatNotifyMessage(options)
  if (message) {
    setAppStatus({ message, type: options?.type || type })
  }
}

function notifyStatus(type, message) {
  const text = normalizeText(message)
  if (text) {
    setAppStatus({ message: text, type })
  }
}

/** 校验 / 交互提示 → 仅状态栏 */
export function toastWarning(message) {
  notifyStatus(STATUS_TYPE.WARNING, message)
}

/** 信息提示 → 仅状态栏 */
export function toastInfo(message) {
  notifyStatus(STATUS_TYPE.INFO, message)
}

/** 成功提示 → 仅状态栏 */
export function toastSuccess(message) {
  notifyStatus(STATUS_TYPE.SUCCESS, message)
}

/** 错误 → 状态栏 + 右下角 Notification */
export function toastError(message) {
  const text = normalizeText(message)
  if (!text) return
  setAppStatus({ message: text, type: STATUS_TYPE.ERROR, announcedByToast: true })
  showErrorNotification(text)
}

/**
 * 操作失败：状态栏 + 右下角 Notification，返回完整文案供输出区等复用。
 * @param {string} action
 * @param {unknown} error
 * @param {{ toast?: boolean, status?: boolean, fallback?: string }} [options]
 */
export function reportOperationError(action, error, options = {}) {
  const { toast = true, status = true, fallback = '未知错误' } = options
  const message = formatOperationError(action, error, fallback)
  if (status) {
    setAppStatus({ message, type: STATUS_TYPE.ERROR, announcedByToast: toast })
  }
  if (toast) {
    showErrorNotification(message)
  }
  return message
}
