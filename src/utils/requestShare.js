import { buildRequestData } from '../composables/request/helpers.js'
import { formatCurlCommand } from './requestCurl.js'
import { serializeRequest } from './requestExport.js'
import { redactRequest, redactRequestData } from './shareRedaction.js'

// 只能复制或保存完整预览过的内容，不在截断预览的背后附加不可见的数据。
const MAX_SHARE_BYTES = 512 * 1024
const tooLarge = '内容超过 512 KB，请缩小请求后再分享。'

function redactedCurl(request, fields) {
  // 保留模板，不读取环境变量、实际基础地址或本地代理配置。
  const data = buildRequestData(request, {})
  // 构建请求后，自定义名称的 API Key 已变成普通请求头或查询参数。
  if (request.auth?.key) fields.push(request.auth.key.trim())
  const safe = redactRequestData(data, fields)
  if (safe.url && !/^(?:https?:\/\/|\/\/|\{\{)/i.test(safe.url)) {
    safe.url = '{{baseUrl}}' + (safe.url.startsWith('/') ? '' : '/') + safe.url
  }
  return formatCurlCommand(safe, request.method)
}

export function requestSharePreview(request, format, extraFields = '') {
  try {
    if (!request || !/^[a-z][a-z0-9-]{0,31}$/i.test(request.method || 'GET')) {
      return { error: '请检查请求方法后再分享。' }
    }
    if (request.body?.length > MAX_SHARE_BYTES && ['json', 'raw'].includes(request.bodyType)) {
      return { error: tooLarge }
    }
    const fields = extraFields.split(/[,，\n]/).map(key => key.trim()).filter(Boolean)
    const text = format === 'curl'
      ? redactedCurl(request, fields)
      : JSON.stringify(serializeRequest(redactRequest(request, fields)), null, 2)
    if (!text) return { error: '请先填写 URL，或选择导出请求文件。' }
    if (text.includes('\0')) return { error: 'cURL 含有无法复制的空字符，请改用请求文件。' }
    const bytes = new TextEncoder().encode(text).length
    if (bytes > MAX_SHARE_BYTES) return { error: tooLarge }
    return {
      text,
      bytes,
      filename: format === 'curl' ? 'redacted-curl.txt' : 'redacted-mercury-request.json',
    }
  } catch {
    // 解析报错可能包含原始数据，预览失败时也不要回退到原文。
    return { error: '无法生成脱敏预览，请检查请求格式。' }
  }
}
