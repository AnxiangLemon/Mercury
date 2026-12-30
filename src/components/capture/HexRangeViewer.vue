<script setup>
import { computed, nextTick, ref, watch } from 'vue';
import { copyText } from '@/utils/cryptUtils';

const props = defineProps({
  /** hex 字符串（可含空白） */
  hex: { type: String, default: '' },
  /** { offset, length } 字节区间，半开 [offset, offset+length) */
  highlight: { type: Object, default: null },
  bytesPerRow: { type: Number, default: 16 },
  showAscii: { type: Boolean, default: false },
  /** true 时提供上一页/下一页（没有协议树可跳转时用） */
  pageable: { type: Boolean, default: false },
  /** true 时提供“显示全部”，一次性渲染完整 Hex */
  expandable: { type: Boolean, default: false },
  /** true 时提供“复制 Hex”（复制完整数据，不受窗口限制） */
  copyable: { type: Boolean, default: false },
  /** 单次渲染窗口字节数；详情正文可调大 */
  windowSize: { type: Number, default: 4096 },
});

/** 大包只渲染窗口，避免一次挂载数万 span 卡顿 */
const rootRef = ref(null);
const pageIndex = ref(0);
const expanded = ref(false);
const renderWindow = computed(() => Math.max(1024, Number(props.windowSize) || 4096));

const cleanHex = computed(() => {
  const raw = String(props.hex || '');
  // `wrapHexForDisplay` 会在末尾追加“已截断”说明；截断说明里的数字不能当成 hex。
  const cut = raw.indexOf('\n…');
  const body = cut >= 0 ? raw.slice(0, cut) : raw;
  return body.replace(/[^0-9a-fA-F]/g, '').toLowerCase();
});

const byteCount = computed(() => (cleanHex.value.length / 2) | 0);

const hlStart = computed(() => {
  const hl = props.highlight;
  if (!hl || hl.length == null || hl.length <= 0) return -1;
  const off = Number(hl.offset);
  return Number.isFinite(off) && off >= 0 ? off : -1;
});

const hlEnd = computed(() => {
  if (hlStart.value < 0) return -1;
  return hlStart.value + Number(props.highlight.length);
});

const pageCount = computed(() =>
  Math.max(1, Math.ceil(byteCount.value / renderWindow.value)),
);

const windowStart = computed(() => {
  const n = byteCount.value;
  if (expanded.value) return 0;
  if (n <= renderWindow.value) return 0;
  if (props.pageable) {
    const page = Math.min(Math.max(pageIndex.value, 0), pageCount.value - 1);
    return page * renderWindow.value;
  }
  if (hlStart.value >= 0) {
    const prefer = hlStart.value - Math.floor(renderWindow.value / 4);
    return Math.max(0, Math.min(n - renderWindow.value, prefer));
  }
  return 0;
});

const windowEnd = computed(() =>
  expanded.value
    ? byteCount.value
    : Math.min(byteCount.value, windowStart.value + renderWindow.value),
);

const truncated = computed(() => !expanded.value && byteCount.value > renderWindow.value);

const rows = computed(() => {
  const per = Math.max(1, props.bytesPerRow | 0);
  const h = cleanHex.value;
  const start = windowStart.value;
  const end = windowEnd.value;
  const out = [];
  for (let i = start; i < end; i += per) {
    const cells = [];
    const rowEnd = Math.min(i + per, end);
    for (let j = i; j < rowEnd; j++) {
      cells.push({
        byte: h.slice(j * 2, j * 2 + 2),
        index: j,
      });
    }
    let ascii = '';
    for (let j = i; j < rowEnd; j++) {
      const b = parseInt(h.slice(j * 2, j * 2 + 2), 16);
      ascii += b >= 32 && b < 127 ? String.fromCharCode(b) : '.';
    }
    out.push({ offset: i, cells, ascii });
  }
  return out;
});

function isHighlighted(index) {
  return hlStart.value >= 0 && index >= hlStart.value && index < hlEnd.value;
}

function formatOffset(n) {
  return n.toString(16).padStart(4, '0');
}

function turnPage(delta) {
  pageIndex.value = Math.min(
    Math.max(0, pageIndex.value + delta),
    Math.max(0, pageCount.value - 1),
  );
}

async function copyHex() {
  await copyText(cleanHex.value);
}

watch(
  () => props.hex,
  () => {
    pageIndex.value = 0;
    expanded.value = false;
  },
);

watch(
  () => hlStart.value,
  (offset) => {
    if (props.pageable && offset >= 0) {
      pageIndex.value = Math.floor(offset / renderWindow.value);
    }
  },
);

watch(
  () => [hlStart.value, hlEnd.value, cleanHex.value, windowStart.value],
  async () => {
    if (hlStart.value < 0) return;
    if (hlStart.value < windowStart.value || hlStart.value >= windowEnd.value) return;
    await nextTick();
    const el = rootRef.value?.querySelector?.(`[data-byte="${hlStart.value}"]`);
    el?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  },
);
</script>

<template>
  <div ref="rootRef" class="hex-range-viewer">
    <div v-if="!byteCount" class="hex-range-empty">（空）</div>
    <div v-else-if="truncated || expanded || copyable" class="hex-range-hint">
      <span v-if="truncated">共 {{ byteCount }} 字节，显示 {{ windowStart }}–{{ windowEnd - 1 }}</span>
      <span v-else>共 {{ byteCount }} 字节{{ expanded ? '（已全部显示）' : '' }}</span>
      <template v-if="pageable && truncated">
        <span class="hex-range-pager">
          <el-button link size="small" :disabled="pageIndex <= 0" @click="turnPage(-1)">上一页</el-button>
          <span>{{ pageIndex + 1 }} / {{ pageCount }}</span>
          <el-button
            link
            size="small"
            :disabled="pageIndex >= pageCount - 1"
            @click="turnPage(1)"
          >下一页</el-button>
        </span>
      </template>
      <template v-else>
        <el-button
          v-if="expandable && truncated"
          link
          size="small"
          @click="expanded = true"
        >显示全部</el-button>
        <el-button v-if="copyable" link size="small" @click="copyHex">复制 Hex</el-button>
        <span v-if="truncated && !expandable && !pageable">（点协议树字段可跳转）</span>
      </template>
    </div>
    <div v-for="row in rows" :key="row.offset" class="hex-range-row">
      <span class="hex-range-off">{{ formatOffset(row.offset) }}</span>
      <span class="hex-range-bytes">
        <span
          v-for="cell in row.cells"
          :key="cell.index"
          class="hex-range-byte"
          :class="{ 'is-hl': isHighlighted(cell.index) }"
          :data-byte="cell.index"
        >{{ cell.byte }}</span>
      </span>
      <span v-if="showAscii" class="hex-range-ascii">{{ row.ascii }}</span>
    </div>
  </div>
</template>

<style scoped>
.hex-range-viewer {
  font-family: var(--font-mono) !important;
  font-size: var(--sniff-fs, 14px);
  line-height: 1.6;
  overflow: visible;
  max-height: none;
  padding: 0;
  background: transparent;
  border-radius: 0;
}

.hex-range-empty {
  color: var(--secondary-text);
}

.hex-range-hint {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 12px);
  margin-bottom: 4px;
}

.hex-range-pager {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.hex-range-row {
  display: flex;
  gap: 8px;
  white-space: nowrap;
}

.hex-range-off {
  flex: 0 0 36px;
  color: var(--secondary-text);
  user-select: none;
}

.hex-range-bytes {
  display: flex;
  flex-wrap: nowrap;
  gap: 0;
}

.hex-range-byte {
  display: inline-block;
  box-sizing: content-box;
  width: 2ch;
  text-align: center;
  border-radius: 0;
  padding: 0 1px;
}

.hex-range-byte.is-hl {
  background: color-mix(in srgb, var(--el-color-warning) 42%, var(--input-bg, #eef1f6));
  color: var(--editor-text-color);
  font-weight: 600;
}

.hex-range-ascii {
  flex: 0 0 auto;
  color: var(--secondary-text);
  margin-left: 8px;
  white-space: pre;
}

.hex-range-byte::selection {
  background: color-mix(in srgb, var(--el-color-primary) 38%, var(--input-bg, #eef1f6));
  color: inherit;
}
</style>
