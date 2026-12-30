<template>
  <div ref="rootRef" class="request-var-field" :class="{ multiline, 'is-code': code, 'is-highlighted': highlighted }">
    <div v-if="code" class="code-gutter" aria-hidden="true"><pre :style="{ transform: `translateY(-${scrollTop}px)` }">{{ lineNumbers }}</pre></div>
    <div v-if="highlighted" ref="highlightRef" class="code-highlight" aria-hidden="true"><pre v-html="coloredText" /></div>
    <textarea
      v-if="multiline"
      ref="fieldRef"
      class="request-var-textarea"
      :class="inputClass"
      :value="modelValue"
      :placeholder="placeholder"
      :rows="rows"
      :wrap="code ? 'off' : 'soft'"
      :aria-label="code ? '请求体代码编辑器' : undefined"
      spellcheck="false"
      @scroll="syncScroll"
      @input="onInput"
      @keydown="onKeydown"
      @blur="onBlur"
    />
    <input
      v-else
      ref="fieldRef"
      class="request-var-input"
      :class="inputClass"
      type="text"
      :value="modelValue"
      :placeholder="placeholder"
      spellcheck="false"
      @input="onInput"
      @keydown="onKeydown"
      @blur="onBlur"
    />
    <ul
      v-if="hintOpen && filteredVars.length"
      class="request-var-hint-list"
      :style="hintStyle"
    >
      <li
        v-for="(v, idx) in filteredVars"
        :key="v.key"
        class="request-var-hint-item"
        :class="{ active: idx === hintIndex }"
        @mousedown.prevent="pickVariable(v.key)"
      >
        <span class="var-key">{{ v.key }}</span>
        <span class="var-val">{{ v.value }}</span>
      </li>
    </ul>
  </div>
</template>

<script setup>
import { ref, computed, nextTick } from 'vue'
import { highlightJson } from '@/utils/jsonEditor'

const props = defineProps({
  modelValue: { type: String, default: '' },
  variables: { type: /** @type {import('vue').PropType<import('@/utils/requestModel').Environment['variables']>} */ (Array), default: () => [] },
  placeholder: { type: String, default: '' },
  multiline: { type: Boolean, default: false },
  rows: { type: Number, default: 8 },
  inputClass: { type: String, default: '' },
  code: Boolean,
  json: Boolean,
})

const emit = defineEmits(['update:modelValue'])

const rootRef = ref(null)
const fieldRef = ref(null)
const hintOpen = ref(false)
const hintIndex = ref(0)
const hintFilter = ref('')
const hintStyle = ref({})
const scrollTop = ref(0)
const highlightRef = ref(null)
const highlighted = computed(() => props.code && props.json && props.modelValue.length <= 100000)
const coloredText = computed(() => highlighted.value ? highlightJson(props.modelValue) : '')
const lineNumbers = computed(() => Array.from({ length: Math.min(10000, props.modelValue.split('\n').length) }, (_, i) => i + 1).join('\n'))
function syncScroll() {
  scrollTop.value = fieldRef.value?.scrollTop || 0
  if (highlightRef.value && fieldRef.value) {
    highlightRef.value.scrollTop = fieldRef.value.scrollTop
    highlightRef.value.scrollLeft = fieldRef.value.scrollLeft
  }
}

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

function updateHintPosition() {
  nextTick(() => {
    const el = fieldRef.value
    const root = rootRef.value
    if (!el || !root) return
    const rect = el.getBoundingClientRect()
    if (props.code) {
      const line = el.value.slice(0, el.selectionStart).split('\n').length
      hintStyle.value = {
        top: `${Math.max(8, Math.min(line * 22 + 18 - el.scrollTop, root.clientHeight - 190))}px`,
        left: '52px',
        width: 'calc(100% - 64px)',
        maxHeight: `${Math.max(60, Math.min(180, root.clientHeight - 16))}px`,
      }
      return
    }
    hintStyle.value = {
      top: `${rect.bottom - root.getBoundingClientRect().top + 4}px`,
      left: '0',
      minWidth: `${Math.max(rect.width, 200)}px`,
    }
  })
}

function openHint(filter) {
  hintFilter.value = filter
  hintIndex.value = 0
  hintOpen.value = true
  updateHintPosition()
}

function closeHint() {
  hintOpen.value = false
  hintFilter.value = ''
  hintIndex.value = 0
}

function onInput(e) {
  const val = e.target.value
  emit('update:modelValue', val)
  const ctx = getHintContext(val, e.target.selectionStart ?? val.length)
  if (ctx) openHint(ctx.filter)
  else closeHint()
}

function onKeydown(e) {
  if (!hintOpen.value || !filteredVars.value.length) return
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
    closeHint()
  }
}

function onBlur() {
  setTimeout(closeHint, 120)
}

function pickVariable(key) {
  const el = fieldRef.value
  if (!el) return
  const text = props.modelValue ?? ''
  const cursor = el.selectionStart ?? text.length
  const ctx = getHintContext(text, cursor)
  if (!ctx) return
  const insert = `${key}}}`
  const next = text.slice(0, ctx.openAt + 2) + insert + text.slice(cursor)
  emit('update:modelValue', next)
  closeHint()
  nextTick(() => {
    const pos = ctx.openAt + 2 + insert.length
    el.focus()
    el.setSelectionRange(pos, pos)
  })
}
</script>

<style scoped>
.request-var-field {
  position: relative;
  width: 100%;
}

.request-var-field.multiline {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

.request-var-input {
  width: 100%;
}

.request-var-textarea {
  width: 100%;
  flex: 1;
  min-height: 120px;
  font-family: var(--font-sans);
  font-size: 14px;
  line-height: 1.5;
  padding: 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
  color: var(--editor-text-color);
  resize: vertical;
  box-sizing: border-box;
}

.request-var-textarea::placeholder {
  font-family: var(--font-sans);
}

.request-var-textarea.request-body-editor-fill {
  flex: 1;
  min-height: 0;
  height: 100%;
  resize: none;
  font-family: var(--font-mono);
  font-size: var(--ui-base-font-size);
  line-height: 1.6;
  -webkit-font-smoothing: antialiased;
  text-rendering: optimizeLegibility;
}

.request-var-hint-list {
  position: absolute;
  z-index: 30;
  margin: 0;
  padding: 4px 0;
  list-style: none;
  max-height: 180px;
  overflow: auto;
  background: var(--menu-bg);
  border: 1px solid var(--border-color);
  border-radius: 6px;
}

.request-var-hint-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 12px;
  font-size: 13px;
  cursor: pointer;
}

.request-var-hint-item:hover,
.request-var-hint-item.active {
  background: var(--menu-hover-bg);
}

.var-key {
  font-family: var(--font-mono);
  color: var(--primary-color);
  flex-shrink: 0;
}

.var-val {
  color: var(--secondary-text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>

<style scoped>
.is-code { overflow: hidden; border: 1px solid var(--border-color); border-radius: var(--ui-radius); background: var(--input-bg); }
.is-code:focus-within { border-color: var(--primary-color); }
.is-code .request-var-textarea { position: relative; z-index: 1; padding: 12px 12px 12px 52px; border: 0; background: transparent; font: 13px/22px var(--font-mono); tab-size: 2; white-space: pre; overflow-wrap: normal; }
.code-gutter { position: absolute; inset: 0 auto 0 0; width: 40px; overflow: hidden; border-right: 1px solid var(--divider-color); color: var(--secondary-text); text-align: right; pointer-events: none; }
.code-gutter pre { margin: 0; padding: 12px 8px 12px 0; font: 12px/22px var(--font-mono); }
.code-highlight { position: absolute; inset: 0 0 0 40px; overflow: hidden; pointer-events: none; }
.code-highlight pre { width: max-content; min-width: 100%; box-sizing: border-box; margin: 0; padding: 12px; font: 13px/22px var(--font-mono); white-space: pre; tab-size: 2; }
.is-highlighted .request-var-textarea { color: transparent; caret-color: var(--editor-text-color); }
.code-highlight :deep(.json-key) { color: var(--primary-color); }
.code-highlight :deep(.json-string) { color: var(--status-success-fg); }
.code-highlight :deep(.json-literal) { color: var(--status-warning-fg); }
</style>
