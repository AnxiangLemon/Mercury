<template>
  <div class="theme-picker" ref="rootRef">
    <button ref="triggerRef" type="button" class="picker-trigger" :class="{ active: open }"
      title="主题设置" aria-label="主题设置" aria-haspopup="dialog" :aria-expanded="open"
      aria-controls="theme-picker-panel" @click="open = !open">
      <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
        <path fill="currentColor" d="M12 22C6.49 22 2 17.51 2 12S6.49 2 12 2s10 4.04 10 9c0 2.76-2.24 5-5 5h-1.5c-.83 0-1.5.67-1.5 1.5S14.67 19 15.5 19H16c1.93 0 3.5 1.57 3.5 3.5S17.93 22 16 22h-4zm-4.5-8a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3zm3-6a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3zm5 1a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3zm3 6.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3z" />
      </svg>
    </button>
    <Teleport to="body">
      <Transition name="picker-fade">
        <div v-if="open" id="theme-picker-panel" ref="panelRef" class="picker-panel"
          role="dialog" aria-label="主题设置" :style="panelPosition">
          <header class="picker-header">
            <div><h3>外观</h3><span class="picker-current">{{ currentLabel }}</span></div>
            <button type="button" class="picker-close" aria-label="关闭主题设置" @click="closePanel(true)"><Close /></button>
          </header>
          <div class="mode-row" role="group" aria-label="颜色模式">
            <button v-for="mode in colorModes" :key="mode.id" type="button" class="mode-btn"
              :class="{ selected: colorMode === mode.id }" :aria-pressed="colorMode === mode.id" @click="setColorMode(mode.id)">
              <component :is="mode.icon" aria-hidden="true" /><span>{{ mode.label }}</span>
            </button>
          </div>
          <section class="picker-section theme-row">
            <div class="theme-row-text">
              <h4 id="theme-select-label">主题</h4>
              <span>{{ isDark ? '深色' : '浅色' }}模式下使用的配色</span>
            </div>
            <div class="theme-select" ref="selectRef">
              <button ref="selectTriggerRef" type="button" class="select-trigger" :class="{ active: listOpen }"
                aria-haspopup="listbox" :aria-expanded="listOpen" aria-labelledby="theme-select-label theme-select-value"
                @click="toggleList" @keydown.down.prevent="openList" @keydown.up.prevent="openList">
                <span class="aa-badge" :style="badgeStyle(activeTheme)" aria-hidden="true">Aa</span>
                <span id="theme-select-value" class="select-value">{{ activeTheme.label }}</span>
                <ArrowDown class="select-arrow" aria-hidden="true" />
              </button>
              <ul v-if="listOpen" ref="listRef" class="theme-list" role="listbox" aria-labelledby="theme-select-label"
                @keydown="onListKeyDown">
                <li v-for="theme in themes" :key="theme.key" role="option" :aria-selected="activePreset === theme.key"
                  tabindex="-1" class="theme-option" :class="{ selected: activePreset === theme.key }"
                  @click="choose(theme.key, $event)">
                  <span class="aa-badge" :style="badgeStyle(theme)" aria-hidden="true">Aa</span>
                  <span class="option-label">{{ theme.label }}</span>
                  <Check v-if="activePreset === theme.key" class="option-check" aria-hidden="true" />
                </li>
              </ul>
            </div>
          </section>
          <footer class="picker-footer"><span>浅色与深色各自记住所选主题</span>
            <button type="button" @click="setPreset(isDark ? DEFAULT_DARK_THEME : DEFAULT_LIGHT_THEME)">恢复默认</button></footer>
        </div>
      </Transition>
    </Teleport>
  </div>
</template>

<script setup>
import { ref, computed, watch, nextTick, onMounted, onUnmounted } from 'vue'
import { Sunny, Moon, Monitor, Check, Close, ArrowDown } from '@element-plus/icons-vue'
import { LIGHT_THEME_LIST, DARK_THEME_LIST, DEFAULT_LIGHT_THEME, DEFAULT_DARK_THEME } from '@/theme/palettes'
import { isDark, colorMode, activeTheme, activePreset, setColorMode, setPreset } from '@/composables/useTheme'

const open = ref(false)
const rootRef = ref(null)
const triggerRef = ref(null)
const panelRef = ref(null)
const panelPosition = ref({})
const listOpen = ref(false)
const selectRef = ref(null)
const selectTriggerRef = ref(null)
const listRef = ref(null)
/** 浅色模式只列浅色主题，深色模式只列深色主题。 */
const themes = computed(() => (isDark.value ? DARK_THEME_LIST : LIGHT_THEME_LIST))
const currentLabel = computed(() => `${activeTheme.value.label} · ${isDark.value ? '深色' : '浅色'}`)
const colorModes = [
  { id: 'light', label: '浅色', icon: Sunny },
  { id: 'dark', label: '深色', icon: Moon },
  { id: 'system', label: '跟随系统', icon: Monitor },
]

/** 与 Codex 一致：圆形底色取主题背景，「Aa」取强调色。 */
function badgeStyle(theme) {
  return {
    background: theme.neutral.bg,
    color: theme.primary.light || theme.primary.main,
    borderColor: theme.neutral.border,
  }
}
async function openList() {
  listOpen.value = true
  await nextTick()
  const items = [...(listRef.value?.querySelectorAll('.theme-option') || [])]
  const current = items.find((item) => item.classList.contains('selected')) || items[0]
  current?.scrollIntoView({ block: 'nearest' })
  current?.focus({ preventScroll: true })
}
function closeList(restoreFocus = false) {
  listOpen.value = false
  if (restoreFocus) selectTriggerRef.value?.focus()
}
function toggleList() {
  if (listOpen.value) closeList()
  else openList()
}
/** 选中即应用，下拉保持展开便于连续预览；点到外面或焦点移走才收起。 */
function choose(key, event) {
  setPreset(key)
  event?.currentTarget?.focus({ preventScroll: true })
}
function onListKeyDown(event) {
  const items = [...listRef.value.querySelectorAll('.theme-option')]
  const index = items.indexOf(document.activeElement)
  const move = { ArrowDown: 1, ArrowUp: -1 }[event.key]
  if (move) {
    event.preventDefault()
    items[(index + move + items.length) % items.length]?.focus()
  } else if (event.key === 'Home' || event.key === 'End') {
    event.preventDefault()
    items[event.key === 'Home' ? 0 : items.length - 1]?.focus()
  } else if ((event.key === 'Enter' || event.key === ' ') && index >= 0) {
    event.preventDefault()
    choose(themes.value[index].key)
    items[index].focus({ preventScroll: true })
  } else if (event.key === 'Tab') {
    closeList()
  }
}
function positionPanel() {
  if (!open.value || !triggerRef.value) return
  const rect = triggerRef.value.getBoundingClientRect()
  const width = Math.min(336, window.innerWidth - 24)
  const top = Math.max(12, rect.bottom + 8)
  panelPosition.value = {
    left: `${Math.max(12, Math.min(rect.right - width, window.innerWidth - width - 12))}px`,
    top: `${top}px`,
  }
}
function closePanel(restoreFocus = false) {
  listOpen.value = false
  open.value = false
  if (restoreFocus) triggerRef.value?.focus()
}
function onPointerDown(event) {
  if (listOpen.value && !selectRef.value?.contains(event.target)) closeList()
  if (!rootRef.value?.contains(event.target) && !panelRef.value?.contains(event.target)) closePanel()
}
function onKeyDown(event) {
  if (open.value && event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    // 先收起下拉列表，再次 Esc 才关闭整个面板。
    if (listOpen.value) closeList(true)
    else closePanel(true)
  }
}
function onFocusIn(event) {
  if (listOpen.value && !selectRef.value?.contains(event.target)) closeList()
  if (open.value && !rootRef.value?.contains(event.target) && !panelRef.value?.contains(event.target)) closePanel()
}
watch(isDark, () => closeList())
watch(open, async (value) => {
  if (!value) return
  positionPanel()
  await nextTick()
  if (open.value) panelRef.value?.querySelector('.mode-btn.selected')?.focus({ preventScroll: true })
})
onMounted(() => {
  document.addEventListener('pointerdown', onPointerDown)
  document.addEventListener('keydown', onKeyDown, true)
  document.addEventListener('focusin', onFocusIn)
  window.addEventListener('resize', positionPanel)
})
onUnmounted(() => {
  document.removeEventListener('pointerdown', onPointerDown)
  document.removeEventListener('keydown', onKeyDown, true)
  document.removeEventListener('focusin', onFocusIn)
  window.removeEventListener('resize', positionPanel)
})
</script>

<style scoped>
.theme-picker, .picker-panel { }
.picker-trigger { width: 36px; height: 24px; display: flex; align-items: center; justify-content: center; background: transparent; border: none; color: var(--title-bar-text); cursor: pointer; border-radius: 4px; }
.picker-trigger:hover, .picker-trigger.active { background: var(--title-bar-hover); }
.picker-trigger.active { color: var(--primary-color); }
.picker-panel { position: fixed; z-index: 10000; width: min(336px, calc(100vw - 24px)); box-sizing: border-box; padding: 16px; border-radius: 12px; background: var(--menu-bg); border: 1px solid var(--menu-border); color: var(--text-color); text-align: left; font: 12px/1.5 var(--font-sans); }
.picker-panel *, .picker-panel *::before, .picker-panel *::after { box-sizing: border-box; }
.picker-panel button, .picker-panel input { font: inherit; }
.picker-panel button { cursor: pointer; }
.picker-panel svg { width: 16px; height: 16px; flex-shrink: 0; }
.picker-header { display: flex; justify-content: space-between; align-items: flex-start; margin-bottom: 14px; }
.picker-header h3 { margin: 0; font-size: 15px; font-weight: 600; }
.picker-current { color: var(--secondary-text); font-size: 11px; }
.picker-close { border: 0; background: transparent; color: var(--secondary-text); display: grid; place-items: center; width: 28px; height: 28px; border-radius: 6px; }
.picker-close:hover { color: var(--text-color); background: var(--menu-hover-bg); }
.mode-row { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); padding: 3px; gap: 3px; background: var(--bg-color); border-radius: 8px; }
.mode-btn { display: flex; gap: 6px; align-items: center; justify-content: center; padding: 8px 2px; border: 1px solid transparent; border-radius: 6px; background: transparent; color: var(--secondary-text); white-space: nowrap; }
.mode-btn:hover { color: var(--text-color); background: var(--menu-hover-bg); }
.mode-btn.selected { color: var(--primary-text-color); background: var(--primary-muted-bg); }
.picker-section { margin-top: 18px; }
.theme-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
.theme-row-text { min-width: 0; }
.theme-row-text h4 { margin: 0; font-size: 12px; font-weight: 500; }
.theme-row-text span { font-size: 11px; color: var(--secondary-text); }
.theme-select { position: relative; flex-shrink: 0; }
.select-trigger { width: 150px; display: flex; align-items: center; gap: 8px; padding: 4px 8px 4px 4px; border: 1px solid var(--border-color); border-radius: 999px; background: var(--input-bg); color: var(--text-color); }
.select-trigger:hover, .select-trigger.active { background: var(--menu-hover-bg); }
.select-value { flex: 1; min-width: 0; text-align: left; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 500; }
.picker-panel .select-arrow { width: 12px; height: 12px; color: var(--secondary-text); transition: transform 0.12s; }
.select-trigger.active .select-arrow { transform: rotate(180deg); }
.aa-badge { width: 24px; height: 24px; flex-shrink: 0; display: grid; place-items: center; border: 1px solid; border-radius: 50%; font-size: 11px; font-weight: 600; line-height: 1; }
.theme-list { position: absolute; z-index: 1; top: calc(100% + 6px); right: 0; width: 220px; max-height: min(360px, 60vh); margin: 0; padding: 5px; list-style: none; overflow-y: auto; overscroll-behavior: contain; border: 1px solid var(--menu-border); border-radius: 12px; background: var(--menu-bg); box-shadow: 0 12px 32px rgba(0, 0, 0, 0.28); }
.theme-option { display: flex; align-items: center; gap: 10px; padding: 6px 8px; border-radius: 8px; cursor: pointer; font-size: 13px; font-weight: 500; outline: none; }
.theme-option:hover, .theme-option:focus-visible { background: var(--menu-hover-bg); }
.theme-option.selected { background: var(--primary-muted-bg); }
.option-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.picker-panel .option-check { width: 14px; height: 14px; color: var(--text-color); }
.select-trigger:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: 2px; }
.picker-footer { margin-top: 14px; padding-top: 12px; border-top: 1px solid var(--border-color); display: flex; justify-content: space-between; align-items: center; color: var(--secondary-text); font-size: 11px; }
.picker-footer button { padding: 3px 0; border: 0; background: transparent; color: var(--primary-text-color); }
.picker-fade-enter-active, .picker-fade-leave-active { transition: opacity 0.12s, transform 0.12s; }
.picker-fade-enter-from, .picker-fade-leave-to { opacity: 0; transform: translateY(-4px); }
@media (prefers-reduced-motion: reduce) { .picker-fade-enter-active, .picker-fade-leave-active { transition: none; } }
</style>
