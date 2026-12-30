import { ref, onUnmounted } from 'vue'

/**
 * 所有同时到达的 flush 等待同一个写入循环。保存期间发生新编辑时，
 * 第二轮写入完成之前不向发起退出的调用方报告成功。
 * @param {() => Promise<void>} saveFn
 * @param {{ delay?: number, onError?: (e:unknown) => void }} options
 */
export function useDebouncedSave(saveFn, options = {}) {
  const delay = options.delay ?? 800
  const isDirty = ref(false)
  let timer = null
  /** @type {Promise<void> | null} */
  let pending = null

  const markDirty = () => { isDirty.value = true }
  const scheduleSave = () => {
    markDirty()
    clearTimeout(timer)
    timer = setTimeout(() => {
      void flushSave().catch(options.onError ?? (e => console.error('自动保存失败', e)))
    }, delay)
  }

  const flushSave = () => {
    clearTimeout(timer)
    timer = null
    if (pending) return pending
    if (!isDirty.value) return Promise.resolve()
    pending = Promise.resolve().then(async () => {
      try {
        while (isDirty.value) {
          isDirty.value = false
          await saveFn()
        }
      } catch (error) {
        isDirty.value = true
        throw error
      } finally {
        pending = null
      }
    })
    return pending
  }

  onUnmounted(() => { clearTimeout(timer) })
  return { isDirty, scheduleSave, flushSave, markDirty }
}
