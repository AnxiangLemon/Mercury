import { listen } from '@tauri-apps/api/event'
import { OpenUrl } from './api.js'

/** 返回同步的取消函数。若挂载监听期间组件已卸载，也会立即清理异步注册的监听器。 */
export const Events = {
  On(name, handler) {
    let active = true
    const ready = listen(name, ({ payload }) => {
      if (active) handler({ data: payload })
    })
    ready.catch(error => console.error('事件监听失败', name, error))
    return () => {
      if (!active) return
      active = false
      void ready.then(off => off()).catch(error => console.error('清理监听失败', error))
    }
  },
}
export const Browser = { OpenURL: OpenUrl }
