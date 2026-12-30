import { ref, computed, watch } from 'vue'
import {
  parseHex,
  bytesToHex,
  bytesToBase64,
  base64ToBytes,
  urlEncode,
  urlDecode,
  unicodeEncode,
  unicodeDecode,
  formatJson,
  minifyJson,
  formatXml,
  minifyXml,
} from '@/utils/cryptUtils'
import { ENCODE_OP_SECTIONS } from '@/utils/codecSections'
import { toastWarning, toastError } from '@/utils/notification'
import { formatError } from '@/utils/errorMessage'

const encodeTypes = [
  { name: 'json', label: 'JSON' },
  { name: 'hex', label: 'Hex' },
  { name: 'base64', label: 'Base64' },
  { name: 'decompress', label: 'Decompress' },
  { name: 'url', label: 'URL' },
  { name: 'unicode', label: 'Unicode' },
  { name: 'xml', label: 'XML' },
  ...ENCODE_OP_SECTIONS,
]

function createPaneState() {
  return { input: '', output: '' }
}

export function useCryptEncode() {
  const encodeType = ref('json')
  const panes = ref(
    Object.fromEntries(encodeTypes.map((t) => [t.name, createPaneState()]))
  )
  const base64InputMode = ref('hex')
  const base64OutputMode = ref('hex')
  const base64OutputBytes = ref(null)
  const base64Operation = ref('decode')
  const urlComponent = ref(true)
  const unicodeAsciiOnly = ref(false)

  const currentPane = computed(() => panes.value[encodeType.value])

  const encodeInput = computed({
    get: () => currentPane.value.input,
    set: (v) => { currentPane.value.input = v },
  })

  const encodeOutput = computed({
    get: () => currentPane.value.output,
    set: (v) => {
      currentPane.value.output = v
      if (encodeType.value === 'base64') base64OutputBytes.value = null
    },
  })

  function applyBase64OutputDisplay() {
    const bytes = base64OutputBytes.value
    const pane = panes.value.base64
    if (!bytes || bytes.length === 0) {
      pane.output = ''
      return
    }
    if (base64OutputMode.value === 'hex') {
      pane.output = bytesToHex(bytes, false)
    } else {
      try {
        pane.output = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes)
      } catch {
        // A later input/output swap must not replace binary data with U+FFFD.
        base64OutputMode.value = 'hex'
        pane.output = bytesToHex(bytes, false)
        toastWarning('结果包含非 UTF-8 字节，已切换为 Hex')
      }
    }
  }

  watch(base64OutputMode, () => {
    if (encodeType.value === 'base64' && base64OutputBytes.value) {
      applyBase64OutputDisplay()
    }
  })

  const encodeInputPlaceholder = computed(() => {
    if (encodeType.value === 'base64') {
      return base64InputMode.value === 'hex' ? '输入 Hex 字节' : '输入文本或 Base64 字符串'
    }
    if (encodeType.value === 'url') return 'URL 或待编码文本'
    if (encodeType.value === 'json') return '输入 JSON 字符串'
    if (encodeType.value === 'xml') return '输入 XML 字符串'
    return '文本或 \\u4e2d 转义序列'
  })

  function readBase64InputBytes() {
    if (base64InputMode.value === 'hex') {
      return parseHex(encodeInput.value)
    }
    return new TextEncoder().encode(encodeInput.value)
  }

  function readBase64DecodeInput() {
    const source = base64InputMode.value === 'hex'
      ? new TextDecoder('utf-8', { fatal: true }).decode(parseHex(encodeInput.value))
      : encodeInput.value
    return base64ToBytes(source.replace(/-/g, '+').replace(/_/g, '/'))
  }

  const encodeBase64 = () => {
    if (!encodeInput.value) {
      toastWarning('请输入要编码的内容')
      return
    }
    try {
      const bytes = readBase64InputBytes()
      const b64 = bytesToBase64(bytes)
      base64Operation.value = 'encode'
      base64OutputBytes.value = new TextEncoder().encode(b64)
      applyBase64OutputDisplay()
    } catch (e) {
      encodeOutput.value = ''
      toastError('编码失败: ' + formatError(e))
    }
  }

  const decodeBase64 = () => {
    if (!encodeInput.value) {
      toastWarning('请输入要解码的内容')
      return
    }
    try {
      const decoded = readBase64DecodeInput()
      base64Operation.value = 'decode'
      base64OutputBytes.value = decoded
      applyBase64OutputDisplay()
    } catch (e) {
      encodeOutput.value = ''
      toastError('解码失败: ' + formatError(e))
    }
  }

  const clearEncode = () => {
    currentPane.value.input = ''
    currentPane.value.output = ''
    if (encodeType.value === 'base64') {
      base64OutputBytes.value = null
    }
  }

  const doUrlEncode = () => {
    if (!encodeInput.value) { toastWarning('请输入内容'); return }
    try { encodeOutput.value = urlEncode(encodeInput.value, urlComponent.value) }
    catch (e) { toastError('编码失败: ' + formatError(e)) }
  }

  const doUrlDecode = () => {
    if (!encodeInput.value) { toastWarning('请输入内容'); return }
    try { encodeOutput.value = urlDecode(encodeInput.value) }
    catch (e) { toastError('解码失败: ' + formatError(e)) }
  }

  const doUnicodeEncode = () => {
    if (!encodeInput.value) { toastWarning('请输入内容'); return }
    try { encodeOutput.value = unicodeEncode(encodeInput.value, unicodeAsciiOnly.value) }
    catch (e) { toastError(formatError(e)) }
  }

  const doUnicodeDecode = () => {
    if (!encodeInput.value) { toastWarning('请输入内容'); return }
    try { encodeOutput.value = unicodeDecode(encodeInput.value) }
    catch (e) { toastError('解码失败: ' + formatError(e)) }
  }

  function renderJson(pretty) {
    const text = encodeInput.value
    if (!text) { toastWarning('请输入内容'); return }
    try {
      // New WebView2 builds expose the original number token to the reviver.
      const raw = /** @type {JSON & {rawJSON?: (source: string) => unknown}} */ (JSON).rawJSON
      if (!raw) {
        encodeOutput.value = pretty ? formatJson(text) : minifyJson(text)
        return
      }
      const parsed = JSON.parse(text, (_key, value, context = null) =>
        typeof value === 'number' && context?.source ? raw(context.source) : value
      )
      encodeOutput.value = JSON.stringify(parsed, null, pretty ? 2 : 0)
    } catch (e) {
      encodeOutput.value = ''
      toastError((pretty ? 'JSON 格式化失败: ' : 'JSON 压缩失败: ') + formatError(e))
    }
  }

  const doJsonFormat = () => renderJson(true)
  const doJsonMinify = () => renderJson(false)

  const doXmlFormat = () => {
    if (!encodeInput.value) { toastWarning('请输入内容'); return }
    try { encodeOutput.value = formatXml(encodeInput.value) }
    catch (e) { toastError('XML 格式化失败: ' + formatError(e)) }
  }

  const doXmlMinify = () => {
    if (!encodeInput.value) { toastWarning('请输入内容'); return }
    try { encodeOutput.value = minifyXml(encodeInput.value) }
    catch (e) { toastError('XML 压缩失败: ' + formatError(e)) }
  }

  const swapEncode = () => {
    const pane = currentPane.value
    const t = pane.input
    pane.input = pane.output
    pane.output = t
    if (encodeType.value === 'base64') {
      base64OutputBytes.value = null
      const nextInputMode = base64OutputMode.value
      base64OutputMode.value = base64InputMode.value
      base64InputMode.value = nextInputMode
    }
  }

  return {
    base64OutputBytes,
    base64Operation,
    encodeTypes,
    encodeType,
    encodeInput,
    encodeOutput,
    base64InputMode,
    base64OutputMode,
    urlComponent,
    unicodeAsciiOnly,
    encodeInputPlaceholder,
    encodeBase64,
    decodeBase64,
    clearEncode,
    doUrlEncode,
    doUrlDecode,
    doUnicodeEncode,
    doUnicodeDecode,
    doJsonFormat,
    doJsonMinify,
    doXmlFormat,
    doXmlMinify,
    swapEncode,
  }
}
