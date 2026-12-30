import * as Native from '../desktop/api.js'
import { hexToBytesStrict, decodeCharsets, sanitizeText } from '@/utils/charsetDecode'
import { setAppStatusFromNotify, STATUS_TYPE } from '@/composables/appStatus'
import { DATA_MENU_ITEMS } from '@/services/dataMenuRegistry'
import { runLocalExtensionAction } from '@/services/localExtensions'

const menuHandlers = {}

function registerMenuHandler(event, handler) {
  menuHandlers[event] = handler
}

export const triggerMenuEvent = async (item, data) => {
  if (item.extensionID) {
    return runLocalExtensionAction(item.extensionID, item.actionID, data, item.options)
  }
  const event = item.id
  if (menuHandlers[event]) {
    return await menuHandlers[event](data)
  }
  throw new Error(`未找到菜单事件: ${event}`)
}

const handleUpPb = async (inputData) => {
  const startTime = performance.now()
  const result = await Native.UnPbByHex(inputData)
  const duration = (performance.now() - startTime).toFixed(2)
  const jsonStr = typeof result === 'string' ? result : result?.json
  const text = typeof result === 'string' ? '' : String(result?.text || '')
  const parsedData = JSON.parse(jsonStr)
  const mappedResult = parsedData.map((node) => handleTreeLevel(node, 1))

  setAppStatusFromNotify('解析成功', `耗时 ${duration}ms`, STATUS_TYPE.SUCCESS)
  return { nodes: mappedResult, text, duration }
}

const handleTreeLevel = (node, level) => {
  node.level = level
  if (node.children) {
    node.children = node.children.map((child) => handleTreeLevel(child, level + 1))
  }
  return node
}

const formatHex = async (inputData) => Native.FormatHex(inputData)

const joinToOneLine = async (input) => input.replace(/\r?\n|\r/g, ' ').replace(/\s+/g, '')

const hexToUtf8String = async (hexString) => {
  const cleanedHexString = hexString.replace(/\s+/g, '')
  if (!cleanedHexString) {
    throw new Error('Hex 为空')
  }
  if (cleanedHexString.length % 2 !== 0) {
    throw new Error('Hex 长度必须为偶数')
  }
  if (!/^[0-9a-fA-F]+$/.test(cleanedHexString)) {
    throw new Error('包含非 Hex 字符')
  }
  const bytes = cleanedHexString.match(/.{1,2}/g).map((byte) => parseInt(byte, 16))
  return new TextDecoder('utf-8', { fatal: false }).decode(new Uint8Array(bytes))
}

const hexDecodeCharsets = async (inputData) => {
  const bytes = hexToBytesStrict(inputData)
  const results = decodeCharsets(bytes)
  const rows = results.map((r) => {
    const text = sanitizeText(r.text)
    const name = r.recommended ? `${r.label}（推荐）` : r.label
    return {
      name,
      rawValue: text,
      value: text,
      hex: '',
      line: `${name} ${text}`,
    }
  })
  return {
    title: '字符集解码',
    subtitle: `共 ${bytes.length} 字节 · 点击行复制`,
    rows,
  }
}

/** \x41\x42 / 0x41 0x42 / 41 42 → 纯 Hex */
const escapedToHex = (input) => {
  let s = String(input ?? '').replace(/\s+/g, '')
  s = s.replace(/\\x/gi, '')
  s = s.replace(/0x/gi, '')
  s = s.replace(/,/g, '')
  if (!s) throw new Error('转义串为空')
  if (!/^[0-9a-fA-F]+$/.test(s)) throw new Error('包含非 Hex 字符（支持 \\x41、0x41、41，逗号/空格分隔）')
  if (s.length % 2 !== 0) throw new Error('Hex 长度必须为偶数')
  return s
}

/** 纯 Hex → \x41\x42 转义串 */
const hexToEscaped = (input) => {
  const cleaned = String(input ?? '').replace(/\s+/g, '')
  if (!cleaned) throw new Error('Hex 为空')
  if (!/^[0-9a-fA-F]+$/.test(cleaned)) throw new Error('包含非 Hex 字符')
  if (cleaned.length % 2 !== 0) throw new Error('Hex 长度必须为偶数')
  return cleaned.match(/.{1,2}/g).map((b) => '\\x' + b.toUpperCase()).join('')
}

const Compress = async (inputData) => Native.Compress(inputData)

const tryDecompress = async (inputData) => Native.TryDecompressHex(inputData)

/** 拼成单行，避免弹窗多列换行 */
function mapInspectRows(rows) {
  return (rows ?? []).map((row) => {
    const name = String(row?.name ?? '').trim()
    const value = String(row?.value ?? '').trim()
    const hex = String(row?.hex ?? '').trim()
    const line = hex ? `${name} ${value} (${hex})` : `${name} ${value}`.trim()
    return {
      name,
      rawValue: value,
      value,
      hex,
      line,
    }
  })
}

const interpretHex = async (inputData) => {
  const result = await Native.InterpretHex(inputData)
  return {
    title: '数值解释',
    subtitle: result?.hexPreview ? `选中数据：${result.hexPreview}` : '',
    rows: mapInspectRows(result?.rows),
  }
}

const calcChecksums = async (inputData) => {
  const result = await Native.CalcChecksumsHex(inputData)
  return {
    title: '校验计算',
    subtitle: '',
    rows: mapInspectRows(result?.rows),
  }
}

const varintDecode = async (inputData) => Native.VarintDecode(inputData)

const varintEncode = async (inputData) => Native.VarintEncode(inputData)

const HANDLER_MAP = {
  [DATA_MENU_ITEMS.unpb.id]: handleUpPb,
  [DATA_MENU_ITEMS.hexFormat.id]: formatHex,
  [DATA_MENU_ITEMS.hexChecksums.id]: calcChecksums,
  [DATA_MENU_ITEMS.toOneLine.id]: joinToOneLine,
  [DATA_MENU_ITEMS.hexInterpret.id]: interpretHex,
  [DATA_MENU_ITEMS.hex2str.id]: hexToUtf8String,
  [DATA_MENU_ITEMS.hexDecodeText.id]: hexDecodeCharsets,
  [DATA_MENU_ITEMS.escapedToHex.id]: escapedToHex,
  [DATA_MENU_ITEMS.hexToEscaped.id]: hexToEscaped,
  [DATA_MENU_ITEMS.compress.id]: Compress,
  [DATA_MENU_ITEMS.tryDecompress.id]: tryDecompress,
  [DATA_MENU_ITEMS.varintDecode.id]: varintDecode,
  [DATA_MENU_ITEMS.varintEncode.id]: varintEncode,
}

for (const [action, handler] of Object.entries(HANDLER_MAP)) {
  registerMenuHandler(action, handler)
}
