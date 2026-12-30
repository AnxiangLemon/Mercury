<template>
  <div class="title-bar">
    <div class="title-bar-left" data-tauri-drag-region>
      <img src="/mercury.png" alt="Logo" class="app-logo" data-tauri-drag-region />
      <span class="app-title" data-tauri-drag-region>{{ title }}</span>
    </div>
    <div class="title-bar-controls">
      <button class="control-btn" aria-label="命令面板" title="命令面板（Ctrl+K）" @click="commandPaletteOpen = true">
        <el-icon :size="14"><Search /></el-icon>
      </button>
      <ThemePicker />
      <button @click="minimize" class="control-btn minimize-btn" aria-label="最小化窗口" title="最小化">
        <svg viewBox="0 0 24 24" width="16" height="16">
          <path d="M19 13H5v-2h14v2z" fill="currentColor"/>
        </svg>
      </button>
      <button
        @click="toggleMaximize"
        @dblclick.stop
        class="control-btn maximize-btn"
        :aria-label="isMaximized ? '还原窗口' : '最大化窗口'"
        :title="isMaximized ? '还原' : '最大化'"
      >
        <svg v-if="!isMaximized" viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
          <rect x="2.75" y="2.75" width="10.5" height="10.5" rx="0.75" fill="none" stroke="currentColor" stroke-width="1.5"/>
        </svg>
        <svg v-else viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
          <path d="M5.25 4.75V3.5c0-.69.56-1.25 1.25-1.25h6c.69 0 1.25.56 1.25 1.25v6c0 .69-.56 1.25-1.25 1.25h-1.25" fill="none" stroke="currentColor" stroke-width="1.5"/>
          <rect x="2.25" y="5.25" width="8.5" height="8.5" rx="1.25" fill="var(--title-bar-bg)" stroke="currentColor" stroke-width="1.5"/>
        </svg>
      </button>
      <button @click="close" class="control-btn close-btn" aria-label="关闭窗口" title="关闭">
        <svg viewBox="0 0 24 24" width="16" height="16">
          <path d="M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z" fill="currentColor"/>
        </svg>
      </button>
    </div>
  </div>
</template>

<script setup>
import { ref, onMounted, onUnmounted } from 'vue'
import { Search } from '@element-plus/icons-vue'
import { APP_NAME } from '@/appInfo'
import ThemePicker from './ThemePicker.vue'
import { commandPaletteOpen } from '@/composables/useCommandPalette'
import { confirmDialog } from '@/utils/confirm'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { flushAllDurable } from '@/utils/durableFlush'

defineProps({
  title: {
    type: String,
    default: APP_NAME
  },
});

const appWindow = getCurrentWindow()
const isMaximized = ref(false)
const windowStateListeners = []
let disposed = false
let confirming = false

async function track(listener) {
  const off = await listener
  if (disposed) off()
  else windowStateListeners.push(off)
}

const checkMaximized = async () => { isMaximized.value = await appWindow.isMaximized() }
const minimize = () => appWindow.minimize()
const toggleMaximize = async () => {
  await appWindow.toggleMaximize()
  await checkMaximized()
}

async function close() {
  if (confirming) return
  confirming = true
  try {
    await confirmDialog(`确定要退出 ${APP_NAME} 吗？`, '退出确认', {
      type: 'warning', confirmButtonText: '退出', cancelButtonText: '取消',
    })
    const issues = await flushAllDurable()
    if (issues.length) {
      await confirmDialog(issues.join('\n').slice(0, 300) + '\n退出会丢失未保存的更改。', '保存失败', {
        type: 'warning', confirmButtonText: '放弃更改并退出', cancelButtonText: '返回应用',
        confirmButtonType: 'danger', closeOnClickModal: false, autofocus: false,
      })
    }
    await appWindow.destroy()
  } catch (e) {
    if (e !== 'cancel' && e !== 'close') console.error(e)
  } finally {
    confirming = false
  }
}

onMounted(() => {
  track(appWindow.onResized(checkMaximized))
  track(appWindow.onCloseRequested(event => {
    event.preventDefault()
    void close()
  }))
  checkMaximized()
})
onUnmounted(() => {
  disposed = true
  windowStateListeners.forEach(off => off())
})
</script>


<style scoped>
.title-bar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  height: 32px;
  flex-shrink: 0;
  background: var(--title-bar-bg);
  color: var(--title-bar-text);
  user-select: none;
  padding: 0 8px;
  border-bottom: 1px solid var(--title-bar-border);
  overflow: visible;
}

.title-bar-left {
  display: flex;
  align-items: center;
  gap: 8px;
  flex: 1;
  height: 100%;
  
  -webkit-app-region: drag;
}

.app-logo {
  width: 18px;
  height: 18px;
  pointer-events: none;
  -webkit-app-region: no-drag;
}

.app-title {
  font-size: 12px;
  font-weight: 500;
  pointer-events: none;
}

.title-bar-controls {
  display: flex;
  align-items: center;
  gap: 2px;
  height: 100%;
  position: relative;
  z-index: 1;
  -webkit-app-region: no-drag;
}

.control-btn {
  width: 36px;
  height: 24px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  border: none;
  color: var(--title-bar-text);
  cursor: pointer;
  border-radius: 4px;
  transition: background 0.15s, color 0.15s;
}

.control-btn:hover {
  background: var(--title-bar-hover);
}

.control-btn:focus-visible {
  outline-offset: -2px;
}

.close-btn:hover {
  background: #e81123;
  color: white;
}

.control-btn svg {
  flex-shrink: 0;
}

</style>
