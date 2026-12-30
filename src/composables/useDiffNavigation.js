import { ref } from 'vue'

/** @type {import('vue').Ref<null | { side: 'left' | 'right', text: string }>} */
export const pendingDiff = ref(null)

/** 请求把文本填入 Diff 左侧或右侧 */
export function requestDiffSide(side, text) {
  pendingDiff.value = {
    side: side === 'right' ? 'right' : 'left',
    text: String(text ?? ''),
  }
}
