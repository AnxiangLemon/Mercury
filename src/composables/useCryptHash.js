import { ref, computed, watch, onMounted, onUnmounted } from 'vue'
import { Events } from '../desktop/runtime.js'
import * as Native from '../desktop/api.js'
import { registerFileDropHandler } from '@/composables/useAppFileDrop'
import { parseHex, bytesToHex, formatFileSize } from '@/utils/cryptUtils'
import { showNotification, toastInfo, reportOperationError } from '@/utils/notification'
import { STATUS_TYPE } from '@/composables/appStatus'

const HASH_ALGOS = [
  { key: 'md5', algo: 'MD5' },
  { key: 'sha1', algo: 'SHA-1' },
  { key: 'sha256', algo: 'SHA-256' },
  { key: 'sha384', algo: 'SHA-384' },
  { key: 'sha512', algo: 'SHA-512' },
  { key: 'sm3', algo: 'SM3' },
]

export function useCryptHash() {
  const hashInput = ref('')
  const hashInputMode = ref('hex')
  const hashValues = ref({})

  const hashResults = computed(() =>
    HASH_ALGOS.map(({ key, algo }) => ({
      key,
      algo,
      value: hashValues.value[key] || '',
    }))
  )

  let hashTimer = null
  let hashRun = 0
  let fileJob = ''
  async function computeAllHashes(text, run) {
    try {
      const hex = hashInputMode.value === 'hex'
      const raw = await Native.ComputeHashes(hex ? bytesToHex(parseHex(text)) : text, hex ? 'hex' : 'text')
      if (run === hashRun) hashValues.value = raw
    } catch (e) {
      if (run !== hashRun) return
      hashValues.value = {}
      reportOperationError('Hash 计算', e)
    }
  }

  const fileHashPath = ref('')
  const fileHashName = ref('')
  const fileHashSize = ref(-1)
  const fileHashing = ref(false)
  const fileHashPercent = ref(0)
  let unregisterDrop = null

  function resetSource() {
    clearTimeout(hashTimer)
    ++hashRun
    if (fileJob) {
      void Native.CancelFileHash(fileJob).catch(e => reportOperationError('取消文件 Hash', e))
      fileJob = ''
    }
    hashValues.value = {}
    fileHashing.value = false
    fileHashPath.value = ''
    fileHashName.value = ''
    fileHashSize.value = -1
    fileHashPercent.value = 0
  }

  watch([hashInput, hashInputMode], ([val]) => {
    // Switching the text input format alone does not change a selected file.
    if (!val && fileHashPath.value) return
    resetSource()
    const run = hashRun
    if (val) hashTimer = setTimeout(() => computeAllHashes(val, run), 200)
  }, { flush: 'sync' })

  function clearHashInput() {
    resetSource()
    hashInput.value = ''
  }

  async function hashFileByPath(path) {
    if (!path) return
    clearHashInput()
    const jobId = crypto.randomUUID()
    fileJob = jobId
    fileHashPath.value = path
    fileHashName.value = path.split(/[/\\]/).pop() || path
    fileHashPercent.value = 0
    fileHashSize.value = -1
    fileHashing.value = true
    try {
      await Native.StartFileHash(path, jobId)
    } catch (e) {
      if (fileJob !== jobId) return
      fileJob = ''
      resetSource()
      reportOperationError('文件 Hash', e, { fallback: '文件 Hash 失败' })
    }
  }

  const pickAndHashFile = async () => {
    try {
      const path = await Native.SelectHashFile()
      if (!path) return
      await hashFileByPath(path)
    } catch (e) {
      reportOperationError('文件 Hash', e, { fallback: '文件 Hash 失败' })
    }
  }

  const cancelFileHash = () => {
    if (fileJob) {
      resetSource()
      toastInfo('已取消')
    }
  }

  const onFileHashProgress = (p) => {
    if (!fileJob || p?.jobId !== fileJob) return
    fileHashPercent.value = Math.min(100, Math.round(p.percent || 0))
    if (p.total > 0) fileHashSize.value = p.total
    if (p.fileName) fileHashName.value = p.fileName
  }

  const onFileHashDone = (r) => {
    if (!fileJob || r?.jobId !== fileJob) return
    fileJob = ''
    fileHashing.value = false
    fileHashPercent.value = 0
    if (r.cancelled) {
      toastInfo('已取消')
      return
    }
    if (r.error) {
      reportOperationError('文件 Hash', r.error, { fallback: '文件 Hash 失败' })
      return
    }
    fileHashSize.value = r.size
    hashValues.value = r
    showNotification({ message: '文件 Hash 计算完成', type: STATUS_TYPE.SUCCESS })
  }

  let unsubProgress = null
  let unsubDone = null

  onMounted(() => {
    unsubProgress = Events.On('file-hash-progress', ({ data }) => onFileHashProgress(data))
    unsubDone = Events.On('file-hash-done', ({ data }) => onFileHashDone(data))
    unregisterDrop = registerFileDropHandler((x, y, paths) => {
      if (!paths?.length) return false
      const els = document.elementsFromPoint(x, y)
      const hit = els.some((el) => el?.closest?.('[data-hash-drop]'))
      if (!hit) return false
      void hashFileByPath(paths[0])
      return true
    })
  })

  onUnmounted(() => {
    resetSource()
    unregisterDrop?.()
    unsubProgress?.()
    unsubDone?.()
  })

  return {
    hashInput,
    hashInputMode,
    hashResults,
    fileHashPath,
    fileHashName,
    fileHashSize,
    fileHashing,
    fileHashPercent,
    clearHashInput,
    pickAndHashFile,
    cancelFileHash,
    formatFileSize,
  }
}
