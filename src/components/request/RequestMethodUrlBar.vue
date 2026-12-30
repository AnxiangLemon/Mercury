<template>
  <div class="method-url-bar" :class="{ focused: urlFocused }">
    <el-dropdown trigger="click" popper-class="request-method-dropdown" @command="onMethodPick">
      <button type="button" class="method-trigger" :class="methodClass(method)">
        <span class="method-label">{{ method }}</span>
        <el-icon class="method-chevron"><ArrowDown /></el-icon>
      </button>
      <template #dropdown>
        <el-dropdown-menu>
          <el-dropdown-item
            v-for="m in methods"
            :key="m"
            :command="m"
            :class="['method-option', methodClass(m), { active: m === method }]"
          >
            {{ m }}
          </el-dropdown-item>
        </el-dropdown-menu>
      </template>
    </el-dropdown>

    <span class="method-url-divider" aria-hidden="true" />

    <div class="url-field" @click="focusUrl" @wheel="onUrlWheel">
      <div class="url-highlight-layer" aria-hidden="true">
        <div ref="highlightInnerRef" class="url-highlight-inner"><template v-if="parts.hasScheme"><span class="url-part-protocol">{{ parts.protocol }}</span><span class="url-part-slashes">{{ parts.slashes }}</span><span class="url-part-host">{{ parts.host }}</span><span class="url-part-path">{{ parts.path }}</span></template><template v-else-if="modelValue"><span class="url-part-path">{{ modelValue }}</span></template><template v-else><span class="url-placeholder">{{ placeholder }}</span></template></div>
      </div>
      <input
        ref="inputRef"
        class="url-input-native"
        :value="modelValue"
        :placeholder="placeholder"
        spellcheck="false"
        autocomplete="off"
        @input="onUrlInput"
        @scroll="syncHighlightScroll"
        @keydown="onUrlKeydown"
        @keyup="syncHighlightScroll"
        @select="syncHighlightScroll"
        @click="syncHighlightScroll"
        @focus="onUrlFocus"
        @blur="onUrlBlur"
      />
    </div>
    <ul
      v-if="hintOpen && filteredVars.length"
      class="url-var-hint-list"
    >
      <li
        v-for="(v, idx) in filteredVars"
        :key="v.key"
        class="url-var-hint-item"
        :class="{ active: idx === hintIndex }"
        @mousedown.prevent="pickVariable(v.key)"
      >
        {{ v.key }}
      </li>
    </ul>
  </div>
</template>

<script setup>
import { ref, computed, nextTick, watch } from 'vue'
import { ArrowDown } from '@element-plus/icons-vue'
import { parseUrlParts } from '@/utils/requestModel'

const props = defineProps({
  modelValue: { type: String, default: '' },
  method: { type: String, default: 'GET' },
  methods: {
    type: /** @type {import('vue').PropType<string[]>} */ (Array),
    default: () => ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS'],
  },
  placeholder: { type: String, default: '输入请求地址' },
  methodClass: { type: Function, default: () => '' },
  variables: { type: /** @type {import('vue').PropType<import('@/utils/requestModel').Environment['variables']>} */ (Array), default: () => [] },
})

const emit = defineEmits(['update:modelValue', 'update:method', 'enter'])

const urlFocused = ref(false)
const inputRef = ref(null)
const highlightInnerRef = ref(null)
const hintOpen = ref(false)
const hintIndex = ref(0)
const hintFilter = ref('')

const parts = computed(() => parseUrlParts(props.modelValue))

/** 用 transform 跟随 input 内部滚动，避免双层各自滚动导致叠字 / 截断 / 滚动条 */
function syncHighlightScroll() {
  const input = inputRef.value
  const inner = highlightInnerRef.value
  if (!input || !inner) return
  const x = input.scrollLeft || 0
  inner.style.transform = x ? `translateX(${-x}px)` : ''
}

/** 触控板 / Shift+滚轮横向查看长 URL（不出现滚动条） */
function onUrlWheel(e) {
  const input = inputRef.value
  if (!input) return
  const dx = e.deltaX !== 0 ? e.deltaX : (e.shiftKey ? e.deltaY : 0)
  if (!dx) return
  const max = Math.max(0, input.scrollWidth - input.clientWidth)
  if (max <= 0) return
  e.preventDefault()
  input.scrollLeft = Math.min(max, Math.max(0, input.scrollLeft + dx))
  syncHighlightScroll()
}

watch(
  () => props.modelValue,
  () => nextTick(syncHighlightScroll),
)

const filteredVars = computed(() => {
  const q = hintFilter.value.toLowerCase()
  const list = (props.variables || []).filter((v) => v.key)
  if (!q) return list
  return list.filter((v) => v.key.toLowerCase().includes(q))
})

function getHintContext(text, cursor) {
  const before = text.slice(0, cursor)
  const idx = before.lastIndexOf('{{')
  if (idx < 0) return null
  const after = before.slice(idx + 2)
  if (after.includes('}}')) return null
  return { openAt: idx, filter: after }
}

function onMethodPick(m) {
  emit('update:method', m)
}

function onUrlInput(e) {
  emit('update:modelValue', e.target.value)
  const ctx = getHintContext(e.target.value, e.target.selectionStart ?? e.target.value.length)
  if (ctx) {
    hintFilter.value = ctx.filter
    hintIndex.value = 0
    hintOpen.value = true
  } else {
    hintOpen.value = false
  }
  nextTick(syncHighlightScroll)
}

function onUrlFocus() {
  urlFocused.value = true
}

function onUrlBlur() {
  urlFocused.value = false
  // 失焦时浏览器会把 input.scrollLeft 归零，高亮层一并复位到开头
  nextTick(syncHighlightScroll)
  setTimeout(() => { hintOpen.value = false }, 120)
}

function onUrlKeydown(e) {
  if (e.isComposing || e.keyCode === 229 || e.defaultPrevented) return
  // 选中补全项和提交地址共用 Enter，一次按键只做一件事。
  if (!hintOpen.value || !filteredVars.value.length) {
    if (e.key === 'Enter') {
      e.preventDefault()
      if (!e.repeat) emit('enter')
    }
    return
  }
  if (e.key === 'ArrowDown') {
    e.preventDefault()
    hintIndex.value = (hintIndex.value + 1) % filteredVars.value.length
  } else if (e.key === 'ArrowUp') {
    e.preventDefault()
    hintIndex.value = (hintIndex.value - 1 + filteredVars.value.length) % filteredVars.value.length
  } else if (e.key === 'Enter' || e.key === 'Tab') {
    e.preventDefault()
    pickVariable(filteredVars.value[hintIndex.value].key)
  } else if (e.key === 'Escape') {
    hintOpen.value = false
  }
}

function pickVariable(key) {
  const el = inputRef.value
  if (!el) return
  const text = props.modelValue ?? ''
  const cursor = el.selectionStart ?? text.length
  const ctx = getHintContext(text, cursor)
  if (!ctx) return
  const insert = `${key}}}`
  const next = text.slice(0, ctx.openAt + 2) + insert + text.slice(cursor)
  emit('update:modelValue', next)
  hintOpen.value = false
  nextTick(() => {
    const pos = ctx.openAt + 2 + insert.length
    el.focus()
    el.setSelectionRange(pos, pos)
  })
}

function focusUrl() {
  inputRef.value?.focus()
}
</script>

<style scoped>
.method-url-bar {
  flex: 1;
  min-width: 200px;
  display: flex;
  align-items: stretch;
  height: var(--ui-control-height-main);
  border: 1px solid var(--border-color);
  border-radius: 6px;
  background: var(--input-bg);
  overflow: visible;
  position: relative;
  transition: border-color 0.15s, box-shadow 0.15s;
}

.method-url-bar.focused {
  border-color: var(--primary-color);
  box-shadow: 0 0 0 1px color-mix(in srgb, var(--primary-color) 25%, transparent);
}

.method-trigger {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
  padding: 0 10px 0 12px;
  border: none;
  background: transparent;
  cursor: pointer;
  font-size: 15px;
  font-weight: 700;
  font-family: inherit;
  line-height: 1;
}

.method-trigger:hover {
  background: var(--tree-hover);
}

.method-label {
  min-width: 36px;
  text-align: left;
}

.method-chevron {
  font-size: 13px;
  opacity: 0.65;
}

.method-url-divider {
  width: 1px;
  align-self: stretch;
  margin: 6px 0;
  background: var(--border-color);
  flex-shrink: 0;
}

.url-field {
  position: relative;
  flex: 1;
  min-width: 0;
  cursor: text;
  overflow: hidden;
  border-radius: 0 6px 6px 0;
}

.url-highlight-layer,
.url-input-native {
  position: absolute;
  inset: 0;
  padding: 0 11px;
  font-size: 15px;
  line-height: calc(var(--ui-control-height-main) - 2px);
  font-family: var(--font-sans);
  white-space: nowrap;
  overflow: hidden;
  border: none;
  margin: 0;
  box-sizing: border-box;
}

.url-highlight-layer {
  pointer-events: none;
  display: flex;
  align-items: center;
}

.url-highlight-inner {
  flex-shrink: 0;
  white-space: nowrap;
  line-height: calc(var(--ui-control-height-main) - 2px);
  will-change: transform;
}

.url-part-protocol {
  color: #2aa198;
}
.url-part-slashes {
  color: var(--secondary-text);
}
.url-part-host {
  color: #d33682;
}
.url-part-path {
  color: #268bd2;
}

.url-placeholder {
  color: var(--secondary-text);
  opacity: 0.72;
}

:root.dark .url-part-protocol {
  color: #34d399;
}
:root.dark .url-part-host {
  color: #f472b6;
}
:root.dark .url-part-path {
  color: #60a5fa;
}

.url-input-native {
  width: 100%;
  background: transparent;
  color: transparent;
  -webkit-text-fill-color: transparent;
  caret-color: var(--editor-text-color);
  outline: none;
}

/* 全选时全局 ::selection 会给透明 input 上色，与高亮层叠成双影 */
.url-input-native::selection {
  background: var(--selection-bg);
  color: transparent;
  -webkit-text-fill-color: transparent;
}

.url-input-native::-moz-selection {
  background: var(--selection-bg);
  color: transparent;
}

.url-input-native::placeholder {
  /* 占位符由高亮层绘制，避免与透明 input 叠字 */
  color: transparent;
  -webkit-text-fill-color: transparent;
  opacity: 0;
}

.url-var-hint-list {
  position: absolute;
  top: calc(100% + 4px);
  left: 0;
  right: 0;
  z-index: 40;
  margin: 0;
  padding: 4px 0;
  list-style: none;
  max-height: 160px;
  overflow: auto;
  background: var(--menu-bg);
  border: 1px solid var(--border-color);
  border-radius: 6px;
}

.url-var-hint-item {
  padding: 6px 12px;
  font-size: 13px;
  font-family: var(--font-mono);
  color: var(--primary-color);
  cursor: pointer;
}

.url-var-hint-item:hover,
.url-var-hint-item.active {
  background: var(--menu-hover-bg);
}

.method-get,
.method-option.method-get { color: var(--method-get-color); }
.method-post,
.method-option.method-post { color: var(--method-post-color); }
.method-put,
.method-option.method-put { color: var(--method-put-color); }
.method-patch,
.method-option.method-patch { color: var(--method-patch-color); }
.method-delete,
.method-option.method-delete { color: var(--method-delete-color); }
.method-head,
.method-options,
.method-option.method-head,
.method-option.method-options { color: var(--method-other-color); }
</style>

<style>
.request-method-dropdown.el-popper {
  background: var(--menu-bg) !important;
  border: 1px solid var(--menu-border) !important;
}

.request-method-dropdown .el-dropdown-menu {
  background: var(--menu-bg);
  border: none;
  padding: 4px 0;
}

.request-method-dropdown .el-dropdown-menu__item {
  font-size: 14px;
  font-weight: 700;
  padding: 8px 20px;
  line-height: 1.2;
}

.request-method-dropdown .el-dropdown-menu__item:hover,
.request-method-dropdown .el-dropdown-menu__item:focus {
  background: var(--menu-hover-bg);
}

.request-method-dropdown .el-dropdown-menu__item.active {
  background: var(--primary-muted-bg);
}
</style>
