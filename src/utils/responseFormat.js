import { formatJsonText } from './jsonEditor.js'

/**
 * 格式化响应体。使用 token 级 JSON 格式化而不是 JSON.parse/stringify，
 * 避免 64 位 ID 精度丢失、重复 key 被合并。
 * @returns {{ text: string, isJson: boolean }}
 */
export function formatResponseBody(text) {
  const raw = String(text ?? '')
  const trimmed = raw.replace(/^\uFEFF/, '').trim()
  if (!trimmed.startsWith('{') && !trimmed.startsWith('[')) {
    return { text: raw, isJson: false }
  }
  try {
    return { text: formatJsonText(trimmed), isJson: true }
  } catch {
    return { text: raw, isJson: false }
  }
}

/** 响应的原始字节：后端只在无法由文本还原时才附带 bodyBase64 */
export function responseBytes(response) {
  if (!response?.bodyBase64) return new TextEncoder().encode(response?.body ?? '')
  const binary = atob(response.bodyBase64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
  return bytes
}

const HEX_BYTES = Array.from({ length: 256 }, (_, i) => i.toString(16).padStart(2, '0'))

export function bytesToHex(bytes) {
  let out = ''
  for (const byte of bytes) out += HEX_BYTES[byte]
  return out
}

export function bytesToBase64(bytes) {
  let binary = ''
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
  return btoa(binary)
}

/** 原始字节的 Base64，用于原样落盘 */
export function responseBase64(response) {
  return response?.bodyBase64 || bytesToBase64(responseBytes(response))
}

const EXTENSIONS = {
  'application/json': 'json', 'text/html': 'html', 'text/css': 'css', 'text/csv': 'csv', 'text/javascript': 'js', 'application/javascript': 'js',
  'application/xml': 'xml', 'text/xml': 'xml', 'text/plain': 'txt', 'image/svg+xml': 'svg', 'image/jpeg': 'jpg', 'image/png': 'png', 'image/gif': 'gif',
  'image/webp': 'webp', 'application/pdf': 'pdf', 'application/zip': 'zip', 'application/gzip': 'gz', 'application/wasm': 'wasm',
  'audio/mpeg': 'mp3', 'video/mp4': 'mp4', 'font/woff2': 'woff2', 'application/vnd.android.package-archive': 'apk',
}

/** 保存响应时的默认文件名：Content-Disposition 优先，其次按 Content-Type 推断扩展名 */
export function responseFilename(response, fallback = 'response') {
  const header = (name) => Object.entries(response?.headers || {}).find(([key]) => key.toLowerCase() === name)?.[1] || ''
  const disposition = header('content-disposition')
  const encoded = /filename\*\s*=\s*utf-8''([^;]+)/i.exec(disposition)?.[1]
  let name = /filename\s*=\s*(?:"([^"]*)"|([^;]+))/i.exec(disposition)?.slice(1).find(Boolean) || ''
  if (encoded) {
    try {
      name = decodeURIComponent(encoded)
    } catch {
      /* 编码无效时用普通 filename */
    }
  }
  name = [...name].filter((char) => char >= ' ' && !'\\/:*?"<>|'.includes(char)).join('').replace(/^\.+|[. ]+$/g, '').trim()
  if (name) return name
  const type = header('content-type').split(';')[0].trim().toLowerCase()
  const ext = response?.bodyIsJson ? 'json' : EXTENSIONS[type] || (response?.bodyBase64 && !response?.charset ? 'bin' : 'txt')
  return `${fallback}-response.${ext}`
}
