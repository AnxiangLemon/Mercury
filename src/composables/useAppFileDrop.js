import { Events } from '../desktop/runtime.js'

/** @type {Array<(x: number, y: number, paths: string[]) => boolean>} */
const handlers = []
let unsubscribeDrop

function dispatchFileDrop({ data }) {
  if (!data?.paths?.length) return
  const { x, y, paths } = data
  for (const handler of handlers.slice().reverse()) {
    try {
      if (handler(x, y, paths)) return
    } catch (e) {
      console.error('file drop handler', e)
    }
  }
}

function stopListening() {
  unsubscribeDrop?.()
  unsubscribeDrop = undefined
}

import.meta.hot?.dispose(stopListening)

/**
 * 注册文件拖放处理；返回 true 表示已消费。
 * 后注册的优先（便于页面级覆盖全局 Tool 处理）。
 * @param {(x: number, y: number, paths: string[]) => boolean} handler
 * @returns {() => void} unregister
 */
export function registerFileDropHandler(handler) {
  handlers.push(handler)
  unsubscribeDrop ??= Events.On('mercury:file-drop', dispatchFileDrop)
  return () => {
    const idx = handlers.indexOf(handler)
    if (idx >= 0) handlers.splice(idx, 1)
    if (handlers.length === 0) stopListening()
  }
}
