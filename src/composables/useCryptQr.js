import { ref } from 'vue'
import * as Native from '../desktop/api.js'
import { showNotification, toastWarning, reportOperationError } from '@/utils/notification'
import { STATUS_TYPE } from '@/composables/appStatus'

const ECC_LEVELS = [
  { value: 'L', label: 'L（7%）' },
  { value: 'M', label: 'M（15%）' },
  { value: 'Q', label: 'Q（25%）' },
  { value: 'H', label: 'H（30%）' },
]

export function useCryptQr() {
  const genText = ref('')
  const genEcc = ref('M')
  const genSize = ref(256)
  const qrDataUrl = ref('')
  const genLoading = ref(false)
  const savedPath = ref('')

  const decodeText = ref('')
  const decodeError = ref('')
  const decodeImageUrl = ref('')
  const decodeLoading = ref(false)
  const fileInput = ref(null)

  const doGenerate = async () => {
    const text = genText.value.trim()
    if (!text) {
      toastWarning('请输入要生成二维码的内容')
      return
    }
    genLoading.value = true
    savedPath.value = ''
    try {
      const { default: QRCode } = await import('qrcode')
      qrDataUrl.value = await QRCode.toDataURL(text, {
        width: genSize.value,
        margin: 2,
        errorCorrectionLevel: genEcc.value,
        color: { dark: '#000000ff', light: '#ffffffff' },
      })
    } catch (e) {
      reportOperationError('二维码生成', e)
      qrDataUrl.value = ''
    } finally {
      genLoading.value = false
    }
  }

  const saveQr = async () => {
    if (!qrDataUrl.value) return
    try {
      const path = await Native.SaveQrImage(qrDataUrl.value, 'mercury-qr.png')
      if (path) {
        savedPath.value = path
        showNotification({ message: '已保存: ' + path, type: STATUS_TYPE.SUCCESS })
      }
    } catch (e) {
      reportOperationError('保存二维码', e)
    }
  }

  const pickImage = () => {
    fileInput.value?.click()
  }

  const onFilePicked = async (event) => {
    const file = event.target.files?.[0]
    event.target.value = ''
    if (!file) return
    decodeLoading.value = true
    decodeError.value = ''
    decodeText.value = ''
    try {
      const dataUrl = await readFileAsDataUrl(file)
      decodeImageUrl.value = dataUrl
      const text = await decodeImageDataUrl(dataUrl)
      decodeText.value = text || ''
      if (!text) {
        decodeError.value = '未识别到二维码，请确认图片清晰且包含完整二维码'
      }
    } catch (e) {
      decodeError.value = '识别失败: ' + (e?.message || e)
    } finally {
      decodeLoading.value = false
    }
  }

  const readFileAsDataUrl = (file) =>
    new Promise((resolve, reject) => {
      const reader = new FileReader()
      reader.onload = () => resolve(reader.result)
      reader.onerror = () => reject(reader.error || new Error('读取文件失败'))
      reader.readAsDataURL(file)
    })

  const decodeImageDataUrl = async (dataUrl) => {
    const { default: jsQR } = await import('jsqr')
    return new Promise((resolve, reject) => {
      const img = new Image()
      img.onload = () => {
        try {
          const canvas = document.createElement('canvas')
          const scale = Math.min(1, 1024 / Math.max(img.width, img.height))
          canvas.width = Math.max(1, Math.round(img.width * scale))
          canvas.height = Math.max(1, Math.round(img.height * scale))
          const ctx = canvas.getContext('2d', { willReadFrequently: true })
          ctx.drawImage(img, 0, 0, canvas.width, canvas.height)
          const imageData = ctx.getImageData(0, 0, canvas.width, canvas.height)
          const code = jsQR(imageData.data, canvas.width, canvas.height)
          resolve(code?.data || '')
        } catch (e) {
          reject(e)
        }
      }
      img.onerror = () => reject(new Error('图片加载失败'))
      img.src = dataUrl
    })
  }

  const clearGen = () => {
    genText.value = ''
    qrDataUrl.value = ''
    savedPath.value = ''
  }

  const clearDecode = () => {
    decodeText.value = ''
    decodeError.value = ''
    decodeImageUrl.value = ''
  }

  const setFileInput = (el) => {
    fileInput.value = el
  }

  return {
    ECC_LEVELS,
    genText,
    genEcc,
    genSize,
    qrDataUrl,
    genLoading,
    savedPath,
    decodeText,
    decodeError,
    decodeImageUrl,
    decodeLoading,
    doGenerate,
    saveQr,
    pickImage,
    onFilePicked,
    clearGen,
    clearDecode,
    setFileInput,
  }
}
