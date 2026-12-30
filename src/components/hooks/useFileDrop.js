import { onUnmounted } from 'vue'
import { registerFileDropHandler } from '@/composables/useAppFileDrop'
import { showNotification, toastError } from '@/utils/notification'
import { STATUS_TYPE } from '@/composables/appStatus'

export function useFileDrop(updateConfig, fetchCategories) {
  const unregister = registerFileDropHandler((x, y, paths) => {
    if (!paths?.length) {
      toastError('未检测到文件！')
      return true
    }
    const elements = document.elementsFromPoint(x, y)
    const categoryElement = elements.find((el) => el.getAttribute('data-category-name'))
    const categoryName = categoryElement?.getAttribute('data-category-name')
    if (!categoryName) return false
    updateConfig(categoryName, paths[0])
      .then(() => {
        showNotification({ message: '配置更新成功 ' + paths[0], type: STATUS_TYPE.SUCCESS })
        fetchCategories()
      })
      .catch((err) => {
        toastError('配置更新失败：' + (err?.message || err))
      })
    return true
  })

  onUnmounted(() => {
    unregister?.()
  })
}
