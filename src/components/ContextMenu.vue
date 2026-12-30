<template>
  <Teleport to="body">
    <div
      v-if="visible"
      ref="menuRef"
      class="context-menu"
      :style="{
        top: position.y + 'px',
        left: position.x + 'px',
        maxHeight: maxHeight,
        overflowY: overflowY,
      }"
      @mousedown.stop
      @click.stop
      @contextmenu.prevent.stop
    >
      <ul>
        <template v-for="(item, index) in menuItems" :key="index">
          <el-divider v-if="item.divider" class="menu-divider" />
          <li
            v-else
            class="menu-item"
            :class="{
              'has-children': item.children?.length,
              'is-active': activeSubmenuIndex === index,
              'is-disabled': item.disabled,
            }"
            @mouseenter="onItemEnter($event, index, item)"
            @mousedown.stop
            @click.stop="handleClick(item)"
          >
            <span class="menu-label">{{ item.label }}</span>
            <span v-if="item.shortcut" class="menu-shortcut">{{ item.shortcut }}</span>
            <span v-else-if="item.children?.length" class="menu-arrow">›</span>
          </li>
        </template>
      </ul>
    </div>

    <div
      v-if="visible && activeSubmenu?.children?.length && !activeSubmenu.disabled"
      class="context-submenu"
      :style="submenuStyle"
      @mousedown.stop
      @click.stop
      @mouseenter="keepSubmenu"
    >
      <ul>
        <li
          v-for="(child, childIndex) in activeSubmenu.children"
          :key="childIndex"
          class="submenu-item"
          :class="{ 'is-disabled': child.disabled }"
          @mousedown.stop
          @click.stop="handleClick(child)"
        >
          <span
            v-if="child.swatch"
            class="menu-swatch"
            :style="{ backgroundColor: child.swatch }"
          />
          <span class="menu-label">{{ child.label }}</span>
        </li>
      </ul>
    </div>
  </Teleport>
</template>

<script setup>
import { ref, computed, onBeforeUnmount, nextTick } from 'vue'
import { ElDivider } from 'element-plus'

/**
 * @typedef {{ label?: string, action?: string, shortcut?: string, divider?: boolean,
 *   disabled?: boolean, swatch?: string, children?: MenuItem[] }} MenuItem
 */
const props = defineProps({
  menuItems: { type: /** @type {import('vue').PropType<MenuItem[]>} */ (Array), required: true },
})

const visible = ref(false)
const position = ref({ x: 0, y: 0 })
const maxHeight = ref('none')
const overflowY = ref(/** @type {'visible' | 'auto'} */ ('visible'))
const emit = defineEmits(['select'])

const menuRef = ref(null)
const activeSubmenuIndex = ref(-1)
const submenuStyle = ref({})
const openPoint = ref({ x: 0, y: 0 })

const activeSubmenu = computed(() => {
  const idx = activeSubmenuIndex.value
  if (idx < 0) return null
  return props.menuItems[idx] ?? null
})

let docCloser = null

const VIEW_PAD = 8

function unbindDocCloser() {
  if (docCloser) {
    document.removeEventListener('mousedown', docCloser, true)
    docCloser = null
  }
}

const close = () => {
  visible.value = false
  activeSubmenuIndex.value = -1
  maxHeight.value = 'none'
  overflowY.value = 'visible'
  unbindDocCloser()
}

function keepSubmenu() {
  /* hover 子菜单时保持打开 */
}

function placeNearPoint(pointX, pointY, width, height) {
  const vw = window.innerWidth
  const vh = window.innerHeight
  const availBelow = vh - pointY - VIEW_PAD
  const availAbove = pointY - VIEW_PAD

  let y
  if (height <= availBelow) {
    y = pointY
  } else if (height <= availAbove) {
    y = pointY - height
  } else if (availAbove > availBelow) {
    y = VIEW_PAD
  } else {
    y = Math.max(VIEW_PAD, vh - height - VIEW_PAD)
  }

  let x = pointX
  if (x + width > vw - VIEW_PAD) {
    x = pointX - width
  }
  x = Math.min(Math.max(VIEW_PAD, x), Math.max(VIEW_PAD, vw - width - VIEW_PAD))
  y = Math.min(Math.max(VIEW_PAD, y), Math.max(VIEW_PAD, vh - height - VIEW_PAD))

  return { x, y }
}

function fitMenuToViewport() {
  const el = menuRef.value
  if (!el) return

  const vh = window.innerHeight
  const limit = Math.max(160, vh - VIEW_PAD * 2)

  maxHeight.value = 'none'
  overflowY.value = 'visible'

  nextTick(() => {
    const naturalH = el.scrollHeight
    const naturalW = el.offsetWidth
    const height = Math.min(naturalH, limit)
    if (naturalH > limit) {
      maxHeight.value = `${limit}px`
      overflowY.value = 'auto'
    }
    position.value = placeNearPoint(openPoint.value.x, openPoint.value.y, naturalW, height)
  })
}

function positionSubmenu(anchorEl) {
  if (!anchorEl) return
  const rect = anchorEl.getBoundingClientRect()
  const submenuWidth = 148
  const childCount = activeSubmenu.value?.children?.length || 1
  const submenuHeight = childCount * 32 + 12

  let left = rect.right - 2
  let top = rect.top

  if (left + submenuWidth > window.innerWidth - VIEW_PAD) {
    left = rect.left - submenuWidth + 2
  }
  if (top + submenuHeight > window.innerHeight - VIEW_PAD) {
    top = Math.max(VIEW_PAD, window.innerHeight - submenuHeight - VIEW_PAD)
  }

  submenuStyle.value = {
    top: `${Math.max(VIEW_PAD, top)}px`,
    left: `${Math.max(VIEW_PAD, left)}px`,
    maxHeight: `${Math.max(120, window.innerHeight - VIEW_PAD * 2)}px`,
  }
}

function onItemEnter(event, index, item) {
  if (item.disabled) {
    activeSubmenuIndex.value = -1
    return
  }
  activeSubmenuIndex.value = index
  if (item.children?.length) {
    nextTick(() => positionSubmenu(event.currentTarget))
  }
}

const open = (event) => {
  event.preventDefault()
  event.stopPropagation()
  unbindDocCloser()
  visible.value = true
  activeSubmenuIndex.value = -1
  openPoint.value = { x: event.clientX, y: event.clientY }
  position.value = { x: event.clientX, y: event.clientY }
  maxHeight.value = 'none'
  overflowY.value = 'visible'

  nextTick(() => {
    fitMenuToViewport()
    requestAnimationFrame(() => {
      fitMenuToViewport()
      docCloser = (e) => {
        if (e.target?.closest?.('.context-menu, .context-submenu')) return
        close()
      }
      document.addEventListener('mousedown', docCloser, true)
    })
  })
}

const handleClick = (item) => {
  if (item.divider || item.disabled) return
  if (item.children?.length) return
  const action = item.action
  close()
  emit('select', action)
}

onBeforeUnmount(() => {
  unbindDocCloser()
})

defineExpose({ open, close })
</script>

<style scoped>
.context-menu {
  position: fixed;
  background: var(--menu-bg);
  color: var(--menu-text-color);
  border: 1px solid var(--menu-border);
  border-radius: 6px;
  padding: 5px 0;
  z-index: 3000;
  min-width: 140px;
  font-size: 13px;
  overscroll-behavior: contain;
}

.context-menu ul {
  list-style: none;
  margin: 0;
  padding: 0;
}

.menu-item {
  position: relative;
  padding: 6px 16px;
  cursor: pointer;
  transition: background-color 0.15s ease, color 0.15s ease;
  white-space: nowrap;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 24px;
}

.menu-shortcut {
  font-size: 11px;
  color: var(--secondary-text);
  opacity: 0.85;
}

.menu-arrow {
  font-size: 14px;
  line-height: 1;
  opacity: 0.82;
}

.menu-item:hover:not(.is-disabled),
.menu-item.is-active:not(.is-disabled) {
  background: var(--menu-hover-bg);
  color: var(--menu-hover-text);
}

.menu-item.is-disabled,
.submenu-item.is-disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.context-submenu {
  position: fixed;
  min-width: 120px;
  background: var(--menu-bg);
  color: var(--menu-text-color);
  border: 1px solid var(--menu-border);
  border-radius: 6px;
  padding: 5px 0;
  z-index: 3001;
  overflow-y: auto;
  overscroll-behavior: contain;
  font-size: 13px;
}

.context-submenu ul {
  list-style: none;
  margin: 0;
  padding: 0;
}

.submenu-item {
  padding: 6px 14px;
  cursor: pointer;
  display: flex;
  align-items: center;
  gap: 8px;
  white-space: nowrap;
  transition: background-color 0.15s ease, color 0.15s ease;
}

.submenu-item:hover:not(.is-disabled) {
  background: var(--menu-hover-bg);
  color: var(--menu-hover-text);
}

.menu-swatch {
  width: 10px;
  height: 10px;
  border-radius: 50%;
  flex-shrink: 0;
  box-shadow: inset 0 0 0 1px rgba(0, 0, 0, 0.12);
}

.menu-divider {
  border: none;
  height: 1px;
  background: var(--menu-border);
  margin: 4px 0;
}
</style>
