import { computed, getCurrentScope, onScopeDispose, ref, watch } from 'vue'
import * as Native from '../desktop/api.js'
import { analysisDefinition, analysisDraft, cloneAnalysis, normalizeAnalysisStep } from '@/utils/analysisScheme'

// New operations (especially extensions, key generation and expensive derivations)
// must be explicitly reviewed before they can run while the user is typing.
const previewOps = new Set([
  'base64_decode', 'base64_encode', 'hex_decode', 'hex_encode', 'utf8_decode',
  'decompress', 'protobuf', 'protobuf_encode', 'url_decode', 'url_encode', 'json_get',
  'slice', 'reverse', 'grpc_frame', 'grpc_unframe', 'msgpack_decode', 'msgpack_encode',
  'cbor_decode', 'cbor_encode', 'hash',
])
const maxPreviewBytes = 256 * 1024

export function useAnalysisWorkspace(api = Native) {
  const schemes = ref([])
  const draft = ref(analysisDraft())
  const input = ref('')
  const source = ref('可直接粘贴输入，或从 Data 取入')
  const ready = ref(false)
  const loadError = ref('')
  const error = ref('')
  const runError = ref('')
  const saving = ref(false)
  const running = ref(false)
  const autoRun = ref(false)
  const previewing = ref(false)
  const autoPauseReason = computed(() => {
    if (!autoRun.value) return ''
    if (input.value.length > maxPreviewBytes || new TextEncoder().encode(input.value).length > maxPreviewBytes) {
      return '输入超过 256 KiB，请手动运行'
    }
    const index = draft.value.steps.findIndex(step => !previewOps.has(step.op))
    return index < 0 ? '' : `第 ${index + 1} 步仅支持手动运行`
  })
  /** @type {import('vue').Ref<import('../desktop/types').RunResult | null>} */
  const result = ref(null)
  const selectedResult = ref(-1)
  const runSnapshot = ref(null)
  let loadPromise = null
  const savedDraft = ref(JSON.stringify(draft.value))

  const dirty = computed(() => JSON.stringify(draft.value) !== savedDraft.value)
  const definition = computed(() => analysisDefinition(draft.value))
  const resultStale = computed(() => !!runSnapshot.value && (
    runSnapshot.value.definition !== definition.value || runSnapshot.value.input !== input.value
  ))
  const output = computed(() => !resultStale.value && result.value?.success ? result.value.output : null)
  const baselineMatches = computed(() => !!draft.value.baseline && draft.value.baseline.signature === definition.value)
  const selectedStep = computed(() => result.value?.steps?.[selectedResult.value] || null)

  async function load() {
    if (ready.value) return true
    if (loadPromise) return loadPromise
    loadError.value = ''
    loadPromise = (async () => {
      try {
        const raw = await api.LoadAnalysisSchemes()
        const stored = raw ? JSON.parse(raw) : { version: 1, schemes: [] }
        if (stored.version !== 1 || !Array.isArray(stored.schemes)) throw new Error('分析方案文件格式错误')
        schemes.value = stored.schemes
        ready.value = true
        return true
      } catch (e) {
        loadError.value = String(e?.message || e)
        return false
      } finally {
        loadPromise = null
      }
    })()
    return loadPromise
  }

  function resetResult() {
    result.value = null
    runSnapshot.value = null
    selectedResult.value = -1
    error.value = ''
  }

  function selectScheme(id = '') {
    if (running.value || saving.value) return
    const scheme = schemes.value.find(item => item.id === id)
    draft.value = scheme ? { ...analysisDraft(), ...cloneAnalysis(scheme) } : analysisDraft()
    draft.value.steps = draft.value.steps.map(normalizeAnalysisStep)
    savedDraft.value = JSON.stringify(draft.value)
    resetResult()
    schedulePreview()
  }

  function acceptSource(snapshot) {
    if (running.value || !snapshot) return
    input.value = snapshot.text
    source.value = snapshot.label
  }

  async function save({ copy = false, baseline = undefined } = {}) {
    if (saving.value || running.value) return false
    error.value = ''
    if (!ready.value) { error.value = '请先成功加载分析方案，避免覆盖已有文件'; return false }
    if (!draft.value.name.trim()) { error.value = '请给分析方案起一个名字'; return false }
    if (!draft.value.steps.length) { error.value = '请至少添加一个处理步骤'; return false }
    saving.value = true
    // Capture the exact saved revision; edits made while a request is in flight stay dirty.
    const beforeSave = JSON.stringify(draft.value)
    const scheme = cloneAnalysis(draft.value)
    scheme.id = copy || !scheme.id ? crypto.randomUUID() : scheme.id
    scheme.name = scheme.name.trim()
    scheme.steps = scheme.steps.map(normalizeAnalysisStep)
    scheme.updatedAt = Date.now()
    if (baseline !== undefined) scheme.baseline = cloneAnalysis(baseline)
    const next = schemes.value.filter(item => item.id !== scheme.id).concat(scheme)
    try {
      await api.SaveAnalysisSchemes(JSON.stringify({ version: 1, schemes: next }))
      schemes.value = next
      if (JSON.stringify(draft.value) === beforeSave) {
        draft.value = cloneAnalysis(scheme)
      } else {
        draft.value.id = scheme.id
        draft.value.updatedAt = scheme.updatedAt
        if (baseline !== undefined) draft.value.baseline = cloneAnalysis(baseline)
      }
      savedDraft.value = JSON.stringify(scheme)
      return true
    } catch (e) {
      error.value = String(e?.message || e)
      return false
    } finally {
      saving.value = false
    }
  }

  async function remove() {
    if (!draft.value.id || !ready.value || saving.value || running.value) return false
    saving.value = true
    error.value = ''
    const id = draft.value.id
    const next = schemes.value.filter(item => item.id !== id)
    try {
      await api.SaveAnalysisSchemes(JSON.stringify({ version: 1, schemes: next }))
      schemes.value = next
      saving.value = false
      selectScheme()
      return true
    } catch (e) {
      error.value = String(e?.message || e)
      return false
    } finally {
      saving.value = false
    }
  }

  // Never overlap native preview jobs. Keep just the last edit when the bridge
  // takes longer than the debounce delay, and discard late results and errors.
  let panelActive = false
  let revision = 0
  let previewTimer
  let previewDue = false

  function cancelPreview() {
    clearTimeout(previewTimer)
    revision++
    previewDue = false
    runError.value = ''
  }

  function canPreview() {
    return panelActive && autoRun.value && input.value.length && draft.value.steps.length &&
      !autoPauseReason.value && !running.value && (!result.value || resultStale.value)
  }

  function schedulePreview() {
    cancelPreview()
    if (!canPreview()) return
    previewTimer = setTimeout(() => {
      previewDue = true
      startDuePreview()
    }, 350)
  }

  function startDuePreview() {
    if (!previewDue || previewing.value || saving.value || !canPreview()) return
    previewDue = false
    void execute(true)
  }

  function setPanelActive(active) {
    if (panelActive === active) return
    panelActive = active
    schedulePreview()
  }

  watch([input, definition, autoRun], schedulePreview)
  watch([previewing, saving, running], startDuePreview)
  if (getCurrentScope()) onScopeDispose(cancelPreview)

  async function run() {
    if (running.value || saving.value || previewing.value) return
    cancelPreview()
    resetResult()
    if (!input.value.length) { runError.value = '请输入待分析数据'; return }
    if (!draft.value.steps.length) { runError.value = '请至少添加一个处理步骤'; return }
    await execute(false)
  }

  async function execute(automatic) {
    const ticket = revision
    const snapshot = { input: input.value, definition: definition.value, source: source.value, createdAt: Date.now() }
    const kind = draft.value.inputKind
    const steps = JSON.stringify(draft.value.steps.map(normalizeAnalysisStep))
    const pending = automatic ? previewing : running
    const stillCurrent = () => !automatic || (ticket === revision && autoRun.value &&
      snapshot.definition === definition.value && snapshot.input === input.value)
    pending.value = true
    try {
      const response = await api.RunAnalysis(snapshot.input, kind, steps)
      if (!stillCurrent()) return
      runSnapshot.value = snapshot
      result.value = response
      selectedResult.value = Math.max(0, (response.steps?.length || 1) - 1)
    } catch (e) {
      if (!stillCurrent()) return
      runError.value = String(e?.message || e)
    } finally {
      pending.value = false
    }
  }

  async function setBaseline() {
    if (!output.value) return false
    return save({ baseline: { ...cloneAnalysis(output.value), createdAt: Date.now(), signature: definition.value } })
  }

  return {
    schemes, draft, input, source, ready, loadError, error, saving, running, result, selectedResult,
    autoRun, previewing, autoPauseReason, runError, setPanelActive,
    runSnapshot, dirty, resultStale, output, baselineMatches, selectedStep,
    load, selectScheme, acceptSource, save, remove, run, setBaseline,
  }
}
