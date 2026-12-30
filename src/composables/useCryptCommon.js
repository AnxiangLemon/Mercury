import { copyText } from '@/utils/cryptUtils'
import { showNotification, toastError } from '@/utils/notification'
import { STATUS_TYPE } from '@/composables/appStatus'

function hashOutputRows(key) {
  if (key === 'sha512') return 3
  if (['sha256', 'sha384', 'sm3'].includes(key)) return 2
  return 1
}

export function useCryptCommon() {
  const copyValue = async (text) => {
    if (!text) return
    const ok = await copyText(text)
    if (ok) {
      showNotification({ message: '已复制到剪贴板', type: STATUS_TYPE.SUCCESS })
    } else {
      toastError('复制失败')
    }
  }

  return { copyValue, hashOutputRows }
}
