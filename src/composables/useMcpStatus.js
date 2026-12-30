import { ref } from 'vue'
import { Events } from '../desktop/runtime.js'
import * as Native from '../desktop/api.js'

/** MCP 服务状态（底栏指示灯与设置对话框共用） */
export const mcpStatus = ref(null)

let timer = null
let bound = false

export async function refreshMcpStatus() {
  try {
    mcpStatus.value = await Native.GetMcpStatus()
  } catch (e) {
    console.error('GetMcpStatus', e)
  }
  return mcpStatus.value
}

/** 底栏挂载时开始低频刷新（调用计数、运行状态）。 */
export function watchMcpStatus() {
  if (!bound) {
    bound = true
    Events.On('mcp:status', () => void refreshMcpStatus())
  }
  if (!timer) timer = setInterval(() => void refreshMcpStatus(), 10_000)
  return refreshMcpStatus()
}
