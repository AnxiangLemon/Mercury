import { ref } from 'vue'

/**
 * Protobuf 编辑器：任意模块都可以带着一段 Hex 打开。
 * request 为来源抓包会话（发送到 Client 时沿用 URL 与请求头）；onApply 把新的 Hex 写回来源。
 */
export const protoEditor = ref({ open: false, hex: '', title: '', request: null, onApply: null })

export function openProtoEditor({ hex, title = '', request = null, onApply = null }) {
  protoEditor.value = { open: true, hex, title, request, onApply }
}
