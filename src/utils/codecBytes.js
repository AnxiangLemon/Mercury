function inputError(source, offset, message) {
  const before = source.slice(0, offset)
  const line = before.split('\n').length
  const column = offset - before.lastIndexOf('\n')
  return new Error(`${message}：第 ${offset + 1} 个字符（第 ${line} 行，第 ${column} 列）`)
}

/** Accept byte arrays, plain Hex, 0x prefixes and escaped bytes without dropping invalid input. */
export function parseHexInput(value) {
  const source = String(value ?? '')
  if (!source.trim()) throw new Error('Hex 不能为空')
  if (source.trimStart().startsWith('[')) {
    let array
    try { array = JSON.parse(source) } catch { throw new Error('字节数组格式错误，请使用 [18, 52] 这样的十进制数组') }
    if (!Array.isArray(array) || !array.length) throw new Error('字节数组不能为空')
    const invalid = array.findIndex(n => !Number.isInteger(n) || n < 0 || n > 255)
    if (invalid >= 0) throw new Error(`字节数组第 ${invalid + 1} 项必须是 0–255 的整数`)
    return Uint8Array.from(array)
  }
  // Keep large canonical results out of the token parser and its temporary number array.
  const plain = source.trim().replace(/^0x/i, '')
  if (plain.length % 2 === 0 && /^[0-9a-f]+$/i.test(plain)) {
    const bytes = new Uint8Array(plain.length / 2)
    for (let i = 0; i < bytes.length; i++) bytes[i] = parseInt(plain.slice(i * 2, i * 2 + 2), 16)
    return bytes
  }
  const output = []
  let offset = 0
  let afterComma = false
  while (offset < source.length) {
    if (/\s/.test(source[offset])) { offset++; continue }
    if (source[offset] === ',') {
      if (!output.length || afterComma) throw inputError(source, offset, '多余的逗号')
      afterComma = true
      offset++
      continue
    }
    afterComma = false
    let escaped = false
    if (/^0x/i.test(source.slice(offset, offset + 2))) offset += 2
    else if (/^\\x/i.test(source.slice(offset, offset + 2))) { offset += 2; escaped = true }
    const start = offset
    while (offset < source.length && /[0-9a-f]/i.test(source[offset])) {
      if (offset > start && /^0x/i.test(source.slice(offset, offset + 2))) break
      offset++
    }
    const digits = source.slice(start, offset)
    if (!digits) throw inputError(source, offset, '需要 Hex 字节，存在无效字符或缺少数值')
    if (escaped && digits.length !== 2) throw inputError(source, start, '\\x 后必须是两位 Hex')
    if (digits.length % 2) throw inputError(source, offset - 1, 'Hex 字节缺少一位')
    for (let i = 0; i < digits.length; i += 2) output.push(parseInt(digits.slice(i, i + 2), 16))
  }
  if (afterComma) throw inputError(source, source.lastIndexOf(','), '逗号后缺少字节')
  return Uint8Array.from(output)
}

const HEX_BYTES = Array.from({ length: 256 }, (_, n) => n.toString(16).padStart(2, '0'))

export function formatHexBytes(bytes, format = 'hex') {
  if (format === 'array') return JSON.stringify(Array.from(bytes))
  if (format === 'text') return new TextDecoder('utf-8', { fatal: true }).decode(bytes)
  const parts = Array.from(bytes, n => HEX_BYTES[n])
  if (format === 'spaced') return parts.join(' ')
  if (format === 'escaped') return parts.map(n => '\\x' + n).join('')
  if (format === 'prefixed') return parts.map(n => '0x' + n).join(', ')
  return parts.join('')
}

export function payloadBytes({ text, kind = 'text' }) {
  if (kind === 'hex') return text ? parseHexInput(text) : new Uint8Array()
  if (kind === 'base64') {
    const binary = atob(text.replace(/\s/g, ''))
    return Uint8Array.from(binary, c => c.charCodeAt(0))
  }
  return new TextEncoder().encode(text)
}

export function payloadText(payload) {
  if (payload.kind === 'text') return payload.text
  const bytes = payloadBytes(payload)
  try { return formatHexBytes(bytes, 'text') }
  catch { throw new Error('结果不是有效的 UTF-8 文本，请使用 Hex 继续处理') }
}
