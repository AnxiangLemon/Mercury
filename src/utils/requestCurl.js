import { buildRequestData } from '../composables/request/helpers.js'
import { applyVariables } from './requestModel.js'

/** POSIX shell 单引号转义：a'b -> 'a'\''b' */
function shellQuote(value) {
  return `'${String(value ?? '').replace(/'/g, "'\\''")}'`
}

/**
 * 把当前请求导出为可直接粘贴到终端执行的 cURL。
 * 与发送共用 buildRequestData，环境变量、Auth、Cookie、Params 的展开结果一致。
 */
export function buildCurlCommand(req, env) {
  if (!req) return ''
  const data = buildRequestData(req, env)
  if (!data.url) return ''
  const proxyUrl = req.settings?.proxyMode === 'custom' && req.settings.proxyUrl
    ? applyVariables(req.settings.proxyUrl, env?.variables)
    : null
  return formatCurlCommand(data, req.method, proxyUrl)
}

// 格式化时只读取传入的数据，避免分享预览再次从原始请求中取出敏感值。
export function formatCurlCommand({ url, headers, body, bodyBase64 }, method, proxyUrl = null) {
  if (!url) return ''
  const lines = [`curl -X ${(method || 'GET').toUpperCase()} ${shellQuote(url)}`]

  for (const [key, value] of Object.entries(headers)) {
    lines.push(`  -H ${shellQuote(`${key}: ${value}`)}`)
  }

  if (proxyUrl != null) lines.push(`  -x ${shellQuote(proxyUrl)}`)

  if (bodyBase64) {
    lines.push(`  --data-binary ${shellQuote('@body.bin')}`)
    lines.unshift('# 二进制 Body：请把 @body.bin 换成实际文件路径')
  } else if (body) {
    lines.push(`  --data-raw ${shellQuote(body)}`)
  }

  return lines.join(' \\\n')
}
