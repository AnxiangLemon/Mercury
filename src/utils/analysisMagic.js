import { formatHexBytes, parseHexInput } from './codecBytes.js'

export const MAGIC_MAX_BYTES = 64 * 1024

const utf8 = new TextEncoder()
const strictText = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true })

function hexPreview(bytes) {
  return formatHexBytes(bytes.subarray(0, 24), 'spaced') + (bytes.length > 24 ? ' …' : '')
}

function readableText(bytes) {
  try {
    const text = strictText.decode(bytes)
    return /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(text) ? '' : text
  } catch { return '' }
}

// 只匹配 Rust 端 支持的文件头，预览阶段不解压。
function compression(bytes) {
  const [a, b, c, d] = bytes
  if (a === 0x1f && b === 0x8b && c === 8) return 'Gzip'
  if (a === 0x50 && b === 0x4b && c === 3 && d === 4) return 'ZIP'
  if (a === 0x28 && b === 0xb5 && c === 0x2f && d === 0xfd) return 'Zstandard'
  if (a === 4 && b === 0x22 && c === 0x4d && d === 0x18) return 'LZ4'
  if (bytes.length >= 6 && (a & 15) === 8 && a <= 0x78 && (a * 256 + b) % 31 === 0) return 'Zlib'
  return ''
}

function jsonCandidate(text, format = '', inputKind = 'text', steps = []) {
  if (!/^[ \t\n\r]*[\[{]/.test(text)) return null
  try {
    // 只校验语法，不重新序列化，以免预览时丢失大整数精度。
    JSON.parse(text)
  } catch { return null }
  steps.push({ op: 'json_get', params: { path: '$' } })
  return {
    inputKind, steps, label: (format ? format + ' → ' : '') + 'JSON 格式化',
    preview: text.slice(0, 100) + (text.length > 100 ? '…' : ''),
  }
}

function base64Candidate(input) {
  const clean = input.replace(/[ \t\r\n\v\f]/g, '')
  if (clean.length < 2 || !/^[A-Za-z0-9+/_-]+={0,2}$/.test(clean)) return null
  const url = /[-_]/.test(clean)
  if (url && /[+/]/.test(clean)) return null
  const normalized = clean.replaceAll('-', '+').replaceAll('_', '/')
  try {
    const raw = atob(normalized)
    // atob 接受非零填充位，但分析方案使用 严格校验，需回编码比对。
    const canonical = btoa(raw)
    if (normalized !== canonical && normalized !== canonical.replace(/=+$/, '')) return null
    const bytes = Uint8Array.from(raw, c => c.charCodeAt(0))
    // 普通英文单词也可能符合字母表。无明确标记时要求解出可读文本或压缩头。
    const decoded = readableText(bytes)
    if (!/[+/=_-]/.test(clean) && !decoded && !compression(bytes)) return null
    const step = { op: 'base64_decode', params: { alphabet: url ? 'url' : 'standard' } }
    return describeBytes(bytes, url ? 'Base64 URL-safe' : 'Base64', [step], decoded)
  } catch { return null }
}

function describeBytes(bytes, format, steps, text = readableText(bytes)) {
  const compressed = text ? '' : compression(bytes)
  const inputKind = format === 'Hex' && (compressed || text) ? 'hex' : 'text'
  const preview = text ? text.slice(0, 100) + (text.length > 100 ? '…' : '') : hexPreview(bytes)
  if (compressed) {
    steps.push({ op: 'decompress' })
    return { inputKind, steps, label: `${format} → ${compressed} 解压`, preview: '压缩头 · ' + preview }
  }
  if (text) {
    const json = jsonCandidate(text, format, inputKind, steps)
    if (json) return json
    steps.push({ op: 'utf8_decode' })
    return { inputKind, steps, label: format + ' → UTF-8', preview }
  }
  if (format === 'Hex') steps.push({ op: 'hex_decode' })
  return { inputKind, steps, label: format + ' → 字节', preview }
}

/** 只读识别单层编码及其内容。建议仅含内置步骤，不会运行已有方案或本地扩展。 */
export function detectAnalysisMagic(input) {
  if (!input) return null
  const bytes = input.length <= MAGIC_MAX_BYTES && utf8.encode(input)
  if (!bytes || bytes.length > MAGIC_MAX_BYTES) return { skipped: true }
  if (!input.trim()) return null

  // 分析方案的 Hex 只接受空白分隔；不能直接套用编辑器更宽松的语法。
  const hex = input.replace(/\p{White_Space}/gu, '')
  if (hex.length >= 4 && hex.length % 2 === 0 && /^[a-f0-9]+$/i.test(hex) &&
      (hex.length >= 8 || /\d/.test(hex) || hex !== input.trim())) {
    return describeBytes(parseHexInput(hex), 'Hex', [])
  }
  const json = jsonCandidate(input)
  if (json) return json
  if (input.includes('%') && !/%(?![\da-f]{2})/i.test(input)) {
    // URL 解码 原样保留加号，百分号可表示任意字节，包括非 UTF-8。
    let length = 0
    for (let i = 0; i < bytes.length; i++) {
      if (bytes[i] === 37) {
        bytes[length++] = parseInt(String.fromCharCode(bytes[i + 1], bytes[i + 2]), 16)
        i += 2
      } else bytes[length++] = bytes[i]
    }
    return describeBytes(bytes.subarray(0, length), 'URL', [{ op: 'url_decode', params: { plus: 'keep' } }])
  }
  return base64Candidate(input) || {
    inputKind: 'text', steps: [{ op: 'hex_encode' }], label: 'UTF-8 → Hex', preview: hexPreview(bytes),
  }
}
