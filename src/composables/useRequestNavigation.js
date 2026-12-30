import { ref, shallowRef } from 'vue'

/** 手工编辑的内容只打开草稿，不自动发送网络请求。 */
export const pendingDraft = shallowRef(null)
export function openDraftInRequest(draft) {
  pendingDraft.value = draft
}

/** Request 页挂载后消费的待导入抓包会话 */
export const pendingCaptureSession = ref(null)
export function openSessionInRequest(session) {
  pendingCaptureSession.value = session
}
