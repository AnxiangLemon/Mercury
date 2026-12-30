import { parseHexInput as parseHex } from './codecBytes.js'
export { parseHex }

export function bytesToHex(buffer, uppercase = false) {
  const arr = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer)
  const hex = Array.from(arr, b => b.toString(16).padStart(2, '0')).join('')
  return uppercase ? hex.toUpperCase() : hex
}

export function bytesToBase64(bytes) {
  let binary = ''
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i])
  return btoa(binary)
}

export function base64ToBytes(b64) {
  const cleaned = b64.replace(/\s/g, '')
  const binary = atob(cleaned)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
  return bytes
}

const pad2 = (n) => String(n).padStart(2, '0')

/** YYYY-MM-DD HH:mm:ss */
export function formatDateTime(d) {
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`
}

export function parseDateInput(str) {
  const raw = str.trim()
  const m = raw.match(
    /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})(?:[ T](\d{1,2}):(\d{1,2})(?::(\d{1,2}))?)?$/
  )
  if (m) {
    const d = new Date(+m[1], +m[2] - 1, +m[3], +(m[4] || 0), +(m[5] || 0), +(m[6] || 0))
    if (!Number.isNaN(d.getTime())) return d
  }
  const d = new Date(raw)
  if (Number.isNaN(d.getTime())) throw new Error('无法解析日期，请使用 2024-05-20 12:00:00 格式')
  return d
}

/** 两个时间的年月日时分秒差（日历差，earlier → later） */
export function diffDateTime(start, end) {
  const reversed = start > end
  const a = reversed ? end : start
  const b = reversed ? start : end

  let years = b.getFullYear() - a.getFullYear()
  let months = b.getMonth() - a.getMonth()
  let days = b.getDate() - a.getDate()
  let hours = b.getHours() - a.getHours()
  let minutes = b.getMinutes() - a.getMinutes()
  let seconds = b.getSeconds() - a.getSeconds()

  if (seconds < 0) { seconds += 60; minutes-- }
  if (minutes < 0) { minutes += 60; hours-- }
  if (hours < 0) { hours += 24; days-- }
  if (days < 0) {
    const prevMonthDays = new Date(b.getFullYear(), b.getMonth(), 0).getDate()
    days += prevMonthDays
    months--
  }
  if (months < 0) { months += 12; years-- }

  const totalMs = Math.abs(end.getTime() - start.getTime())

  return {
    years,
    months,
    days,
    hours,
    minutes,
    seconds,
    totalMs,
    totalSec: Math.floor(totalMs / 1000),
    reversed,
  }
}


/** URL */
export function urlEncode(str, component = true) {
  return component ? encodeURIComponent(str) : encodeURI(str)
}

export function urlDecode(str) {
  return decodeURIComponent(str.replace(/\+/g, ' '))
}

/** Unicode 转义 */
export function unicodeEncode(str, asciiOnly = false) {
  let out = ''
  for (const ch of str) {
    const code = ch.codePointAt(0)
    if (asciiOnly && code < 128 && ch !== '\\') {
      out += ch
    } else if (code > 0xffff) {
      out += '\\u{' + code.toString(16) + '}'
    } else if (code > 127 || ch === '"' || ch === '\\') {
      out += '\\u' + code.toString(16).padStart(4, '0')
    } else {
      out += ch
    }
  }
  return out
}

export function unicodeDecode(str) {
  return str.replace(/\\u\{([0-9a-fA-F]+)\}|\\u([0-9a-fA-F]{4})/g, (_, braced, four) => {
    const code = parseInt(braced || four, 16)
    if (Number.isNaN(code)) throw new Error('无效的 Unicode 转义')
    return String.fromCodePoint(code)
  })
}

/** JSON 格式化 / 压缩 */
export function formatJson(str, indent = 2) {
  const parsed = JSON.parse(str)
  return JSON.stringify(parsed, null, indent)
}

export function minifyJson(str) {
  const parsed = JSON.parse(str)
  return JSON.stringify(parsed)
}

function escapeXmlAttr(value) {
  return String(value)
    .replace(/&/g, '&amp;')
    .replace(/"/g, '&quot;')
    .replace(/</g, '&lt;')
    .replace(/\r/g, '&#xD;')
    .replace(/\n/g, '&#xA;')
    .replace(/\t/g, '&#x9;')
}

function escapeXmlText(value) {
  return String(value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
}

function hasMeaningfulChildren(node) {
  for (const child of node.childNodes) {
    if (child.nodeType === Node.ELEMENT_NODE) return true
    if (child.nodeType === Node.CDATA_SECTION_NODE) return true
    if (child.nodeType === Node.COMMENT_NODE) return true
    if (child.nodeType === Node.TEXT_NODE && child.nodeValue.trim()) return true
  }
  return false
}

/** 递归序列化：有属性时每个属性单独一行 */
function serializeXmlNode(node, indentSize, level) {
  const pad = ' '.repeat(indentSize * level)
  const attrPad = ' '.repeat(indentSize * (level + 1))

  if (node.nodeType === Node.TEXT_NODE) {
    const text = node.nodeValue.replace(/[ \t\r\n]+/g, ' ').trim()
    if (!text) return ''
    return `${pad}${escapeXmlText(text)}\n`
  }
  if (node.nodeType === Node.COMMENT_NODE) {
    return `${pad}<!--${node.nodeValue}-->\n`
  }
  if (node.nodeType === Node.CDATA_SECTION_NODE) {
    return `${pad}<![CDATA[${node.nodeValue}]]>\n`
  }
  if (node.nodeType === Node.PROCESSING_INSTRUCTION_NODE) {
    const data = node.data ? ` ${node.data}` : ''
    return `${pad}<?${node.target}${data}?>\n`
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return ''

  const name = node.nodeName
  const attrs = node.attributes
  const nonempty = hasMeaningfulChildren(node)
  let out = ''

  if (!attrs.length) {
    if (!nonempty) {
      return `${pad}<${name}/>\n`
    }
    out += `${pad}<${name}>\n`
  } else {
    out += `${pad}<${name}\n`
    for (let i = 0; i < attrs.length; i++) {
      const a = attrs[i]
      out += `${attrPad}${a.name}="${escapeXmlAttr(a.value)}"\n`
    }
    if (!nonempty) {
      return `${out}${pad}/>\n`
    }
    out += `${pad}>\n`
  }

  for (const child of node.childNodes) {
    out += serializeXmlNode(child, indentSize, level + 1)
  }
  out += `${pad}</${name}>\n`
  return out
}

/** XML 格式化 / 压缩 */
export function formatXml(str, indentSize = 2) {
  const trimmed = str.trim()
  if (!trimmed) throw new Error('XML 不能为空')

  const parser = new DOMParser()
  const doc = parser.parseFromString(trimmed, 'application/xml')
  const parseError = doc.querySelector('parsererror')
  if (parseError) {
    const msg = parseError.textContent?.trim() || '无效的 XML'
    throw new Error(msg.split('\n')[0] || '无效的 XML')
  }

  let out = ''
  const decl = trimmed.match(/^<\?xml\b[^?]*\?>/i)
  if (decl) out += `${decl[0]}\n`

  for (const child of doc.childNodes) {
    if (child.nodeType === Node.DOCUMENT_TYPE_NODE) continue
    out += serializeXmlNode(child, indentSize, 0)
  }
  return out.replace(/\n$/, '')
}

export function minifyXml(str) {
  const trimmed = str.trim()
  if (!trimmed) throw new Error('XML 不能为空')

  const parser = new DOMParser()
  const doc = parser.parseFromString(trimmed, 'application/xml')
  const parseError = doc.querySelector('parsererror')
  if (parseError) {
    const msg = parseError.textContent?.trim() || '无效的 XML'
    throw new Error(msg.split('\n')[0] || '无效的 XML')
  }

  return new XMLSerializer()
    .serializeToString(doc)
    .replace(/>\s+</g, '><')
    .trim()
}

export function formatFileSize(bytes) {
  if (bytes < 1024) return bytes + ' B'
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(2) + ' KB'
  if (bytes < 1024 * 1024 * 1024) return (bytes / 1024 / 1024).toFixed(2) + ' MB'
  return (bytes / 1024 / 1024 / 1024).toFixed(2) + ' GB'
}

export async function copyText(text) {
  if (!text) return false
  // Windows clipboard text is null-terminated; embedded \0 truncates the rest.
  const safe = String(text).replace(/\u0000/g, '')
  try {
    await navigator.clipboard.writeText(safe)
    return true
  } catch {
    const ta = document.createElement('textarea')
    ta.value = safe
    ta.style.position = 'fixed'
    ta.style.left = '-9999px'
    document.body.appendChild(ta)
    ta.select()
    const ok = document.execCommand('copy')
    document.body.removeChild(ta)
    return ok
  }
}
