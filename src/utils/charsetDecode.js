/**
 * 多字符集 Hex → 文本解码工具（Data 右键 Text → Charsets 用）
 */

/** 校验并解析 Hex 文本为字节数组 */
export function hexToBytesStrict(hexString) {
  const cleaned = String(hexString ?? '').replace(/\s+/g, '')
  if (!cleaned) throw new Error('Hex 为空')
  if (cleaned.length % 2 !== 0) throw new Error('Hex 长度必须为偶数')
  if (!/^[0-9a-fA-F]+$/.test(cleaned)) throw new Error('包含非 Hex 字符')
  const bytes = new Uint8Array(cleaned.length / 2)
  for (let i = 0; i < bytes.length; i++) {
    bytes[i] = parseInt(cleaned.slice(i * 2, i * 2 + 2), 16)
  }
  return bytes
}

function safeDecode(bytes, label) {
  try {
    return new TextDecoder(label, { fatal: false }).decode(bytes)
  } catch {
    return ''
  }
}

function decodeUtf16BE(bytes) {
  if (bytes.length % 2 !== 0) return ''
  const swapped = new Uint8Array(bytes.length)
  for (let i = 0; i < bytes.length; i += 2) {
    swapped[i] = bytes[i + 1]
    swapped[i + 1] = bytes[i]
  }
  return new TextDecoder('utf-16le', { fatal: false }).decode(swapped)
}

function decodeAscii(bytes) {
  let out = ''
  for (const b of bytes) {
    out += b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : '·'
  }
  return out
}

/** 控制字符转可见（保留换行/制表，其余替换为 ·） */
export function sanitizeText(s) {
  let out = ''
  for (const ch of s) {
    const cp = ch.codePointAt(0)
    if (cp === 0x0a || cp === 0x0d || cp === 0x09 || cp >= 0x20) out += ch
    else out += '·'
  }
  return out
}

function countReplacement(s) {
  let n = 0
  for (const ch of s) {
    if (ch === '\uFFFD') n++
  }
  return n
}

const CHARSET_ORDER = [
  { key: 'utf8', label: 'UTF-8', decode: (b) => safeDecode(b, 'utf-8') },
  { key: 'gbk', label: 'GBK / GB2312', decode: (b) => safeDecode(b, 'gbk') },
  { key: 'big5', label: 'Big5', decode: (b) => safeDecode(b, 'big5') },
  { key: 'utf16le', label: 'UTF-16LE', decode: (b) => safeDecode(b, 'utf-16le') },
  { key: 'utf16be', label: 'UTF-16BE', decode: decodeUtf16BE },
  { key: 'ascii', label: 'ASCII', decode: decodeAscii },
]

/**
 * 按多种字符集解码，返回 [{ key, label, text, recommended }]
 */
export function decodeCharsets(bytes) {
  const results = CHARSET_ORDER.map((c) => ({
    key: c.key,
    label: c.label,
    text: c.decode(bytes),
  }))

  let recommended = ''

  // 1) BOM 判定
  if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    recommended = 'utf8'
  } else if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
    recommended = 'utf16le'
  } else if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    recommended = 'utf16be'
  } else if (bytes.every((b) => b < 0x80)) {
    // 纯 ASCII：所有解码结果一致
    recommended = 'ascii'
  } else {
    // 2) 替换字符最少者优先
    let best = null
    for (const r of results) {
      const n = countReplacement(r.text)
      if (best === null || n < best.n) best = { key: r.key, n }
    }
    if (best && best.n === 0) recommended = best.key
    else if (best) recommended = best.key // 仍有替换符时也给一个相对最优
  }

  return results.map((r) => ({ ...r, recommended: r.key === recommended }))
}
