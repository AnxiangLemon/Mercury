import { ref, watch } from 'vue'

export const commandPaletteOpen = ref(false)

/** 命令面板交给目标模块处理的动作；模块首次挂载后消费 */
const pendingTarget = ref(null)

/**
 * @param {string} module COMPONENTS 中的模块名
 * @param {Record<string, unknown>} detail
 */
export function requestCommandTarget(module, detail) {
  pendingTarget.value = { module, detail }
}

/**
 * 在模块 setup 中调用：收到属于自己的动作时执行 handler。
 * @param {string} module
 * @param {(detail: any) => unknown} handler
 */
export function useCommandTarget(module, handler) {
  watch(pendingTarget, (target) => {
    if (target?.module !== module) return
    pendingTarget.value = null
    void handler(target.detail)
  }, { immediate: true })
}
