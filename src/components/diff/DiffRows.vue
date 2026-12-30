<template>
  <div class="diff-canvas" :style="{ height: `${total * rowHeight}px`, minWidth: canvasWidth }">
    <div class="diff-window" :style="{ transform: `translateY(${start * rowHeight}px)` }">
      <template v-for="(row, i) in rows" :key="start + i">
        <button
          v-if="row.kind === 'fold'"
          type="button"
          class="diff-fold"
          :style="rowStyle"
          @click="$emit('toggle-fold', row.id)"
        >
          <span class="diff-fold-label">⋯ {{ row.count }} 行相同 · 点击展开</span>
        </button>
        <div
          v-else
          class="diff-row"
          :class="[`diff-${cellKind(row)}`, { 'diff-nav-focus': start + i === focusIndex }]"
          :style="rowStyle"
        >
          <span class="diff-gutter" :style="{ flexBasis: gutterWidth }">{{ row[noKey] || '' }}</span>
          <span class="diff-mark">{{ MARKS[cellKind(row)] }}</span>
          <span v-if="row[segsKey]" class="diff-code"><span
            v-for="(seg, si) in row[segsKey]"
            :key="si"
            :class="seg.hit ? hitClass : null"
          >{{ seg.text }}</span></span>
          <span v-else class="diff-code">{{ cellText(row) }}</span>
        </div>
      </template>
    </div>
  </div>
</template>

<script setup>
import { computed } from 'vue'

const MARKS = { del: '-', add: '+', chg: '~' }

/**
 * @typedef {{ text: string, hit?: boolean }} Segment
 * @typedef {{ kind: 'eq' | 'add' | 'del' | 'chg', leftNo?: number, rightNo?: number,
 *   left?: string, right?: string, leftSegs?: Segment[], rightSegs?: Segment[] }} DiffRow
 * @typedef {{ kind: 'fold', id: number, count: number }} FoldRow
 */
const props = defineProps({
  side: { type: String, required: true },
  /** 当前需要渲染的行（完整列表的一个窗口） */
  rows: { type: /** @type {import('vue').PropType<(DiffRow | FoldRow)[]>} */ (Array), required: true },
  /** 窗口首行在完整列表中的下标 */
  start: { type: Number, required: true },
  total: { type: Number, required: true },
  rowHeight: { type: Number, required: true },
  /** 最长行列数与行号位数，用于固定宽度 */
  columns: { type: Number, required: true },
  digits: { type: Number, required: true },
  focusIndex: { type: Number, default: -1 },
})

defineEmits(['toggle-fold'])

const isLeft = props.side === 'left'
const noKey = isLeft ? 'leftNo' : 'rightNo'
const segsKey = isLeft ? 'leftSegs' : 'rightSegs'
const hitClass = isLeft ? 'diff-char-del' : 'diff-char-add'

const gutterWidth = computed(() => `calc(${Math.max(2, props.digits)}ch + 12px)`)
const canvasWidth = computed(() => `calc(${props.columns + Math.max(2, props.digits)}ch + 48px)`)
const rowStyle = computed(() => ({ height: `${props.rowHeight}px`, lineHeight: `${props.rowHeight}px` }))

function cellKind(row) {
  return row[noKey] ? row.kind : 'empty'
}

function cellText(row) {
  // eq 行两侧相同，后端只返回 left
  return (isLeft || row.kind === 'eq' ? row.left : row.right) || ''
}
</script>

<style scoped>
.diff-canvas {
  position: relative;
  /* 父级是 flex 列容器，不能被压缩到视口高度 */
  flex: none;
}

.diff-window {
  position: absolute;
  inset: 0 0 auto;
}

.diff-fold {
  display: block;
  width: 100%;
  box-sizing: border-box;
  margin: 0;
  padding: 0;
  border: none;
  background: color-mix(in srgb, var(--primary-color) 8%, var(--input-bg));
  color: var(--primary-color);
  font: inherit;
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}

.diff-fold-label {
  position: sticky;
  left: 12px;
}

.diff-fold:hover {
  background: color-mix(in srgb, var(--primary-color) 16%, var(--input-bg));
}

.diff-row {
  display: flex;
  box-sizing: border-box;
}

.diff-row.diff-nav-focus {
  box-shadow: inset 0 0 0 1px var(--primary-color);
}

.diff-gutter {
  flex: 0 0 auto;
  box-sizing: border-box;
  padding: 0 4px 0 8px;
  text-align: left;
  color: var(--secondary-text);
  opacity: 0.65;
  user-select: none;
  border-right: 1px solid color-mix(in srgb, var(--border-color) 70%, transparent);
  font-variant-numeric: tabular-nums;
}

.diff-mark {
  flex: 0 0 18px;
  text-align: center;
  user-select: none;
  font-weight: 700;
}

.diff-code {
  flex: 1;
  min-width: 0;
  padding: 0 10px 0 6px;
  white-space: pre;
}

.diff-del {
  background: color-mix(in srgb, var(--status-error-fg) 24%, transparent);
}
.diff-del .diff-mark {
  color: var(--status-error-fg);
}

.diff-add {
  background: color-mix(in srgb, var(--status-success-fg) 24%, transparent);
}
.diff-add .diff-mark {
  color: var(--status-success-fg);
}

.diff-chg {
  background: color-mix(in srgb, var(--status-warning-fg) 20%, transparent);
}
.diff-chg .diff-mark {
  color: var(--status-warning-fg);
}

.diff-char-del,
.diff-char-add {
  color: var(--text-color);
  border-radius: 2px;
  font-weight: 600;
}
.diff-char-del {
  background: color-mix(in srgb, var(--status-error-fg) 28%, transparent);
}
.diff-char-add {
  background: color-mix(in srgb, var(--status-success-fg) 28%, transparent);
}
</style>
