import { toHexFromText } from './sniffBody'

// SearchMatch.offset 是从各字段起点计算的 UTF-8 字节偏移。只扫描到命中点，
// 不为大正文复制整份 UTF-8 缓冲区，也不回退到同一段里的首个同名文本。
function textOffset(text, offset) {
  let i = 0
  for (; offset > 0 && i < text.length;) {
    const code = text.codePointAt(i)
    offset -= code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4
    i += code < 0x10000 ? 1 : 2
  }
  return offset === 0 ? i : -1
}

// URL 和头部只有文本视图。Hex 可以只命中多字节字符的一部分，标出包含它的字符。
function hexInText(text, offset, hex) {
  if (!/^(?:[0-9a-f]{2})+$/i.test(hex)) return null
  const bytes = new TextEncoder().encode(text)
  let end = offset + hex.length / 2
  if (end > bytes.length) return null
  for (let i = offset; i < end; i++) {
    const digit = (i - offset) * 2
    if (bytes[i] !== parseInt(hex.slice(digit, digit + 2), 16)) return null
  }
  while ((bytes[offset] & 0xc0) === 0x80) offset--
  while ((bytes[end] & 0xc0) === 0x80) end++
  return { start: textOffset(text, offset), end: textOffset(text, end) }
}

function inText(text, { offset, match }, mode) {
  if (mode === 'hex') return hexInText(text, offset, match)
  const start = textOffset(text, offset)
  if (start < 0 || !text.startsWith(match, start)) return null
  return { start, end: start + match.length }
}

function inHeaders(raw, hit, mode) {
  // search_headers 用 LF 连接各行，Raw 多一行请求行/状态行，且使用 CRLF。
  const first = raw.indexOf('\n') + 1
  if (!first) return null
  const separator = /\r?\n\r?\n/.exec(raw)
  const headers = raw.slice(first, separator ? raw.indexOf('\n', separator.index) + 1 : undefined)
  const range = inText(headers.replace(/\r\n/g, '\n'), hit, mode)
  if (!range) return null
  function rawIndex(position) {
    let i = 0
    while (position-- > 0) {
      if (headers[i] === '\r' && headers[i + 1] === '\n') i++
      i++
    }
    return first + i
  }
  return { start: rawIndex(range.start), end: rawIndex(range.end) }
}

/** 返回当前详情文本内的半开区间。内容已变更、旧记录不完整时不猜测位置。 */
export function searchRange(text, hit, mode, display = 'text') {
  if (!text || !Number.isSafeInteger(hit?.offset) || hit.offset < 0 || typeof hit.match !== 'string') return null
  if (hit.scope === 'reqHeader' || hit.scope === 'respHeader') return inHeaders(text, hit, mode)
  if (display !== 'hex') return inText(text, hit, mode)
  const hex = mode === 'hex' ? hit.match.toLowerCase() : toHexFromText(hit.match)
  // HTTP Hex 是连续字符串，WS 使用 wrapHexForDisplay，每 64 个十六进制位换行。
  const first = hit.offset * 2
  const last = first + hex.length
  const start = hit.scope === 'ws' ? first + Math.floor(first / 64) : first
  const end = hit.scope === 'ws' ? last + Math.floor((last - 1) / 64) : last
  if (!hex || text.slice(start, end).replace(/\n/g, '').toLowerCase() !== hex) return null
  return { start, end }
}

/** 正文阅读器按行渲染并移除换行符。跨行命中只滚动到首行。 */
export function bodySearchRanges(text, range) {
  const ranges = new Map()
  if (!range) return ranges
  const breaks = /\r\n|\n|\r/g
  let number = 1
  for (;;) {
    const start = breaks.lastIndex
    const next = breaks.exec(text)
    const end = next?.index ?? text.length
    if (!next || range.start < breaks.lastIndex) {
      ranges.set(number, {
        start: Math.max(Math.min(range.start, end) - start, 0),
        end: Math.min(range.end, end) - start,
        continuation: ranges.size > 0,
      })
      if (!next || range.end <= breaks.lastIndex) break
    }
    number++
  }
  return ranges
}
