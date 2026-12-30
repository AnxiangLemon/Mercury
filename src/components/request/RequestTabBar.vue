<template>
  <div class="request-tab-bar-wrap">
    <div ref="tabsRef" class="request-doc-tabs" role="tablist" aria-label="打开的请求">
      <button
        v-for="tab in tabs"
        :key="tab.id"
        type="button"
        class="request-doc-tab"
        role="tab"
        :aria-selected="tab.id === activeId"
        :tabindex="tab.id === activeId ? 0 : -1"
        @keydown="onTabKey($event, tab.id)"
        :class="{
          active: tab.id === activeId,
          pinned: isTabPinned(tab.id),
        }"
        :title="tab.name"
        @click="$emit('select', tab.id)"
        @contextmenu.prevent="openTabMenu($event, tab)"
      >
        <span
          class="tab-method-dot"
          :class="methodClass(tab.method)"
          :title="tab.method"
          aria-hidden="true"
        />
        <el-icon v-if="isTabPinned(tab.id)" class="tab-pin-icon"><Paperclip /></el-icon>
        <span class="tab-name">{{ tab.name }}</span>
        <span
          class="tab-close"
          role="button"
          tabindex="-1"
          title="关闭"
          :aria-label="`关闭 ${tab.name}`"
          @click.stop="$emit('close', tab.id)"
        ><el-icon><Close /></el-icon></span>
      </button>
    </div>
    <button type="button" class="request-tab-add" title="新建请求" @click="$emit('add')">
      <el-icon><Plus /></el-icon>
    </button>
    <el-dropdown trigger="click" @command="onMoreCommand">
      <button type="button" class="request-tab-more" title="所有请求与标签操作" aria-label="所有请求与标签操作">
        <el-icon><MoreFilled /></el-icon>
      </button>
      <template #dropdown>
        <el-dropdown-menu>
          <el-dropdown-item v-for="tab in tabs" :key="tab.id" :command="{ select: tab.id }">
            <span class="request-open-tab" :class="{ active: tab.id === activeId }">{{ tab.id === activeId ? '● ' : '' }}{{ tab.name }}</span>
          </el-dropdown-item>
          <el-dropdown-item command="closeCurrent" :divided="!!tabs.length" :disabled="!activeId">
            关闭当前标签页
          </el-dropdown-item>
          <el-dropdown-item command="closeOthers" :disabled="!activeId || tabs.length <= 1">
            关闭其它标签页
          </el-dropdown-item>
          <el-dropdown-item command="closeAll" :disabled="!tabs.length">
            关闭全部标签页
          </el-dropdown-item>
        </el-dropdown-menu>
      </template>
    </el-dropdown>

    <ContextMenu
      ref="tabMenuRef"
      :menu-items="tabMenuItems"
      @select="onTabMenuAction"
    />
  </div>
</template>

<script setup>
import { ref, computed, watch, nextTick } from 'vue'
import { Plus, MoreFilled, Paperclip, Close } from '@element-plus/icons-vue'
import ContextMenu from '../ContextMenu.vue'

/** @typedef {Pick<import('@/utils/swagger').RequestItem, 'id' | 'name' | 'method'>} RequestTab */
const props = defineProps({
  tabs: { type: /** @type {import('vue').PropType<RequestTab[]>} */ (Array), default: () => [] },
  activeId: { type: String, default: '' },
  isTabPinned: { type: Function, required: true },
  methodClass: { type: Function, default: () => '' },
})

const emit = defineEmits(['select', 'close', 'add', 'pin', 'close-current', 'close-others', 'close-all'])

const tabMenuRef = ref(null)
const tabsRef = ref(null)
watch(() => props.activeId, async () => {
  await nextTick()
  tabsRef.value?.querySelector('.active')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
}, { immediate: true })

function onTabKey(event, id) {
  const index = props.tabs.findIndex(tab => tab.id === id)
  const count = props.tabs.length
  if (!count) return
  let next = index
  if (event.key === 'ArrowRight') next = (index + 1) % count
  else if (event.key === 'ArrowLeft') next = (index - 1 + count) % count
  else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = count - 1
  else if (event.key === 'Delete') { event.preventDefault(); emit('close', id); return }
  else return
  event.preventDefault()
  emit('select', props.tabs[next].id)
  nextTick(() => tabsRef.value?.querySelector('.active')?.focus())
}
const tabMenuTarget = ref(null)

const tabMenuItems = computed(() => {
  const tab = tabMenuTarget.value
  if (!tab) return []
  const pinned = props.isTabPinned(tab.id)
  return [
    { label: pinned ? '取消固定标签页' : '固定标签页', action: 'pin' },
    { divider: true },
    { label: '关闭当前标签页', action: 'closeCurrent' },
    { label: '关闭其它标签页', action: 'closeOthers' },
    { label: '关闭全部标签页', action: 'closeAll' },
  ]
})

function openTabMenu(event, tab) {
  tabMenuTarget.value = tab
  tabMenuRef.value?.open(event)
}

function onTabMenuAction(action) {
  const tab = tabMenuTarget.value
  if (!tab) return
  switch (action) {
    case 'pin':
      emit('pin', tab.id)
      break
    case 'closeCurrent':
      emit('close-current', tab.id)
      break
    case 'closeOthers':
      emit('close-others', tab.id)
      break
    case 'closeAll':
      emit('close-all')
      break
    default:
      break
  }
}

function onMoreCommand(cmd) {
  if (cmd && typeof cmd === 'object') { emit('select', cmd.select); return }
  if (!props.activeId && cmd !== 'closeAll') return
  switch (cmd) {
    case 'closeCurrent':
      emit('close-current', props.activeId)
      break
    case 'closeOthers':
      emit('close-others', props.activeId)
      break
    case 'closeAll':
      emit('close-all')
      break
    default:
      break
  }
}
</script>
