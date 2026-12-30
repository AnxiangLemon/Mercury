import { ref, computed, watch, onUnmounted } from 'vue'
import * as Native from '../desktop/api.js'
import { parseHex, bytesToHex } from '@/utils/cryptUtils'
import { reportOperationError } from '@/utils/notification'

const HMAC_ALGOS = [
  { key: 'md5', algo: 'HMAC-MD5' },
  { key: 'sha1', algo: 'HMAC-SHA1' },
  { key: 'sha256', algo: 'HMAC-SHA256' },
  { key: 'sha384', algo: 'HMAC-SHA384' },
  { key: 'sha512', algo: 'HMAC-SHA512' },
  { key: 'sm3', algo: 'HMAC-SM3' },
]

export function useCryptHmac() {
  const hmacKey = ref('')
  const hmacData = ref('')
  const hmacKeyMode = ref('hex')
  const hmacInputMode = ref('hex')
  const hmacValues = ref({})

  const hmacResults = computed(() =>
    HMAC_ALGOS.map(({ key, algo }) => ({
      key,
      algo,
      value: hmacValues.value[key] || '',
    }))
  )

  const normalizedInput = (text, mode) => (mode === 'hex' ? bytesToHex(parseHex(text)) : text)

  let hmacTimer = null
  let hmacRun = 0
  async function computeAllHmac(run) {
    try {
      const raw = await Native.ComputeHmac(
        normalizedInput(hmacKey.value, hmacKeyMode.value), hmacKeyMode.value,
        normalizedInput(hmacData.value, hmacInputMode.value), hmacInputMode.value
      )
      if (run === hmacRun) hmacValues.value = raw
    } catch (e) {
      if (run !== hmacRun) return
      hmacValues.value = {}
      reportOperationError('HMAC 计算', e)
    }
  }

  watch([hmacKey, hmacData, hmacKeyMode, hmacInputMode], () => {
    clearTimeout(hmacTimer)
    const run = ++hmacRun
    hmacValues.value = {}
    if (hmacKey.value && hmacData.value) hmacTimer = setTimeout(() => computeAllHmac(run), 200)
  }, { flush: 'sync' })

  onUnmounted(() => {
    ++hmacRun
    clearTimeout(hmacTimer)
  })

  return {
    hmacKey,
    hmacData,
    hmacKeyMode,
    hmacInputMode,
    hmacResults,
  }
}
