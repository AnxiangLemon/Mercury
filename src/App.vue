<template>
  <div class="app-wrapper" :class="{ dark: isDark }">
    <div v-if="isDark" class="app-backdrop" aria-hidden="true"></div>
    <TitleBar />
    <NavBar
      @changeComponent="handleSelect"
      :activeIndex="activeComponentKey"
    />

    <keep-alive class="app-main" :max="Object.keys(componentsMap).length">
      <component
        :is="activeComponent"
        class="content-section"
        @update-tree-data="handleTreeDataUpdate"
        @navigate="handleSelect"
        :key="activeComponentKey"
      />
    </keep-alive>

    <FooterBar />
    <CommandPalette @navigate="handleSelect" />
    <SniffSettingsDialog />
    <BreakpointDialog />
    <ProtoEditDialog @navigate="handleSelect" />
    <ProtoSchemaDialog />
  </div>
</template>

<script setup>
import { ref, shallowRef, markRaw, watch, onMounted, defineAsyncComponent } from 'vue'
import { isDark, colorMode, lightThemeKey, darkThemeKey, applyTheme } from '@/composables/useTheme'
import { loadActiveComponent, saveActiveComponent } from '@/composables/useAppLayout'
import { upsertPbTree } from '@/composables/usePbTrees'
import { initLocalExtensions } from '@/services/localExtensions'

watch([colorMode, lightThemeKey, darkThemeKey], applyTheme)
import TitleBar from './components/TitleBar.vue'
import NavBar from './components/NavBar.vue'
import FooterBar from './components/FooterBar.vue'
import CommandPalette from './components/CommandPalette.vue'
import SniffSettingsDialog from './components/capture/SniffSettingsDialog.vue'
import BreakpointDialog from './components/capture/BreakpointDialog.vue'
import { initBreakpoints } from '@/composables/useSniffSettings'
import ProtoEditDialog from './components/Data/ProtoEditDialog.vue'
import ProtoSchemaDialog from './components/Data/ProtoSchemaDialog.vue'
import Note from './components/Note.vue'
import { COMPONENTS } from '@/constants'

/** 页签按需加载：首屏只带默认页签，其余模块首次进入时再拉取对应 chunk。 */
const lazyTab = (loader) => markRaw(defineAsyncComponent(loader))

const componentsMap = {
  [COMPONENTS.TREE]: lazyTab(() => import('./components/TreeData.vue')),
  [COMPONENTS.TOOLBOX]: lazyTab(() => import('./components/ToolBox.vue')),
  [COMPONENTS.DIFFHEX]: lazyTab(() => import('./components/DiffHex.vue')),
  [COMPONENTS.CAPTURE]: lazyTab(() => import('./components/Capture.vue')),
  [COMPONENTS.CODEC]: lazyTab(() => import('./components/crypt/Crypt.vue')),
  [COMPONENTS.DATA]: lazyTab(() => import('./components/Data.vue')),
  [COMPONENTS.REQUEST]: lazyTab(() => import('./components/Request.vue')),
  [COMPONENTS.DIAGNOSTICS]: lazyTab(() => import('./components/diagnostics/Diagnostics.vue')),
  [COMPONENTS.NOTE]: markRaw(Note),
}

const initialComponent = loadActiveComponent()

const startKey = componentsMap[initialComponent] ? initialComponent : COMPONENTS.TOOLBOX
const activeComponent = shallowRef(componentsMap[startKey])
const activeComponentKey = ref(startKey)

onMounted(() => {
  // PB and Diff load on first use. A window that never opens them leaves their files alone.
  initBreakpoints().catch((err) => console.error('读取断点失败:', err))
  initLocalExtensions().catch((err) => console.error('加载本地扩展失败:', err))
})

const handleSelect = (componentName) => {
  if (componentsMap[componentName]) {
    activeComponent.value = componentsMap[componentName]
    activeComponentKey.value = componentName
  } else {
    console.warn(`⚠️ 组件未找到: ${componentName}`)
  }
}

watch(activeComponentKey, (key) => {
  saveActiveComponent(key)
})

const handleTreeDataUpdate = async (payload) => {
  try {
    await upsertPbTree(payload)
  } catch (err) {
    console.error('缓存 PB 结果失败:', err)
  }
  handleSelect(COMPONENTS.TREE)
}
</script>

<style scoped>
.app-wrapper {
  display: flex;
  flex-direction: column;
  height: 100vh;
  overflow: hidden;
}

.content-section {
  flex: 1;
  padding: var(--ui-page-padding);
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  background: var(--bg-color);
  overflow: hidden;
  min-height: 0;
}
</style>
