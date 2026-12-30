import { shallowRef } from 'vue'
import * as Native from '../desktop/api.js'

/** 后端算子清单，分析方案与 Codec 页共用 */
export const codecOps = shallowRef([])

let loading = null
export function loadCodecOps() {
  loading ??= Native.ListCodecOps()
    .then((ops) => { codecOps.value = ops || [] })
    .catch((err) => {
      loading = null
      console.error('读取算子清单失败:', err)
    })
  return loading
}
