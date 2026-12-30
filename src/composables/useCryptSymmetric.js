import { ref, computed, watch } from 'vue'
import * as Native from '../desktop/api.js'
import { showNotification, toastWarning, reportOperationError } from '@/utils/notification'
import { STATUS_TYPE } from '@/composables/appStatus'
import { parseHexInput, formatHexBytes } from '@/utils/codecBytes'

const ALGORITHMS = [
  { value: 'AES-128', label: 'AES-128' },
  { value: 'AES-192', label: 'AES-192' },
  { value: 'AES-256', label: 'AES-256' },
  { value: 'SM4', label: 'SM4' },
  { value: 'DES', label: 'DES' },
  { value: '3DES', label: '3DES' },
]

const ALL_MODES = ['ECB', 'CBC', 'CFB', 'OFB', 'CTR', 'GCM']
const PADDINGS = [
  { value: 'pkcs7', label: 'PKCS7' },
  { value: 'zero', label: 'Zero' },
  { value: 'none', label: 'None' },
]
const OUTPUTS = [
  { value: 'hex', label: 'Hex' },
  { value: 'base64', label: 'Base64' },
  { value: 'utf8', label: 'UTF-8' },
]

function ivLength(algorithm, mode) {
  if (mode === 'GCM') return 12
  return algorithm === 'DES' || algorithm === '3DES' ? 8 : 16
}

function randomHex(len) {
  const bytes = new Uint8Array(len)
  crypto.getRandomValues(bytes)
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
}

export function useCryptSymmetric() {
  const algorithm = ref('AES-128')
  const mode = ref('CBC')
  const padding = ref('pkcs7')
  const output = ref('hex')
  const key = ref('')
  const keyKind = ref('hex')
  const iv = ref('')
  const ivKind = ref('hex')
  const aad = ref('')
  const aadKind = ref('hex')
  const tag = ref('')
  const tagKind = ref('hex')
  const data = ref('')
  const dataKind = ref('hex')
  const result = ref('')
  const resultKind = ref('hex')
  const resultValid = ref(false)
  const loading = ref(false)

  const supportsGcm = computed(() => algorithm.value.startsWith('AES') || algorithm.value === 'SM4')
  const isGcm = computed(() => mode.value === 'GCM')
  const MODES = computed(() => (supportsGcm.value ? ALL_MODES : ALL_MODES.filter((m) => m !== 'GCM')))

  const blockStreamMode = computed(() => ['CFB', 'OFB', 'CTR', 'GCM'].includes(mode.value))

  const ivHint = computed(() => {
    if (mode.value === 'ECB') return 'ECB 模式无需 IV'
    if (mode.value === 'GCM') return 'Nonce 长度：12 字节'
    return 'IV 长度：' + ivLength(algorithm.value, mode.value) + ' 字节'
  })

  const ivLabel = computed(() => (mode.value === 'GCM' ? 'Nonce' : 'IV'))

  watch(algorithm, () => {
    if (!supportsGcm.value && mode.value === 'GCM') mode.value = 'CBC'
  })

  // Native calls may finish after the user edits or clears the form.
  let revision = 0
  watch(
    [algorithm, mode, padding, output, key, keyKind, iv, ivKind, aad, aadKind, tag, tagKind, data, dataKind],
    () => {
      if (loading.value) {
        revision++
        loading.value = false
      }
    },
    { flush: 'sync' }
  )

  const normalized = (value, kind, label) => {
    if (kind !== 'hex' || !value.trim()) return value
    try {
      return formatHexBytes(parseHexInput(value))
    } catch (e) {
      throw new Error(label + ' 编码无效，' + e.message)
    }
  }
  const buildParams = (encrypt) => ({
    algorithm: algorithm.value,
    mode: mode.value,
    padding: padding.value,
    key: normalized(key.value, keyKind.value, '密钥'),
    keyKind: keyKind.value,
    iv: mode.value === 'ECB' ? '' : normalized(iv.value, ivKind.value, ivLabel.value),
    ivKind: ivKind.value,
    aad: isGcm.value ? normalized(aad.value, aadKind.value, 'AAD') : '',
    aadKind: aadKind.value,
    tag: isGcm.value && !encrypt ? normalized(tag.value, tagKind.value, 'Tag') : '',
    tagKind: tagKind.value,
    data: normalized(data.value, dataKind.value, '输入'),
    dataKind: dataKind.value,
    output: output.value,
  })

  const validate = () => {
    if (!key.value.trim()) {
      toastWarning('请输入密钥')
      return false
    }
    if (mode.value !== 'ECB' && !iv.value.trim()) {
      toastWarning(
        mode.value === 'GCM'
          ? '请输入 Nonce（12 字节）'
          : '请输入 IV（' + ivHint.value.replace('IV 长度：', '') + '）'
      )
      return false
    }
    if (!data.value.trim()) {
      toastWarning('请输入待处理数据')
      return false
    }
    return true
  }

  const execute = async (encrypt) => {
    if (loading.value || !validate()) return
    const request = ++revision
    const action = encrypt ? '加密' : '解密'
    const invoke = encrypt ? Native.SymmetricEncrypt : Native.SymmetricDecrypt
    loading.value = true
    result.value = ''
    resultValid.value = false
    try {
      const params = buildParams(encrypt)
      const res = await invoke(JSON.stringify(params))
      if (request !== revision) return
      loading.value = false
      if (encrypt && params.mode === 'GCM') {
        tag.value = res?.tag || ''
        tagKind.value = params.output === 'base64' ? 'base64' : 'hex'
      }
      result.value = res?.output ?? ''
      resultKind.value = params.output === 'utf8' ? 'text' : params.output
      resultValid.value = true
      showNotification({ message: action + '完成', type: STATUS_TYPE.SUCCESS })
    } catch (e) {
      if (request !== revision) return
      loading.value = false
      result.value = reportOperationError('对称' + action, e)
    }
  }
  const doEncrypt = () => execute(true)
  const doDecrypt = () => execute(false)

  const randomIv = () => {
    iv.value = randomHex(ivLength(algorithm.value, mode.value))
    ivKind.value = 'hex'
  }

  const swap = () => {
    if (loading.value || !resultValid.value || !result.value) return
    const input = data.value
    const inputKind = dataKind.value
    data.value = result.value
    dataKind.value = resultKind.value
    result.value = input
    resultKind.value = inputKind
    output.value = inputKind === 'text' ? 'utf8' : inputKind
  }

  const clearAll = () => {
    resultValid.value = false
    key.value = ''
    iv.value = ''
    aad.value = ''
    tag.value = ''
    data.value = ''
    result.value = ''
  }

  return {
    ALGORITHMS,
    MODES,
    PADDINGS,
    OUTPUTS,
    algorithm,
    mode,
    padding,
    output,
    key,
    keyKind,
    iv,
    ivKind,
    aad,
    aadKind,
    tag,
    tagKind,
    data,
    dataKind,
    result,
    resultKind,
    resultValid,
    loading,
    blockStreamMode,
    isGcm,
    ivHint,
    ivLabel,
    doEncrypt,
    doDecrypt,
    randomIv,
    swap,
    clearAll,
  }
}
