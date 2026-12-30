import { parseHexInput } from './codecBytes.js'

export const BYTES_PER_ROW = 16

/** 文本里的字节：能按 Hex 解析就按 Hex，否则取 UTF-8 编码 */
export function gridSource(text) {
  const source = String(text ?? '')
  if (!source.trim()) return { bytes: new Uint8Array(), kind: 'empty' }
  try {
    // 大段带空白的 Hex 先去空白，走快速路径
    const compact = /^[0-9a-f\s]+$/i.test(source) ? source.replace(/\s+/g, '') : source
    return { bytes: parseHexInput(compact), kind: 'hex' }
  } catch {
    return { bytes: new TextEncoder().encode(source), kind: 'text' }
  }
}

/** 字节区间 [start, end) 对应的文本区间；无法对应时返回 null */
export function byteRangeToText(text, kind, start, end) {
  if (kind === 'text') {
    const bytes = new TextEncoder().encode(text)
    const length = (count) => new TextDecoder().decode(bytes.subarray(0, count)).length
    return [length(start), length(end)]
  }
  if (kind !== 'hex' || !/^[0-9a-f\s]+$/i.test(text)) return null
  let digits = 0
  let from = -1
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) <= 32) continue
    if (digits === start * 2) from = i
    if (++digits === end * 2) return [from, i + 1]
  }
  return null
}

export const formatOffset = (offset) => offset.toString(16).toUpperCase().padStart(8, '0')
export const printable = (byte) => (byte >= 0x20 && byte < 0x7f ? String.fromCharCode(byte) : '.')

function readVarint(bytes, offset) {
  let value = 0n
  for (let i = 0; i < 10 && offset + i < bytes.length; i++) {
    const byte = bytes[offset + i]
    value |= BigInt(byte & 0x7f) << BigInt(7 * i)
    if (byte < 0x80) return { value: BigInt.asUintN(64, value), size: i + 1 }
  }
  return null
}

function formatUnix(ms) {
  const date = new Date(ms)
  // 只把 1990–2100 当作时间戳，避免任意整数都显示成日期
  return ms >= 631152000000 && ms < 4102444800000 ? date.toLocaleString('zh-CN', { hour12: false }) : ''
}

/** 从 offset 起按各种类型解释；length 为选区长度，用于文本预览 */
export function interpretBytes(bytes, offset, length, little = true) {
  const rows = []
  const left = bytes.length - offset
  if (left <= 0) return rows
  const view = new DataView(bytes.buffer, bytes.byteOffset + offset, Math.min(left, 8))
  const add = (name, value) => rows.push({ name, value: String(value) })
  add('UInt8 / Int8', `${view.getUint8(0)} / ${view.getInt8(0)}`)
  if (left >= 2) add('UInt16 / Int16', `${view.getUint16(0, little)} / ${view.getInt16(0, little)}`)
  if (left >= 4) {
    add('UInt32', view.getUint32(0, little))
    add('Int32', view.getInt32(0, little))
    add('Float', Number(view.getFloat32(0, little).toPrecision(7)))
  }
  if (left >= 8) {
    add('UInt64', view.getBigUint64(0, little))
    add('Int64', view.getBigInt64(0, little))
    add('Double', view.getFloat64(0, little))
  }
  const varint = readVarint(bytes, offset)
  if (varint) {
    add(`Varint（${varint.size} 字节）`, varint.value)
    add('ZigZag', (varint.value >> 1n) ^ -(varint.value & 1n))
  }
  const seconds = left >= 4 && formatUnix(view.getUint32(0, little) * 1000)
  const millis = left >= 8 && formatUnix(Number(view.getBigUint64(0, little)))
  if (seconds) add('Unix 秒', seconds)
  if (millis) add('Unix 毫秒', millis)
  const text = new TextDecoder().decode(bytes.subarray(offset, offset + Math.min(Math.max(length, 1), 256)))
  if (length > 1) add('UTF-8', [...text].map((char) => (char < ' ' ? '·' : char)).join(''))
  return rows
}

/** 用新的单条 gRPC 帧替换第 index 条，其余帧原样保留 */
export function replaceGrpcFrame(bytes, index, frame) {
  let offset = 0
  for (let i = 0; offset + 5 <= bytes.length; i++) {
    const size = new DataView(bytes.buffer, bytes.byteOffset + offset + 1, 4).getUint32(0)
    const end = offset + 5 + size
    if (i === index) {
      const out = new Uint8Array(offset + frame.length + Math.max(0, bytes.length - end))
      out.set(bytes.subarray(0, offset))
      out.set(frame, offset)
      out.set(bytes.subarray(end), offset + frame.length)
      return out
    }
    offset = end
  }
  return frame
}
