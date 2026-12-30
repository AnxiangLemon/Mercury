/**
 * 从 Tauri / Rust / JS 各类 rejection 中提取可读错误文案。
 */
export function formatError(error, fallback = '未知错误') {
  if (error == null || error === '') return fallback

  if (typeof error === 'string') {
    const text = error.trim()
    return text || fallback
  }

  if (typeof error === 'object') {
    const candidates = [error.message, error.error, error.reason, error.detail, error.msg]
    for (const item of candidates) {
      if (typeof item === 'string' && item.trim()) {
        return item.trim()
      }
    }
    try {
      const text = String(error)
      if (text && text !== '[object Object]') return text
    } catch {
      /* ignore */
    }
  }

  const text = String(error)
  if (!text || text === 'undefined') return fallback
  return text
}

/** 生成「操作名 + 具体原因」的完整提示。 */
export function formatOperationError(action, error, fallback = '未知错误') {
  const label = String(action ?? '').trim()
  const detail = formatError(error, fallback)
  if (!label) return detail
  if (!detail) return `${label}失败`
  if (detail.startsWith(label)) return detail
  return `${label}失败：${detail}`
}
