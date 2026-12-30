<template>
  <div class="dsp-list">
    <div class="dsp-toolbar">
      <div class="dsp-list-columns" aria-hidden="true">
        <span>时间</span>
        <span>方向</span>
        <span>指令</span>
        <span>Label</span>
        <span>大小</span>
        <span>状态</span>
      </div>
    </div>
    <div v-if="rows.length === 0" class="dsp-empty dsp-list-empty">
      <span class="dsp-empty-icon">⌁</span>
      {{ liveActive ? '等待流量…' : '暂无解析结果' }}
    </div>
    <div v-for="row in rows" :key="row.id" class="dsp-packet-group">
      <div
        class="dsp-row dsp-packet-row"
        :class="{
          active: selectedRowId === row.id || row.frames.some(frameIsSelected),
          outbound: rowDirection(row) === 'out',
          expandable: row.frames.length > 1,
        }"
        @click="toggleRow(row)"
      >
        <span class="dsp-row-time">{{ formatTimeShort(row.timestamp) }}</span>
        <span
          class="dsp-dir-badge"
          :class="{ outbound: rowDirection(row) === 'out' }"
          :title="rowDirection(row) === 'out' ? '发送' : '接收'"
        >
          <el-icon :size="13">
            <TopRight v-if="rowDirection(row) === 'out'" />
            <BottomLeft v-else />
          </el-icon>
        </span>
        <strong
          class="dsp-row-cgi"
          :title="row.frames.length === 1 ? commandOf(primaryFrame(row)) || '' : ''"
        >
          {{ row.frames.length === 1 ? commandOf(primaryFrame(row)) || '—' : row.frames.length ? `${row.frames.length} 帧` : '—' }}
        </strong>
        <span
          class="dsp-row-label"
          :title="row.frames.length === 1 ? labelOf(primaryFrame(row)) : rowStatusLabel(row)"
        >
          {{ row.frames.length === 1 ? labelOf(primaryFrame(row)) : rowStatusLabel(row) }}
        </span>
        <span
          class="dsp-row-size"
          :title="row.mergedCount ? `已合并 ${row.mergedCount + 1} 个包，共 ${row.size} 字节` : `${row.size} 字节`"
        >{{ formatCompactBytes(row.size) }}</span>
        <span class="dsp-row-status">
          <span
            class="st-dot"
            :class="`st-${rowStatusKind(row)}`"
            :title="rowStatusLabel(row)"
          />
        </span>
      </div>
      <div v-if="row.frames.length > 1 && expandedRows.has(row.id)" class="dsp-frame-children">
        <div
          v-for="(frame, frameNo) in row.frames"
          :key="frame.frameId"
          class="dsp-frame-child"
          :class="{ active: frameIsSelected(frame) }"
          @click.stop="selectNestedFrame(frame)"
        >
          <span>#{{ frameNo + 1 }}</span>
          <strong class="dsp-frame-cgi" :title="commandOf(frame) || ''">{{ commandOf(frame) || '—' }}</strong>
          <span class="dsp-frame-label" :title="labelOf(frame)">{{ labelOf(frame) }}</span>
          <span>{{ sizeLabel(frame) }}</span>
          <span>{{ statusLabel(frame) }}</span>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref } from 'vue';
import { BottomLeft, TopRight } from '@element-plus/icons-vue';
import { commandOf, formatCompactBytes, labelOf, primaryFrame, rowDirection, rowStatusKind, rowStatusLabel, sizeLabel, statusLabel } from '@/utils/dissectFrame';

const props = defineProps({
  rows: { type: /** @type {import('vue').PropType<import('@/utils/dissectTimeline').TimelineRow[]>} */ (Array), default: () => [] },
  selectedIndex: { type: Number, default: -1 },
  selectedRowId: { type: String, default: '' },
  liveActive: { type: Boolean, default: false },
  formatTimeShort: { type: Function, required: true },
});
const emit = defineEmits(['select-frame', 'select-row']);
const expandedRows = ref(new Set());

function toggleRow(row) {
  if (!row?.frames?.length) {
    emit('select-row', row?.id || '');
    return;
  }
  if (row.frames.length === 1) {
    emit('select-frame', row.frames[0]._index);
    return;
  }
  const next = new Set(expandedRows.value);
  if (next.has(row.id)) next.delete(row.id);
  else next.add(row.id);
  expandedRows.value = next;
}

function selectNestedFrame(frame) {
  if (frame?._index >= 0) emit('select-frame', frame._index);
}

function frameIsSelected(frame) {
  return frame?._index === props.selectedIndex;
}
</script>

<style scoped>
.dsp-packet-row.expandable .dsp-row-cgi::after {
  content: '›';
  margin-left: 4px;
  color: var(--secondary-text);
}

.dsp-frame-children {
  border-bottom: 1px solid var(--border-color, rgba(0, 0, 0, 0.08));
  background: color-mix(in srgb, var(--bg-color) 94%, var(--text-color) 6%);
}

.dsp-frame-child {
  display: grid;
  grid-template-columns: 38px max-content minmax(0, 1fr) 48px 72px;
  gap: 6px;
  align-items: center;
  padding: 5px 12px 5px 46px;
  cursor: pointer;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-xs, 12px);
}

.dsp-frame-child:hover,
.dsp-frame-child.active {
  background: var(--panel-bg, rgba(0, 0, 0, 0.06));
  color: var(--text-color);
}

.dsp-frame-child .dsp-frame-cgi {
  overflow: visible;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}

.dsp-frame-child .dsp-frame-label {
  overflow: hidden;
  min-width: 0;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.st-dot.st-pending {
  background: var(--secondary-text);
  opacity: 0.35;
}

.st-dot.st-merged {
  background: var(--el-color-info);
  opacity: 0.8;
}

.st-dot.st-error {
  background: var(--el-color-danger);
  opacity: 1;
}

.dsp-empty {
  padding: 32px 16px;
  text-align: center;
  color: var(--secondary-text);
  font-size: var(--sniff-fs, 14px);
}

/* Protocol workspace — 实色底，不跟随暗色玻璃透明 */

.dsp-list {
  border-right: 1px solid var(--border-color, rgba(0, 0, 0, 0.08));
  font-size: var(--sniff-fs-sm, 13px);
  display: flex;
  flex: 0 0 clamp(460px, 32vw, 540px);
  width: clamp(460px, 32vw, 540px);
  min-width: 460px;
  max-width: 540px;
  flex-direction: column;
  overflow: auto;
  border-right-color: var(--dsp-line);
  background: var(--dsp-solid);
}

.dsp-toolbar {
  flex-shrink: 0;
  position: sticky;
  top: 0;
  z-index: 2;
  display: flex;
  align-items: stretch;
  flex-direction: column;
  flex-wrap: nowrap;
  gap: 0;
  /* 左右不垫 padding，与 .dsp-row / .dsp-list-columns 共用同一套列内边距 */
  padding: 0;
  border-bottom: 1px solid var(--dsp-line);
  background: var(--dsp-solid);
  backdrop-filter: none;
}

.dsp-list-columns,
.dsp-row {
  /* 指令按内容撑开完整显示；Label 吃剩余宽度并可省略 */
  --dsp-cols: 92px 28px max-content minmax(0, 1fr) 40px 32px;
  display: grid;
  grid-template-columns: var(--dsp-cols);
  gap: 6px;
  align-items: center;
  box-sizing: border-box;
  margin: 0;
  padding: 7px 10px;
}

.dsp-list-columns {
  margin-top: 2px;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 13px);
  font-weight: 600;
}

.dsp-list-columns span {
  min-width: 0;
  overflow: hidden;
  text-align: center;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dsp-list-columns span:first-child,
.dsp-list-columns span:nth-child(3),
.dsp-list-columns span:nth-child(4) {
  text-align: left;
}

.dsp-row {
  cursor: pointer;
  position: relative;
  padding-top: 6px;
  padding-bottom: 6px;
  border: 0;
  border-bottom: 1px solid var(--dsp-line);
  border-radius: 0;
  background: transparent;
}

.dsp-row:hover {
  background: var(--dsp-raised);
}

.dsp-row.active {
  background: var(--primary-muted-bg);
  box-shadow: inset 2px 0 0 var(--primary-color);
}

.dsp-dir-badge {
  display: inline-flex;
  justify-self: center;
  width: 22px;
  height: 22px;
  align-items: center;
  justify-content: center;
  border: none;
  border-radius: 999px;
  color: var(--capture-dir-in);
  background: color-mix(in srgb, var(--capture-dir-in) 16%, var(--dsp-solid));
  line-height: 1;
}

.dsp-dir-badge.outbound {
  color: var(--capture-dir-out);
  background: color-mix(in srgb, var(--capture-dir-out) 16%, var(--dsp-solid));
}

.dsp-dir-badge :deep(svg),
.dsp-direction-badge :deep(svg) {
  stroke-width: 2.6;
}

.dsp-row-size,
.dsp-row-status,
.dsp-dir-badge {
  justify-self: center;
  text-align: center;
}

.dsp-row-cgi {
  justify-self: start;
  overflow: visible;
  color: var(--text-color);
  font-size: var(--sniff-fs, 14px);
  font-weight: 650;
  font-variant-numeric: tabular-nums;
  text-align: left;
  white-space: nowrap;
}

.dsp-row-label {
  justify-self: stretch;
  overflow: hidden;
  min-width: 0;
  max-width: 100%;
  color: var(--text-color);
  font-family: var(--sniff-font);
  font-size: var(--sniff-fs, 14px);
  font-weight: 500;
  text-align: left;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dsp-row-size {
  color: var(--secondary-text);
  font-family: var(--sniff-font);
  font-size: var(--sniff-fs, 14px);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.dsp-row-time {
  justify-self: start;
  color: var(--secondary-text);
  font-family: var(--sniff-font);
  font-size: var(--sniff-fs, 14px);
  font-weight: 400;
  font-variant-numeric: tabular-nums;
  text-align: left;
  white-space: nowrap;
  overflow: hidden;
}

.dsp-row-status {
  display: flex;
  align-items: center;
  justify-content: center;
}

.st-dot {
  border-radius: 50%;
  background: var(--secondary-text);
  opacity: 0.45;
  width: 7px;
  height: 7px;
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--secondary-text) 10%, transparent);
}

.st-dot.st-ok {
  background: var(--el-color-success);
  opacity: 1;
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--el-color-success) 13%, transparent);
}

.st-dot.st-warn {
  background: var(--el-color-warning);
  opacity: 1;
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--el-color-warning) 13%, transparent);
}

.dsp-direction-badge.outbound {
  color: var(--capture-dir-out);
  background: color-mix(in srgb, var(--capture-dir-out) 16%, var(--dsp-solid));
}

.dsp-list-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
}

.dsp-empty-icon {
  display: grid;
  width: 34px;
  height: 34px;
  place-items: center;
  border-radius: 10px;
  color: var(--secondary-text);
  background: var(--dsp-raised);
  font-size: var(--sniff-fs-title, 18px);
}

@media (max-width: 860px) {
  .dsp-list {
    flex-basis: 420px;
    width: 420px;
    min-width: 400px;
    max-width: none;
  }

  .dsp-list-columns,
  .dsp-row {
    --dsp-cols: 88px 26px max-content minmax(0, 1fr) 34px 30px;
    gap: 4px;
    padding-right: 8px;
    padding-left: 8px;
  }

  .dsp-dir-badge {
    width: 20px;
    height: 20px;
  }
}

@media (max-width: 680px) {

  .dsp-list {
    width: 100%;
    min-width: 0;
    min-height: 250px;
    flex-basis: 42%;
    border-right: 0;
    border-bottom: 1px solid var(--dsp-line);
  }
}
</style>
