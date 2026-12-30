import { ref, computed, watch, onMounted, onUnmounted, shallowRef } from 'vue'
import * as Native from '../desktop/api.js'
import { Events } from '../desktop/runtime.js'
import { registerFileDropHandler } from '@/composables/useAppFileDrop'
import { showNotification, toastInfo, toastWarning, reportOperationError } from '@/utils/notification'
import { STATUS_TYPE } from '@/composables/appStatus'
import { useCryptCommon } from '@/composables/useCryptCommon'
import { formatFileSize } from '@/utils/cryptUtils'

const WORKER_THRESHOLD = 64 * 1024
const MAX_MATCHES = 1000
const DISPLAY_MATCHES = 1000
const DEBOUNCE_MS = 700
const WORKER_TIMEOUT_MS = 8000 // Worker 无响应时终止当前匹配

function buildFlags(flagState) {
  let s = ''
  if (flagState.g) s += 'g'
  if (flagState.i) s += 'i'
  if (flagState.m) s += 'm'
  if (flagState.s) s += 's'
  if (flagState.u) s += 'u'
  if (flagState.y) s += 'y'
  return s
}

function runMatchSync(pattern, flags, text, maxMatches) {
  const raw = (flags || '').replace(/[^gimsuy]/g, '')
  const global = raw.includes('g')
  const flagSet = new Set(raw.split('').filter(Boolean))
  flagSet.add('g') // matchAll 需要 g；非全局时只取第一条
  const re = new RegExp(pattern, [...flagSet].join(''))
  const matches = []
  // matchAll advances empty matches by a full code point in Unicode mode.
  for (const m of text.matchAll(re)) {
    if (matches.length >= maxMatches) return { matches, truncated: true, matchCount: matches.length }
    matches.push({
      index: m.index,
      length: m[0].length,
      match: m[0],
      groups: m.slice(1).map((g) => (g == null ? '' : String(g))),
    })
    if (!global) break
  }
  return { matches, truncated: false, matchCount: matches.length }
}

export function useCryptRegex() {
  const { copyValue } = useCryptCommon()

  const pattern = ref('')
  const testText = ref('')
  const flags = ref({ g: true, i: false, m: true, s: false, u: false, y: false })
  const replaceTo = ref('')

  /** @type {import('vue').ShallowRef<{ index: number, length: number, match: string, groups: string[] }[]>} */
  const matches = shallowRef([])
  const matchCount = ref(0)
  const truncated = ref(false)
  const errorMsg = ref('')
  const matching = ref(false)
  const fileLabel = ref('')
  const filePath = ref('')
  const fileSize = ref(0)
  const fileScanned = ref(0)
  const fileScanPercent = ref(0)
  const fileMode = ref(false)
  const fileUnicode = ref(true)
  const fileEngine = ref('')
  const fileWarning = ref('')
  const fileExporting = ref(false)

  let worker = null
  let reqId = 0
  let fileJob = ''
  let timer = null
  let fileTimer = null
  let workerTimer = null // Worker 超时安全阀
  let unregisterDrop = null
  let unsubFileProgress = null
  let unsubFileDone = null

  const flagString = computed(() => buildFlags(fileMode.value
    ? { ...flags.value, u: fileUnicode.value }
    : flags.value))
  // Older native clients pass no u flag and still expect Unicode. Only
  // an explicit request for byte matching sends b to the file scanner.
  const fileFlags = computed(() => flagString.value + (fileUnicode.value ? '' : 'b'))

  const displayMatches = computed(() => matches.value.slice(0, DISPLAY_MATCHES))

  const groupCount = computed(() => {
    let max = 0
    for (const m of matches.value) {
      if (m.groups?.length > max) max = m.groups.length
    }
    return max
  })

  const statusText = computed(() => {
    if (errorMsg.value) return errorMsg.value
    if (matching.value) return '匹配中…'
    if (fileMode.value && filePath.value && !pattern.value) return '文件已选择，输入正则表达式开始后端扫描'
    if (!pattern.value) return '输入正则表达式开始匹配'
    if (matchCount.value === 0) return '无匹配'
    if (truncated.value || matchCount.value > DISPLAY_MATCHES) {
      const total = fileMode.value ? matchCount.value : '超过 ' + matchCount.value
      return `匹配 ${total} 处，仅显示前 ${displayMatches.value.length} 条`
    }
    return `匹配 ${matchCount.value} 处`
  })

  function killWorker() {
    if (workerTimer) {
      clearTimeout(workerTimer)
      workerTimer = null
    }
    if (worker) {
      worker.terminate()
      worker = null
    }
  }

  function ensureWorker() {
    if (worker) return worker
    worker = new Worker(new URL('../workers/regexMatchWorker.js', import.meta.url), {
      type: 'module',
    })
    worker.onmessage = (event) => {
      const data = event.data || {}
      if (data.id !== reqId || fileMode.value) return
      clearTimeout(workerTimer)
      workerTimer = null
      matching.value = false
      if (!data.ok) {
        errorMsg.value = data.error || '正则无效'
        matches.value = []
        matchCount.value = 0
        truncated.value = false
        return
      }
      errorMsg.value = ''
      matches.value = data.matches || []
      matchCount.value = data.matchCount || 0
      truncated.value = !!data.truncated
      if (data.timeout) {
        toastWarning('正则匹配超时，已截断结果')
      }
    }
    worker.onerror = (e) => {
      if (e.currentTarget !== worker || fileMode.value) return
      clearTimeout(workerTimer)
      workerTimer = null
      matching.value = false
      errorMsg.value = e?.message || 'Worker 错误'
    }
    return worker
  }

  function applyResult(result) {
    matching.value = false
    errorMsg.value = ''
    matches.value = result.matches || []
    matchCount.value = result.matchCount || 0
    truncated.value = !!result.truncated
  }

  function runMatch() {
    clearTimeout(timer)
    if (fileMode.value) return
    const p = pattern.value
    const text = testText.value
    if (!p) {
      matches.value = []
      matchCount.value = 0
      truncated.value = false
      errorMsg.value = ''
      matching.value = false
      return
    }

    const id = ++reqId
    matching.value = true
    const flagsStr = flagString.value

    try {
      if (text.length >= WORKER_THRESHOLD) {
        ensureWorker().postMessage({
          id,
          pattern: p,
          flags: flagsStr,
          text,
          maxMatches: MAX_MATCHES,
        })
        // 安全阀：超时后强制终止 Worker（防止 ReDoS 卡死单次 exec）
        clearTimeout(workerTimer)
        workerTimer = setTimeout(() => {
          if (matching.value && reqId === id) {
            killWorker()
            matching.value = false
            errorMsg.value = '正则匹配超时（可能存在灾难性回溯）'
            matches.value = []
            matchCount.value = 0
            truncated.value = false
          }
        }, WORKER_TIMEOUT_MS)
        return
      }
      const result = runMatchSync(p, flagsStr, text, MAX_MATCHES)
      if (id !== reqId) return
      applyResult(result)
    } catch (err) {
      if (id !== reqId) return
      matching.value = false
      errorMsg.value = err?.message || String(err)
      matches.value = []
      matchCount.value = 0
      truncated.value = false
    }
  }

  function scheduleMatch() {
    clearTimeout(timer)
    reqId++
    killWorker()
    resetMatches()
    matching.value = false
    if (pattern.value) timer = setTimeout(runMatch, DEBOUNCE_MS)
  }

  function resetMatches() {
    matches.value = []
    matchCount.value = 0
    truncated.value = false
    errorMsg.value = ''
  }

  async function startFileScanNow() {
    if (!fileMode.value || !filePath.value) return
    if (!pattern.value) {
      resetMatches()
      matching.value = false
      return
    }
    const jobId = crypto.randomUUID()
    fileJob = jobId
    try {
      matching.value = true
      errorMsg.value = ''
      matches.value = []
      matchCount.value = 0
      truncated.value = false
      fileScanPercent.value = 0
      fileScanned.value = 0
      fileEngine.value = 'Rust regex'
      await Native.StartRegexFileScan(filePath.value, pattern.value, fileFlags.value, jobId)
    } catch (e) {
      if (fileJob !== jobId) return
      fileJob = ''
      matching.value = false
      errorMsg.value = e?.message || String(e)
      reportOperationError('文件正则扫描', e, { fallback: '文件正则扫描失败' })
    }
  }

  function stopFileScan() {
    clearTimeout(fileTimer)
    if (fileJob) {
      void Native.CancelRegexFileScan(fileJob).catch(e => reportOperationError('取消文件扫描', e))
      fileJob = ''
    }
    matching.value = false
  }

  function scheduleFileScan() {
    stopFileScan()
    resetMatches()
    if (pattern.value) fileTimer = setTimeout(startFileScanNow, DEBOUNCE_MS)
  }

  watch([pattern, flags, fileUnicode], () => {
    if (fileMode.value && filePath.value) scheduleFileScan()
    else scheduleMatch()
  }, { deep: true, flush: 'sync' })

  watch(testText, () => {
    if (fileMode.value) {
      stopFileScan()
      fileMode.value = false
      filePath.value = ''
      fileLabel.value = ''
      fileSize.value = 0
      fileScanned.value = 0
      fileScanPercent.value = 0
      fileEngine.value = ''
      fileWarning.value = ''
    }
    scheduleMatch()
  }, { flush: 'sync' })

  async function loadTextFromPath(path) {
    if (!path) return
    clearTimeout(timer)
    reqId++
    killWorker()
    stopFileScan()
    fileMode.value = true
    filePath.value = path
    fileWarning.value = ''
    fileLabel.value = path.split(/[/\\]/).pop() || path
    fileSize.value = 0
    fileScanned.value = 0
    fileScanPercent.value = 0
    fileEngine.value = 'Rust regex'
    resetMatches()
    showNotification({
      message: `已选择 ${fileLabel.value}，将使用后端流式扫描`,
      type: STATUS_TYPE.SUCCESS,
    })
    await startFileScanNow()
  }

  async function pickFile() {
    try {
      const path = await Native.SelectTextFile()
      if (!path) return
      await loadTextFromPath(path)
    } catch (e) {
      reportOperationError('选择文件', e)
    }
  }

  function clearAll() {
    stopFileScan()
    clearTimeout(timer)
    reqId++
    killWorker()
    pattern.value = ''
    testText.value = ''
    replaceTo.value = ''
    fileLabel.value = ''
    filePath.value = ''
    fileSize.value = 0
    fileScanned.value = 0
    fileScanPercent.value = 0
    fileMode.value = false
    fileEngine.value = ''
    fileWarning.value = ''
    resetMatches()
  }

  function joinMatches(selector) {
    const lines = []
    for (const m of matches.value) {
      const v = selector(m)
      if (v == null) continue
      lines.push(v)
    }
    return lines.join('\n')
  }

  async function copyAllMatches() {
    if (!matches.value.length) {
      toastWarning('没有可复制的匹配')
      return
    }
    await copyValue(joinMatches((m) => m.match))
  }

  async function exportAllFileMatches() {
    if (!fileMode.value || !filePath.value) {
      toastWarning('请先选择文件')
      return
    }
    if (!pattern.value) {
      toastWarning('请输入正则表达式')
      return
    }
    try {
      fileExporting.value = true
      const [path, expression, options] = [filePath.value, pattern.value, fileFlags.value]
      const baseName = (fileLabel.value || 'regex-matches').replace(/[\\/:*?"<>|]+/g, '_')
      const outPath = await Native.SelectRegexExportFile(`${baseName}.matches.csv`)
      if (!outPath) return
      const msg = await Native.ExportRegexFileMatchesToPath(path, expression, options, outPath)
      showNotification({ message: msg || '已导出全部匹配', type: STATUS_TYPE.SUCCESS })
    } catch (e) {
      reportOperationError('导出全部匹配', e, { fallback: '导出失败' })
    } finally {
      fileExporting.value = false
    }
  }

  async function copyAllGroup(groupIndex) {
    // groupIndex: 1-based
    if (!matches.value.length) {
      toastWarning('没有可复制的捕获组')
      return
    }
    const text = joinMatches((m) => {
      const g = m.groups?.[groupIndex - 1]
      return g == null ? '' : g
    })
    if (!text && !matches.value.some((m) => m.groups?.[groupIndex - 1])) {
      toastWarning(`没有捕获组 ${groupIndex}`)
      return
    }
    await copyValue(text)
  }

  async function copyOneMatch(m) {
    if (!m?.match) return
    await copyValue(m.match)
  }

  const replacePreview = computed(() => {
    if (fileMode.value || !pattern.value || !testText.value) return ''
    try {
      const re = new RegExp(pattern.value, flagString.value)
      // 大文本只预览前 200KB，避免卡顿
      const clipped = testText.value.length > 200 * 1024
      const src = clipped ? testText.value.slice(0, 200 * 1024) : testText.value
      const out = src.replace(re, replaceTo.value)
      if (clipped) {
        return `${out}\n\n…（预览仅前 200KB）`
      }
      return out
    } catch {
      return ''
    }
  })

  async function copyReplacePreview() {
    if (!replacePreview.value) {
      toastWarning('没有可复制的替换结果')
      return
    }
    await copyValue(replacePreview.value)
  }

  function cancelFileScan() {
    stopFileScan()
    resetMatches()
    toastInfo('已取消文件扫描')
  }

  const fileScanText = computed(() => {
    if (!fileMode.value || !filePath.value) return ''
    const size = fileSize.value > 0 ? formatFileSize(fileSize.value) : ''
    const scanned = fileScanned.value > 0 ? formatFileSize(fileScanned.value) : ''
    if (matching.value) return `${Math.round(fileScanPercent.value)}%${scanned && size ? ` · ${scanned} / ${size}` : ''}`
    return size ? `文件模式 · ${size}` : '文件模式'
  })

  function onFileProgress(p) {
    if (!fileJob || p?.jobId !== fileJob || p.path !== filePath.value) return
    fileWarning.value = p.warning || ''
    fileSize.value = p.total || fileSize.value
    fileScanned.value = p.scanned || fileScanned.value
    fileScanPercent.value = Math.min(100, Math.max(0, p.percent || 0))
    matchCount.value = p.matchCount || matchCount.value
    truncated.value = !!p.truncated
  }

  function onFileDone(r) {
    if (!fileJob || r?.jobId !== fileJob || r.path !== filePath.value) return
    fileJob = ''
    matching.value = false
    fileWarning.value = r.warning || ''
    fileSize.value = r.size || fileSize.value
    fileScanPercent.value = r.cancelled ? fileScanPercent.value : 100
    fileEngine.value = r.engine || fileEngine.value
    if (r.cancelled) {
      toastInfo('已取消文件扫描')
      return
    }
    if (r.error) {
      errorMsg.value = r.error
      matches.value = []
      matchCount.value = 0
      truncated.value = false
      return
    }
    errorMsg.value = ''
    matches.value = r.matches || []
    matchCount.value = r.matchCount || matches.value.length
    truncated.value = !!r.truncated
  }

  onMounted(() => {
    unsubFileProgress = Events.On('regex-file-progress', ({ data }) => onFileProgress(data))
    unsubFileDone = Events.On('regex-file-done', ({ data }) => onFileDone(data))
    unregisterDrop = registerFileDropHandler((x, y, paths) => {
      if (!paths?.length) return false
      const els = document.elementsFromPoint(x, y)
      const hit = els.some((el) => el?.closest?.('[data-regex-drop]'))
      if (!hit) return false
      void loadTextFromPath(paths[0])
      return true
    })
    scheduleMatch()
  })

  onUnmounted(() => {
    clearTimeout(timer)
    clearTimeout(fileTimer)
    unregisterDrop?.()
    unsubFileProgress?.()
    unsubFileDone?.()
    stopFileScan()
    killWorker()
  })

  return {
    pattern,
    testText,
    flags,
    replaceTo,
    matches,
    displayMatches,
    matchCount,
    truncated,
    errorMsg,
    matching,
    fileLabel,
    filePath,
    fileMode,
    fileUnicode,
    fileWarning,
    fileScanText,
    fileScanPercent,
    fileExporting,
    groupCount,
    statusText,
    flagString,
    replacePreview,
    pickFile,
    clearAll,
    copyAllMatches,
    exportAllFileMatches,
    copyAllGroup,
    copyOneMatch,
    copyReplacePreview,
    cancelFileScan,
    runMatch,
  }
}
