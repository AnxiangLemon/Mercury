<template>
  <div class="hex-grid">
    <div class="hex-grid-bar">
      <span>{{ note }}</span>
      <span class="hex-grid-selection">{{ selectionLabel }}</span>
      <el-button size="small" text :disabled="!bytes.length" @click="copySelection('hex')">复制 Hex</el-button>
      <el-button size="small" text :disabled="!bytes.length" @click="copySelection('text')">复制文本</el-button>
      <el-button size="small" @click="close">返回文本</el-button>
    </div>
    <div class="hex-grid-main">
      <div
        ref="scroller"
        class="hex-grid-scroll"
        tabindex="0"
        role="grid"
        aria-label="Hex 网格"
        :aria-rowcount="rowCount"
        @scroll.passive="scrollTop = scroller.scrollTop"
        @keydown="onKeydown"
        @mousedown="onMouseDown"
      >
        <div class="hex-grid-head" aria-hidden="true">
          <span class="hex-offset">Offset</span>
          <span v-for="n in 16" :key="n" class="hex-cell">{{ (n - 1).toString(16).toUpperCase().padStart(2, '0') }}</span>
          <span class="hex-ascii">ASCII</span>
        </div>
        <div :style="{ height: `${rowCount * ROW_HEIGHT}px` }" class="hex-grid-space">
          <div v-for="row in rows" :key="row.offset" class="hex-row" role="row" :style="{ top: `${row.top}px` }">
            <span class="hex-offset">{{ row.label }}</span>
            <span v-for="cell in row.cells" :key="cell.at" class="hex-cell" :class="{ selected: cell.selected }" :data-at="cell.at">{{ cell.hex }}</span>
            <span v-for="n in 16 - row.cells.length" :key="`pad${n}`" class="hex-cell" />
            <span class="hex-ascii"><span v-for="cell in row.cells" :key="cell.at" class="hex-char" :class="{ selected: cell.selected }" :data-at="cell.at">{{ cell.char }}</span></span>
          </div>
        </div>
      </div>
      <aside class="hex-inspector" aria-label="字节解释">
        <el-radio-group v-model="little" size="small">
          <el-radio-button :value="true">小端</el-radio-button>
          <el-radio-button :value="false">大端</el-radio-button>
        </el-radio-group>
        <dl class="selectable">
          <template v-for="item in interpreted" :key="item.name"><dt>{{ item.name }}</dt><dd>{{ item.value }}</dd></template>
        </dl>
      </aside>
    </div>
  </div>
</template>

<script setup>
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { BYTES_PER_ROW, byteRangeToText, formatOffset, gridSource, interpretBytes, printable } from '@/utils/hexGrid'
import { formatHexBytes } from '@/utils/codecBytes'
import { copyText } from '@/utils/cryptUtils'
import { toastSuccess } from '@/utils/notification'

const props = defineProps({ text: { type: String, default: '' } })
/** close 携带选区对应的文本区间 [start, end] 或 null */
const emit = defineEmits(['close'])

const ROW_HEIGHT = 22
const scroller = ref(/** @type {HTMLDivElement | null} */ (null))
const scrollTop = ref(0)
const viewHeight = ref(600)
const little = ref(true)
const anchor = ref(0)
const focus = ref(0)
/** 只有用户选过才把选区带回文本 */
const touched = ref(false)

const source = computed(() => gridSource(props.text))
const bytes = computed(() => source.value.bytes)
const rowCount = computed(() => Math.ceil(bytes.value.length / BYTES_PER_ROW))
const range = computed(() => {
  const last = bytes.value.length - 1
  return [Math.min(anchor.value, focus.value, last), Math.min(Math.max(anchor.value, focus.value), last)]
})
const note = computed(() => {
  const size = `${bytes.value.length.toLocaleString()} 字节`
  return source.value.kind === 'text' ? `${size} · 内容不是 Hex，按 UTF-8 显示` : size
})
const selectionLabel = computed(() => {
  if (!bytes.value.length) return ''
  const [start, end] = range.value
  return `0x${start.toString(16).toUpperCase()}${end > start ? `–0x${end.toString(16).toUpperCase()}` : ''} · ${end - start + 1} 字节`
})
const rows = computed(() => {
  const first = Math.max(0, Math.floor(scrollTop.value / ROW_HEIGHT) - 6)
  const last = Math.min(rowCount.value, first + Math.ceil(viewHeight.value / ROW_HEIGHT) + 12)
  const [start, end] = range.value
  const out = []
  for (let row = first; row < last; row++) {
    const offset = row * BYTES_PER_ROW
    out.push({
      offset,
      top: row * ROW_HEIGHT,
      label: formatOffset(offset),
      cells: Array.from(bytes.value.subarray(offset, offset + BYTES_PER_ROW), (byte, i) => ({
        at: offset + i, hex: byte.toString(16).padStart(2, '0').toUpperCase(), char: printable(byte), selected: offset + i >= start && offset + i <= end,
      })),
    })
  }
  return out
})
const interpreted = computed(() => interpretBytes(bytes.value, range.value[0], range.value[1] - range.value[0] + 1, little.value))

function moveTo(position, extend) {
  touched.value = true
  focus.value = Math.max(0, Math.min(bytes.value.length - 1, position))
  if (!extend) anchor.value = focus.value
  const el = scroller.value
  const top = Math.floor(focus.value / BYTES_PER_ROW) * ROW_HEIGHT
  const visible = el.clientHeight - ROW_HEIGHT * 2
  if (top < el.scrollTop) el.scrollTop = top
  else if (top > el.scrollTop + visible) el.scrollTop = top - visible
}

function cellAt(event) {
  const at = event.target?.closest?.('[data-at]')?.dataset.at
  return at == null ? -1 : Number(at)
}
function onMouseDown(event) {
  const at = cellAt(event)
  if (event.button !== 0 || at < 0) return
  event.preventDefault()
  scroller.value.focus({ preventScroll: true })
  moveTo(at, event.shiftKey)
  document.addEventListener('mousemove', onDrag)
  document.addEventListener('mouseup', stopDrag, { once: true })
}
function onDrag(event) {
  const at = cellAt(event)
  if (at >= 0) focus.value = at
}
function stopDrag() {
  document.removeEventListener('mousemove', onDrag)
}

function onKeydown(event) {
  if (!bytes.value.length) return
  const page = Math.max(1, Math.floor(viewHeight.value / ROW_HEIGHT) - 2) * BYTES_PER_ROW
  const row = focus.value - (focus.value % BYTES_PER_ROW)
  const ctrl = event.ctrlKey || event.metaKey
  if (ctrl && event.key.toLowerCase() === 'a') {
    event.preventDefault()
    touched.value = true
    anchor.value = 0
    focus.value = bytes.value.length - 1
    return
  }
  if (ctrl && event.key.toLowerCase() === 'c') {
    event.preventDefault()
    void copySelection('hex')
    return
  }
  const target = {
    ArrowLeft: focus.value - 1,
    ArrowRight: focus.value + 1,
    ArrowUp: focus.value - BYTES_PER_ROW,
    ArrowDown: focus.value + BYTES_PER_ROW,
    PageUp: focus.value - page,
    PageDown: focus.value + page,
    Home: ctrl ? 0 : row,
    End: ctrl ? bytes.value.length - 1 : row + BYTES_PER_ROW - 1,
  }[event.key]
  if (target == null) return
  event.preventDefault()
  moveTo(target, event.shiftKey)
}

async function copySelection(kind) {
  const [start, end] = range.value
  const part = bytes.value.subarray(start, end + 1)
  if (await copyText(kind === 'hex' ? formatHexBytes(part) : new TextDecoder().decode(part))) toastSuccess(`已复制 ${part.length} 字节`)
}

function close() {
  const [start, end] = range.value
  emit('close', touched.value ? byteRangeToText(props.text, source.value.kind, start, end + 1) : null)
}

let observer
onMounted(async () => {
  observer = new ResizeObserver(([entry]) => { viewHeight.value = entry.contentRect.height })
  observer.observe(scroller.value)
  await nextTick()
  scroller.value?.focus({ preventScroll: true })
})
onBeforeUnmount(() => {
  observer?.disconnect()
  stopDrag()
})
</script>

<style scoped>
.hex-grid { flex: 1; min-height: 0; display: flex; flex-direction: column; background: var(--input-bg); color: var(--editor-text-color); }
.hex-grid-bar { display: flex; align-items: center; gap: 8px; flex-shrink: 0; min-height: 34px; padding: 0 10px; border-bottom: 1px solid var(--divider-color); font-size: 12px; color: var(--secondary-text); white-space: nowrap; overflow: hidden; }
.hex-grid-bar .el-button { margin: 0; }
.hex-grid-selection { margin-left: auto; font-variant-numeric: tabular-nums; }
.hex-grid-main { flex: 1; min-height: 0; display: flex; }
.hex-grid-scroll { flex: 1; min-width: 0; overflow: auto; outline: none; user-select: none; font: 13px/22px var(--font-mono); cursor: text; }
.hex-grid-head { position: sticky; top: 0; z-index: 1; background: var(--input-bg); color: var(--secondary-text); }
.hex-grid-head, .hex-row { display: flex; width: max-content; height: 22px; padding: 0 12px; }
.hex-grid-space { position: relative; min-width: 690px; }
.hex-row { position: absolute; left: 0; }
.hex-offset { width: 84px; flex-shrink: 0; color: var(--secondary-text); }
.hex-cell { width: 25px; flex-shrink: 0; text-align: center; }
.hex-cell:nth-child(9) { width: 35px; padding-right: 10px; box-sizing: border-box; }
.hex-ascii { padding-left: 14px; white-space: pre; }
.hex-char { display: inline-block; width: 8.5px; text-align: center; }
.hex-cell.selected, .hex-char.selected { background: color-mix(in srgb, var(--primary-color) 28%, transparent); }
.hex-inspector { width: 250px; flex-shrink: 0; padding: 10px 12px; overflow: auto; border-left: 1px solid var(--divider-color); font-size: 12px; }
.hex-inspector dl { margin: 10px 0 0; }
.hex-inspector dt { color: var(--secondary-text); }
.hex-inspector dd { margin: 0 0 6px; font-family: var(--font-mono); overflow-wrap: anywhere; }
@media (max-width: 860px) { .hex-inspector { width: 180px; } }
</style>
