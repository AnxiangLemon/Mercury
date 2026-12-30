import { computed, ref, watch } from 'vue'
import * as Native from '../desktop/api.js'
import { parseHexInput, payloadBytes, formatHexBytes } from '@/utils/codecBytes'

export function useCodecBytes(mode, decompress = Native.TryDecompressHex) {
  const input = ref('')
  const inputKind = ref('hex')
  const outputFormat = ref('hex')
  const bytes = ref(null)
  const loading = ref(false)
  const error = ref('')
  const summary = ref('')
  let generation = 0
  const formats = computed(() => [
    { value: 'hex', label: 'Hex' },
    ...(mode === 'hex' ? [
      { value: 'spaced', label: '12 34' }, { value: 'prefixed', label: '0x12, 0x34' },
      { value: 'escaped', label: '\\x12\\x34' }, { value: 'array', label: '[18,52]' },
    ] : []),
    { value: 'text', label: 'UTF-8 文本' },
  ])
  const canonicalHex = computed(() => bytes.value ? formatHexBytes(bytes.value) : '')
  const rendered = computed(() => {
    if (!bytes.value) return { text: '', error: '' }
    try { return { text: formatHexBytes(bytes.value, outputFormat.value), error: '' } }
    catch { return { text: '', error: '结果不是有效的 UTF-8 文本，请切换到 Hex 查看，原始字节已保留' } }
  })
  const output = computed(() => rendered.value.text)
  const displayError = computed(() => rendered.value.error)
  watch([input, inputKind], () => {
    generation++
    bytes.value = null
    error.value = ''
    summary.value = ''
    loading.value = false
  }, { flush: 'sync' })

  async function run() {
    const request = ++generation
    error.value = ''
    bytes.value = null
    summary.value = ''
    loading.value = true
    try {
      const source = inputKind.value === 'hex' ? parseHexInput(input.value) : payloadBytes({ text: input.value, kind: inputKind.value })
      if (!source.length) throw new Error('请输入待处理数据')
      if (mode === 'hex') {
        bytes.value = source
        summary.value = `${source.length} 字节`
      } else {
        const result = await decompress(formatHexBytes(source))
        if (request !== generation) return
        bytes.value = result.hex ? parseHexInput(result.hex) : new Uint8Array()
        summary.value = `${result.detected} · ${result.original} → ${result.decompressed} 字节`
      }
    } catch (e) {
      if (request === generation) error.value = String(e?.message || e)
    } finally {
      if (request === generation) loading.value = false
    }
  }

  function acceptResult(payload) {
    const value = formatHexBytes(payloadBytes(payload))
    inputKind.value = 'hex'
    input.value = value
    if (mode === 'hex') run()
  }
  return { input, inputKind, outputFormat, loading, error, summary, formats, canonicalHex, output, displayError, run, acceptResult }
}
