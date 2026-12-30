<template>
  <div v-if="visible" class="dissect-session-panel">
    <div class="dsp-header">
      <div class="dsp-header-left">
        <span class="dsp-title">{{ panelTitle }}</span>
        <span v-if="liveActive" class="dsp-live">
          <span class="dsp-live-dot" />
          实时
        </span>
        <span v-if="needMoreHint" class="dsp-hint">{{ needMoreHint }}</span>
      </div>
      <div class="dsp-header-right">
        <button type="button" class="dsp-close" title="关闭面板" @click="emit('close')">
          <el-icon :size="16"><Close /></el-icon>
        </button>
      </div>
    </div>

    <div class="dsp-body">
      <DissectFrameList
        :rows="rows"
        :selected-index="selectedIndex"
        :selected-row-id="selectedRowId"
        :live-active="liveActive"
        :format-time-short="formatTimeShort"
        @select-frame="selectFrame"
        @select-row="selectRow"
      />
      <DissectFrameDetail
        :frame="selectedFrame"
        :frame-index="selectedFrame ? selectedIndex : -1"
        :frame-count="frames.length"
        :packet-row="selectedPacketRow"
        :format-time-short="formatTimeShort"
        @select-frame="selectFrame"
      />
    </div>
  </div>
</template>

<script setup>
import { computed, ref } from 'vue';
import { Close } from '@element-plus/icons-vue';
import DissectFrameDetail from './DissectFrameDetail.vue';
import DissectFrameList from './DissectFrameList.vue';

const props = defineProps({
  visible: { type: Boolean, default: false },
  connKey: { type: String, default: '' },
  frames: { type: Array, default: () => [] },
  rows: { type: /** @type {import('vue').PropType<import('@/utils/dissectTimeline').TimelineRow[]>} */ (Array), default: () => [] },
  selectedIndex: { type: Number, default: -1 },
  /** 网卡监听中且解析会话未关时才为 true */
  liveActive: { type: Boolean, default: false },
  needMoreHint: { type: String, default: '' },
  dissectorName: { type: String, default: '' },
  formatTimeShort: { type: Function, required: true },
});

const panelTitle = computed(() => String(props.dissectorName || '').trim() || '协议解析');

const emit = defineEmits(['close', 'update:selectedIndex']);
const selectedRowId = ref('');

const selectedFrame = computed(() => props.frames[props.selectedIndex] || null);
const selectedPacketRow = computed(
  () => props.rows.find((row) => row.id === selectedRowId.value) || null,
);

function selectFrame(idx) {
  selectedRowId.value = '';
  emit('update:selectedIndex', idx);
}

function selectRow(id) {
  selectedRowId.value = id;
  emit('update:selectedIndex', -1);
}
</script>

<style scoped>
.dsp-header-right {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.dsp-close {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--secondary-text);
  cursor: pointer;
}

.dsp-close:hover {
  background: var(--panel-bg, rgba(0, 0, 0, 0.06));
  color: var(--editor-text-color);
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

/* Protocol workspace — 实色底，不跟随暗色玻璃透明 */
.dissect-session-panel {
  position: absolute;
  inset: 0;
  z-index: 20;
  display: flex;
  flex-direction: column;
  isolation: isolate;
  border-left: 1px solid var(--border-color, rgba(0, 0, 0, 0.08));
  --dsp-solid: var(--dialog-solid-bg, var(--app-backdrop-base, var(--bg-color)));
  --dsp-surface: var(--dsp-solid);
  --dsp-raised: color-mix(in srgb, var(--dsp-solid) 90%, var(--text-color) 10%);
  --dsp-line: color-mix(in srgb, var(--border-color) 55%, var(--dsp-solid));
  color: var(--text-color);
  background: var(--dsp-solid);
}

.dsp-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  border-bottom: 1px solid var(--border-color, rgba(0, 0, 0, 0.08));
  flex-shrink: 0;
  min-height: 44px;
  box-sizing: border-box;
  padding: 8px 16px;
  border-bottom-color: var(--dsp-line);
  background: var(--dsp-solid);
}

.dsp-header-left {
  display: flex;
  align-items: center;
  min-width: 0;
  flex-wrap: nowrap;
  gap: 10px;
}

.dsp-title {
  color: var(--text-color);
  font-size: var(--sniff-fs-lg, 16px);
  font-weight: 650;
  letter-spacing: -0.01em;
}

.dsp-live {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--el-color-success);
  font-weight: 600;
  padding: 2px 7px;
  border-radius: 999px;
  background: var(--status-success-bg);
  font-size: var(--sniff-fs-xs, 12px);
  letter-spacing: 0.03em;
}

.dsp-live-dot {
  border-radius: 50%;
  background: var(--el-color-success);
  width: 6px;
  height: 6px;
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--el-color-success) 14%, transparent);
}

.dsp-hint {
  font-size: var(--sniff-fs-sm, 13px);
  color: var(--secondary-text);
  overflow: hidden;
  max-width: 280px;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dsp-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: row;
  background: var(--dsp-surface);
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

@media (max-width: 680px) {
  .dsp-body {
    overflow: auto;
    flex-direction: column;
  }

  .dsp-hint {
    display: none;
  }
}
</style>
