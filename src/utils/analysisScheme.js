export const ANALYSIS_OPERATIONS = [
  { op: 'base64_decode', label: 'Base64 解码', description: 'Base64 → 原始字节' },
  { op: 'base64_encode', label: 'Base64 编码', description: '原始字节 → Base64 文本' },
  { op: 'decompress', label: '自动解压', description: '识别 Gzip / Zlib / ZIP / Zstd / LZ4 / Deflate' },
  { op: 'protobuf', label: 'Protobuf 解析', description: '原始字节 → 字段文本，可选 schema' },
  { op: 'utf8_decode', label: 'UTF-8 解码', description: '原始字节 → UTF-8 文本' },
  { op: 'hex_encode', label: '转为 Hex 文本', description: '原始字节 → Hex 文本' },
  { op: 'hex_decode', label: 'Hex 文本解码', description: 'Hex 文本 → 原始字节' },
]

// Gzip-compressed Protobuf: field 1 = 150, field 2 = "hello".
export const ANALYSIS_EXAMPLE_INPUT = 'H4sIAAAAAAAACuOYxijEmpGak5MPAGdextUKAAAA'

/** 内置操作 + 后端算子 + 本地扩展，按组给下拉框使用 */
export function analysisCatalog(ops = []) {
  const groups = new Map([['常用', [...ANALYSIS_OPERATIONS]]])
  for (const spec of ops) {
    const item = { op: spec.id, label: spec.label, description: spec.output === 'text' ? '输出文本' : '输出字节', params: spec.params || [], spec }
    groups.set(spec.group, [...(groups.get(spec.group) || []), item])
  }
  groups.set('其他', [
    { op: 'protobuf_encode', label: 'JSON → Protobuf', description: '按 schema 把 JSON 编码为字节' },
    { op: 'extension', label: '本地扩展', description: '调用本地扩展；字节以 Hex 文本传入' },
  ])
  return [...groups].map(([label, items]) => ({ label, items }))
}

/** 扩展的 Data 操作与 Codec 工具统一成可选动作 */
export function extensionActions(extensions = []) {
  return extensions.flatMap((extension) => [
    ...(extension.dataActions || []).map((item) => ({
      key: `${extension.id}:data:${item.id}`, label: `${extension.label} · ${item.label}`, extension: extension.id, action: item.action, options: { ...item.options }, params: [],
    })),
    ...(extension.codecTools || []).flatMap((tool) => (tool.actions || []).map((item) => ({
      key: `${extension.id}:codec:${tool.id}:${item.id}`,
      label: `${extension.label} · ${tool.label} · ${item.label}`,
      extension: extension.id,
      action: item.id,
      options: {},
      params: (tool.choices || []).map((choice) => ({
        key: choice.id, label: choice.label, type: 'select', options: choice.values.map((value) => value.value), default: choice.values[0]?.value,
      })),
    }))),
  ])
}

export function defaultParams(spec) {
  return Object.fromEntries((spec?.params || []).filter((param) => param.default).map((param) => [param.key, param.default]))
}

export function extensionParams(action) {
  return { ...defaultParams(action), ...action.options, extension: action.extension, action: action.action }
}

export function analysisStep(op, spec) {
  if (op.startsWith('base64_')) return { op, params: { alphabet: 'standard' } }
  const params = defaultParams(spec)
  return Object.keys(params).length ? { op, params } : { op }
}

export function analysisLabel(op, ops = []) {
  if (op === 'protobuf_encode') return 'JSON → Protobuf'
  if (op === 'extension') return '本地扩展'
  return ANALYSIS_OPERATIONS.find(item => item.op === op)?.label || ops.find(item => item.id === op)?.label || op
}

export function analysisDefinition(scheme) {
  return JSON.stringify({ inputKind: scheme.inputKind, steps: scheme.steps.map(normalizeAnalysisStep) })
}

export function normalizeAnalysisStep(step) {
  if (step.op.startsWith('base64_')) return { op: step.op, params: { alphabet: step.params?.alphabet || 'standard' } }
  // 空参数等同未填；按键名排序，保证基准签名稳定
  const params = Object.entries(step.params || {}).filter(([, value]) => value !== '' && value != null).sort(([a], [b]) => (a < b ? -1 : 1))
  return params.length ? { op: step.op, params: Object.fromEntries(params) } : { op: step.op }
}

export function analysisDraft() {
  return { id: '', name: '', inputKind: 'hex', steps: [], notes: '', updatedAt: 0, baseline: null }
}

export function cloneAnalysis(value) {
  return JSON.parse(JSON.stringify(value))
}

/** Byte results use stable line wrapping in Diff, independent of the editor's display. */
export function analysisDiffText(value) {
  if (value.kind === 'text') return value.text
  return value.text.match(/.{1,32}/g)?.map(line => line.match(/.{2}/g).join(' ')).join('\n') || ''
}

/** Windows text clipboard cannot represent NUL; offer an explicit, lossless Hex copy. */
export function analysisClipboard(value) {
  if (value.kind === 'text' && value.text.includes('\0')) {
    return { text: Array.from(new TextEncoder().encode(value.text), byte => byte.toString(16).padStart(2, '0')).join(''), asHex: true }
  }
  return { text: value.text, asHex: false }
}

export function analysisPreview(value, limit = 16000) {
  if (!value) return ''
  const preview = value.text.slice(0, limit)
  const rendered = value.kind === 'bytes'
    ? preview.match(/.{1,32}/g)?.map(line => line.match(/.{2}/g).join(' ')).join('\n') || ''
    : preview
  return value.text.length > limit ? `${rendered}\n\n… 预览已截断，复制结果可获取完整内容` : rendered
}
