<template>
  <nav class="nav-container" aria-label="主导航" @keydown="moveNavFocus">
    <el-menu
      mode="horizontal"
      class="nav-menu"
      :default-active="activeIndex"
      :ellipsis="false"
      @select="emit('changeComponent', $event)"
    >
      <el-menu-item
        v-for="item in APP_MODULES"
        :key="item.id"
        :index="item.id"
        :aria-current="item.id === activeIndex ? 'page' : undefined"
      >
        <span class="nav-item-content">
          <NavTabIcon :name="item.title" />
          <span>{{ item.title }}</span>
        </span>
      </el-menu-item>
    </el-menu>
  </nav>
</template>

<script setup>
import { APP_MODULES, COMPONENTS } from '@/constants'
import { moveNavFocus } from '@/utils/desktopChrome'
import NavTabIcon from '@/components/icons/NavTabIcon.vue'

defineProps({
  activeIndex: {
    type: String,
    default: COMPONENTS.TOOLBOX,
  },
})

const emit = defineEmits(['changeComponent'])
</script>

<style scoped>
.nav-container {
  display: flex;
  align-items: center;
  background-color: var(--nav-bg);
  padding: 0 10px;
  overflow-x: auto;
  flex-shrink: 0;
  border-bottom: 1px solid var(--border-color);
  height: calc(var(--ui-control-height-main) + 4px);
  user-select: none;
  -webkit-user-select: none;
  overflow-y: hidden;
}

.nav-menu {
  background-color: transparent;
  flex-grow: 1;
  height: 100%;
  display: flex;
  align-items: center;
  gap: 2px;
  border-bottom: none !important;
  --el-menu-text-color: var(--secondary-text);
  --el-menu-hover-text-color: var(--editor-text-color);
  --el-menu-active-color: var(--primary-color);
  --el-menu-bg-color: transparent;
  --el-menu-hover-bg-color: transparent;
  --el-menu-active-bg-color: transparent;
  --el-menu-border-color: transparent;
}

.nav-item-content {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 100%;
}

.nav-menu :deep(.el-menu-item) {
  position: relative;
  box-sizing: border-box;
  height: var(--ui-control-height);
  margin: 4px 1px;
  padding: 0 12px;
  border-radius: var(--ui-radius);
  font-size: 14px;
  flex-shrink: 0;
  font-weight: 500;
  line-height: var(--ui-control-height);
  color: var(--secondary-text) !important;
  border-bottom: none !important;
  transition: color 0.16s ease, background-color 0.16s ease;
}

@media (max-width: 900px) {
  .nav-menu :deep(.el-menu-item) {
    padding: 0 7px;
  }
  .nav-item-content {
    gap: 4px;
  }
}

.nav-menu :deep(.el-menu-item .nav-tab-icon) {
  width: 16px;
  height: 16px;
  opacity: 0.88;
  transition: opacity 0.16s ease;
}

.nav-menu :deep(.el-menu-item.is-active .nav-tab-icon),
.nav-menu :deep(.el-menu-item:hover .nav-tab-icon) {
  opacity: 1;
}

.nav-menu :deep(.el-menu-item:hover) {
  color: var(--editor-text-color) !important;
  background-color: color-mix(in srgb, var(--tree-hover) 72%, transparent) !important;
}

.nav-menu :deep(.el-menu-item:focus-visible) {
  outline: 2px solid var(--focus-ring);
  outline-offset: -2px;
}

.nav-menu :deep(.el-menu-item.is-active),
.nav-menu :deep(.el-menu-item.is-active:hover),
.nav-menu :deep(.el-menu-item.is-active:focus) {
  color: var(--primary-text-color, var(--primary-color)) !important;
  background-color: var(--primary-muted-bg) !important;
  border-bottom: none !important;
  font-weight: 600;
}

@media (prefers-reduced-motion: reduce) {
  .nav-menu :deep(.el-menu-item),
  .nav-menu :deep(.el-menu-item .nav-tab-icon) { transition: none; }
}
</style>
