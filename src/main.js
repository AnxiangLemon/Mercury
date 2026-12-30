import { createApp } from 'vue'
import 'element-plus/theme-chalk/dark/css-vars.css' // Element 深色变量
/* 编程式 MessageBox 不会走按需组件，需手动引入样式 */
import 'element-plus/es/components/message-box/style/css'
import 'element-plus/es/components/notification/style/css'
import 'element-plus/es/components/overlay/style/css'
import 'element-plus/es/components/button/style/css'
import 'element-plus/es/components/icon/style/css'
import './style.css'
import './theme/glass.css'
import './theme/workbench.css'
import { initPreferences, flushPrefSave } from '@/utils/preferencesStore'
import { registerDurableFlush, flushAllDurable } from '@/utils/durableFlush'
import { flushSave as flushNotesSave, ready as notesReady } from '@/composables/useNotes'
import { flushPbTrees } from '@/composables/usePbTrees'
import { flushDiffSessions } from '@/composables/useDiffSessions'
import { startActivityLog } from '@/composables/useDiagnostics'
import { installInternalDrag } from './desktop/internalDrag.js'
import { installDesktopChrome } from '@/utils/desktopChrome'

// 尽早安装桌面壳行为，避免首屏仍像浏览器
installDesktopChrome()
installInternalDrag()
const stopActivityLog = startActivityLog()
import.meta.hot?.dispose(stopActivityLog)

registerDurableFlush(() => flushPrefSave())
registerDurableFlush(() => notesReady.value ? flushNotesSave() : true)
registerDurableFlush(() => flushPbTrees())
registerDurableFlush(() => flushDiffSessions())

function dismissSplash() {
  const loading = document.getElementById('app-loading')
  if (!loading) return
  loading.classList.add('is-done')
  const remove = () => loading.remove()
  loading.addEventListener('transitionend', remove, { once: true })
  window.setTimeout(remove, 280)
}

async function bootstrap() {
  await initPreferences()

  const { initTheme } = await import('./composables/useTheme')
  initTheme()

  const { default: App } = await import('./App.vue')
  const app = createApp(App)
  app.mount('#app')
  dismissSplash()

  window.addEventListener('beforeunload', () => {
    void flushAllDurable()
  })
}

bootstrap().catch(error => {
  console.error('初始化失败', error)
  const loading = document.getElementById('app-loading')
  if (loading) loading.textContent = '初始化失败，' + String(error)
})

// 禁用 Ctrl+滚轮缩放
document.addEventListener('wheel', (event) => {
  if (event.ctrlKey) {
    event.preventDefault()
  }
}, { passive: false })
