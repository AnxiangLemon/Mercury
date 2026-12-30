<template>
  <div class="dsp-detail">
    <template v-if="frame">
      <div class="dsp-detail-head">
        <div class="dsp-detail-head-left">
          <div class="dsp-detail-title-row">
            <h2 class="dsp-detail-title">{{ title }}</h2>
            <span
              class="dsp-direction-badge"
              :class="{ outbound: isOutbound(frame) }"
              :title="directionLabel(frame)"
            >
              <el-icon :size="15">
                <TopRight v-if="isOutbound(frame)" />
                <BottomLeft v-else />
              </el-icon>
            </span>
            <span class="dsp-status-badge" :class="`is-${statusKind(frame)}`">
              <span class="st-dot" :class="`st-${statusKind(frame)}`" />
              {{ statusLabel(frame) }}
            </span>
          </div>
        </div>
        <div class="dsp-detail-nav" title="切换帧">
          <button
            type="button"
            class="dsp-nav-btn"
            title="上一帧"
            :disabled="frameIndex <= 0"
            @click="emit('select-frame', frameIndex - 1)"
          >
            <el-icon :size="14"><ArrowLeft /></el-icon>
          </button>
          <span class="dsp-detail-position">
            {{ frameIndex >= 0 ? frameIndex + 1 : 0 }}/{{ frameCount }}
          </span>
          <button
            type="button"
            class="dsp-nav-btn"
            title="下一帧"
            :disabled="frameIndex < 0 || frameIndex >= frameCount - 1"
            @click="emit('select-frame', frameIndex + 1)"
          >
            <el-icon :size="14"><ArrowRight /></el-icon>
          </button>
        </div>
      </div>

      <div class="dsp-detail-body">
        <div class="dsp-detail-scroll">
          <p v-for="(note, i) in frame.expert || []" :key="i" class="dsp-note" :class="`is-${note.severity}`">
            {{ note.message }}
          </p>
          <section v-if="headRows.length" class="dsp-card">
            <div class="dsp-card-head">
              <span>Head</span>
              <small>{{ headRows.length }} 项</small>
            </div>
            <table class="dsp-head-table">
              <thead>
                <tr>
                  <th>字段</th>
                  <th>值</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="row in headRows" :key="row.id">
                  <td class="dsp-head-name">{{ row.name }}</td>
                  <td class="dsp-head-value" :title="row.value">{{ row.value }}</td>
                </tr>
              </tbody>
            </table>
          </section>
          <section v-else-if="frame.tree?.length" class="dsp-card">
            <div class="dsp-card-head"><span>字段</span></div>
            <ProtocolTree :nodes="frame.tree" @copy-hex="copyNode" @copy-row="copyNode" @copy-subtree="copyTree" />
          </section>
          <section v-else class="dsp-card dsp-card-empty">暂无字段</section>

          <section class="dsp-card dsp-body-card" :class="{ collapsed: !bodyOpen }">
            <div class="dsp-card-head dsp-body-toggle" @click="bodyOpen = !bodyOpen">
              <span class="dsp-fold-icon" aria-hidden="true">{{ bodyOpen ? '▾' : '▸' }}</span>
              <span>Body</span>
              <small v-if="bodyLen">{{ formatCompactBytes(bodyLen) }}</small>
              <div class="dsp-body-actions" @click.stop>
                <button
                  v-if="bodyEditorText"
                  type="button"
                  class="dsp-copy-btn"
                  :disabled="!canParsePb || pbParsing"
                  @click="parseBodyPb"
                >{{ pbParsing ? '解析中…' : 'PB解析' }}</button>
                <button
                  v-if="bodyEditorText"
                  type="button"
                  class="dsp-copy-btn"
                  @click="copyBodyHex"
                >复制</button>
              </div>
            </div>
            <template v-if="bodyOpen">
              <div v-if="bodyEditorText || bodyRaw" class="dsp-body-editor">
                <DataTextEditor
                  v-model="bodyEditorText"
                  placeholder="Body"
                  empty-selection-uses-all
                  inline-tree-result
                />
              </div>
              <p v-else class="dsp-muted">暂无 Body 数据</p>
            </template>
          </section>
        </div>
      </div>
    </template>
    <template v-else-if="packetRow">
      <div class="dsp-detail-head">
        <div class="dsp-detail-head-left">
          <div class="dsp-detail-title-row">
            <h2 class="dsp-detail-title">{{ rowStatusLabel(packetRow) }}</h2>
            <span
              class="dsp-direction-badge"
              :class="{ outbound: rowDirection(packetRow) === 'out' }"
            >
              <el-icon :size="15">
                <TopRight v-if="rowDirection(packetRow) === 'out'" />
                <BottomLeft v-else />
              </el-icon>
            </span>
            <span class="dsp-status-badge">
              <span class="st-dot" :class="`st-${rowStatusKind(packetRow)}`" />
              {{ rowStatusLabel(packetRow) }}
            </span>
          </div>
          <span class="dsp-detail-summary">
            {{ formatTimeShort(packetRow.timestamp) }}
            · {{ packetRow.size }} 字节
          </span>
        </div>
      </div>
      <div class="dsp-detail-body">
        <div class="dsp-detail-scroll">
          <section class="dsp-card dsp-body-card">
            <div class="dsp-card-head">
              <span>原始 Payload</span>
              <small>{{ formatCompactBytes(packetRow.size) }}</small>
            </div>
            <div v-if="pendingBodyEditorText" class="dsp-body-editor">
              <DataTextEditor
                v-model="pendingBodyEditorText"
                placeholder="原始 Payload"
                empty-selection-uses-all
                inline-tree-result
              />
            </div>
            <p v-else class="dsp-muted">暂无 Payload 数据</p>
          </section>
        </div>
      </div>
    </template>
    <div v-else class="dsp-empty">选择左侧帧查看详情</div>
  </div>
</template>

<script setup>
import { computed, ref, watch } from 'vue';
import { ArrowLeft, ArrowRight, BottomLeft, TopRight } from '@element-plus/icons-vue';
import ProtocolTree from '@/components/capture/ProtocolTree.vue';
import DataTextEditor from '@/components/Data/DataTextEditor.vue';
import { DissectPbDecode, UnPbByHex } from '@/desktop/api';
import { copyText } from '@/utils/cryptUtils';
import { showNotification, toastWarning, toastError } from '@/utils/notification';
import { STATUS_TYPE } from '@/composables/appStatus';
import { decodePbBody, isHexBody } from '@/utils/pbPresentation';
import {
  bodyOf, commandOf, cleanHexDigits, directionLabel, formatCompactBytes, formatHexSpaced, isOutbound, looksLikeHex,
  rowDirection, rowStatusKind, rowStatusLabel, statusKind, statusLabel,
} from '@/utils/dissectFrame';

const props = defineProps({
  frame: { type: Object, default: null },
  frameIndex: { type: Number, default: -1 },
  frameCount: { type: Number, default: 0 },
  /** 尚未解析出帧的原始数据包 */
  packetRow: { type: Object, default: null },
  formatTimeShort: { type: Function, required: true },
});
const emit = defineEmits(['select-frame']);

const title = computed(() => {
  const f = props.frame;
  if (!f) return '协议解析';
  if (f.label) return f.label;
  return f.title || f.summary || commandOf(f) || `帧 #${f.frameIndex}`;
});

/** 解析器直接给出的 Head 表格行 */
const headRows = computed(() => {
  const raw = props.frame?.head;
  if (!Array.isArray(raw)) return [];
  return raw
    .map((row, i) => ({
      id: `${i}-${row?.name || ''}`,
      name: String(row?.name ?? '').trim() || '—',
      value: row?.value == null || row?.value === '' ? '—' : String(row.value),
    }))
    .filter((r) => r.name !== '—');
});

const bodyRaw = computed(() => bodyOf(props.frame));

const bodyLen = computed(() => {
  if (looksLikeHex(bodyRaw.value)) {
    return Math.floor(cleanHexDigits(bodyRaw.value).length / 2);
  }
  return bodyRaw.value ? new TextEncoder().encode(bodyRaw.value).length : 0;
});

const bodyEditorText = ref('');
const pendingBodyEditorText = ref('');
/** Body 默认收起 */
const bodyOpen = ref(false);

watch(
  () => [props.frameIndex, bodyRaw.value],
  () => {
    bodyOpen.value = false;
    const raw = bodyRaw.value;
    bodyEditorText.value = looksLikeHex(raw) ? formatHexSpaced(raw) : raw;
  },
  { immediate: true },
);

watch(
  () => props.packetRow?.packet?.payload || '',
  (payload) => {
    pendingBodyEditorText.value = payload ? formatHexSpaced(payload) : '';
  },
  { immediate: true },
);

const copyNode = (node) => copyText(node.label);

function treeText(node, depth = 0) {
  const rows = (node.children || []).map((child) => treeText(child, depth + 1));
  return [`${'  '.repeat(depth)}${node.label}`, ...rows].join('\n');
}
const copyTree = (node) => copyText(treeText(node));

async function copyBodyHex() {
  const raw = bodyEditorText.value || bodyRaw.value;
  const payload = looksLikeHex(raw) ? cleanHexDigits(raw) : String(raw || '').trim();
  if (!payload) {
    toastWarning('没有可复制的内容');
    return;
  }
  const ok = await copyText(payload);
  if (ok) showNotification({ message: '已复制 Body', type: STATUS_TYPE.SUCCESS });
  else toastWarning('复制失败');
}

const canParsePb = computed(() => isHexBody(bodyEditorText.value || bodyRaw.value));

const pbParsing = ref(false);

async function parseBodyPb() {
  const f = props.frame;
  if (!f) return;
  const input = bodyEditorText.value || bodyRaw.value;
  if (!isHexBody(input)) {
    toastWarning('Body 需要为完整 hex 数据');
    return;
  }
  const hex = cleanHexDigits(input);
  const cgi = Number(f.cgi) || 0;
  const direction = String(f.direction || 'out').toLowerCase() === 'in' ? 'in' : 'out';
  pbParsing.value = true;
  try {
    const { text: pretty, label, warning } = await decodePbBody({
      decode: () => DissectPbDecode(f.dissectorId || '', hex, cgi, direction),
      decodeRaw: () => UnPbByHex(hex),
    });
    if (!pretty) {
      toastWarning('解析结果为空');
      return;
    }
    bodyEditorText.value = pretty;
    showNotification({
      message: warning ? `${label}: ${warning}` : label,
      type: warning ? STATUS_TYPE.WARNING : STATUS_TYPE.SUCCESS,
    });
  } catch (e) {
    toastError(e?.message || String(e) || 'PB 解析失败');
  } finally {
    pbParsing.value = false;
  }
}
</script>

<style scoped>
.dsp-note {
  margin: 0;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 13px);
  overflow-wrap: anywhere;
}

.dsp-note.is-warn {
  color: var(--el-color-warning);
}

.dsp-note.is-error {
  color: var(--el-color-danger);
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

.dsp-detail-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.dsp-detail-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 12px 18px 18px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.dsp-card {
  flex: 0 0 auto;
  border: 1px solid var(--dsp-line, var(--border-color));
  border-radius: 10px;
  background: var(--dsp-solid, var(--dialog-solid-bg, var(--bg-color)));
  overflow: hidden;
}

.dsp-card-empty {
  padding: 28px 16px;
  text-align: center;
  color: var(--secondary-text);
  font-size: var(--sniff-fs, 14px);
}

.dsp-card-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  border-bottom: 1px solid var(--dsp-line, var(--border-color));
  color: var(--text-color);
  font-size: var(--sniff-fs, 14px);
  font-weight: 650;
}

.dsp-body-card.collapsed .dsp-card-head {
  border-bottom: none;
}

.dsp-body-toggle {
  cursor: pointer;
  user-select: none;
}

.dsp-body-toggle:hover {
  background: color-mix(in srgb, var(--bg-color) 88%, var(--text-color) 12%);
}

.dsp-fold-icon {
  display: inline-flex;
  width: 1em;
  flex-shrink: 0;
  color: var(--secondary-text);
  font-size: 12px;
  line-height: 1;
}

.dsp-card-head small {
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 13px);
  font-weight: 500;
}

.dsp-body-actions {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

.dsp-copy-btn {
  padding: 2px 8px;
  border: 1px solid var(--dsp-line, var(--border-color));
  border-radius: 6px;
  background: transparent;
  color: var(--primary-color);
  font-size: var(--sniff-fs-sm, 13px);
  cursor: pointer;
}

.dsp-copy-btn:hover:not(:disabled) {
  background: var(--primary-muted-bg);
}

.dsp-copy-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.dsp-head-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
}

.dsp-head-table th,
.dsp-head-table td {
  padding: 7px 14px;
  border-bottom: 1px solid color-mix(in srgb, var(--border-color) 55%, transparent);
  text-align: left;
  vertical-align: top;
  word-break: break-all;
}

.dsp-head-table th {
  width: 36%;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 13px);
  font-weight: 600;
  background: color-mix(in srgb, var(--bg-color) 88%, var(--text-color) 12%);
}

.dsp-head-table thead th:last-child {
  width: 64%;
}

.dsp-head-name {
  width: 36%;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 13px);
}

.dsp-head-value {
  color: var(--text-color);
  font-family: var(--font-mono);
  font-size: var(--sniff-fs, 14px);
  font-weight: 600;
}

.dsp-body-card {
  display: flex;
  flex-direction: column;
}

.dsp-body-editor {
  display: flex;
  flex-direction: column;
  /* 短内容随文本收缩；长内容随窗口变高，全屏不再卡死在 360px */
  max-height: min(62vh, calc(100vh - 220px));
  overflow: auto;
}

.dsp-body-editor :deep(.data-text-editor) {
  height: auto;
  min-height: 0;
  flex: none;
}

.dsp-body-editor :deep(.full-textarea) {
  flex: none;
  min-height: 4.8em;
  height: auto;
  max-height: min(62vh, calc(100vh - 220px));
  field-sizing: content;
  overflow: auto;
}

.dsp-muted {
  margin: 0;
  padding: 14px;
  font-size: var(--sniff-fs, 14px);
  color: var(--secondary-text);
}

.dsp-empty {
  padding: 32px 16px;
  text-align: center;
  color: var(--secondary-text);
  font-size: var(--sniff-fs, 14px);
}

/* Protocol workspace — 实色底，不跟随暗色玻璃透明 */

.dsp-dir-badge.outbound {
  color: var(--capture-dir-out);
  background: color-mix(in srgb, var(--capture-dir-out) 16%, var(--dsp-solid));
}

.dsp-dir-badge :deep(svg),
.dsp-direction-badge :deep(svg) {
  stroke-width: 2.6;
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

.dsp-detail {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  min-height: 0;
  background: var(--dsp-surface);
}

.dsp-detail-head {
  display: flex;
  justify-content: space-between;
  gap: 10px;
  flex-shrink: 0;
  min-height: 0;
  box-sizing: border-box;
  align-items: flex-start;
  padding: 14px 18px 12px;
  border-bottom: 1px solid var(--dsp-line);
  background: var(--dsp-solid);
}

.dsp-detail-head-left {
  display: flex;
  min-width: 0;
  align-items: stretch;
  flex-direction: column;
  gap: 5px;
}

.dsp-detail-title-row {
  display: flex;
  min-width: 0;
  align-items: center;
  gap: 8px;
}

.dsp-detail-title {
  overflow: hidden;
  margin: 0;
  color: var(--text-color);
  font-size: var(--sniff-fs-title, 18px);
  font-weight: 720;
  letter-spacing: -0.025em;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dsp-direction-badge,
.dsp-status-badge {
  display: inline-flex;
  flex: 0 0 auto;
  align-items: center;
  gap: 4px;
  padding: 3px 8px;
  border: 1px solid var(--status-success-border);
  border-radius: 4px;
  color: var(--status-success-fg);
  background: var(--status-success-bg);
  font-size: var(--sniff-fs-xs, 12px);
  font-weight: 650;
  letter-spacing: 0.02em;
  line-height: 1.2;
}

.dsp-direction-badge {
  justify-content: center;
  width: 26px;
  height: 26px;
  padding: 0;
  border: none;
  border-radius: 999px;
  color: var(--capture-dir-in);
  background: color-mix(in srgb, var(--capture-dir-in) 16%, var(--dsp-solid));
}

.dsp-direction-badge.outbound {
  color: var(--capture-dir-out);
  background: color-mix(in srgb, var(--capture-dir-out) 16%, var(--dsp-solid));
}

.dsp-status-badge {
  border-color: var(--status-idle-border);
  border-radius: 999px;
  color: var(--status-idle-fg);
  background: var(--status-idle-bg);
}

.dsp-status-badge.is-ok {
  border-color: var(--status-success-border);
  color: var(--status-success-fg);
  background: var(--status-success-bg);
}

.dsp-status-badge.is-warn {
  border-color: var(--status-warning-border);
  color: var(--status-warning-fg);
  background: var(--status-warning-bg);
}

.dsp-status-badge .st-dot {
  width: 5px;
  height: 5px;
  box-shadow: none;
}

.dsp-detail-nav {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex-shrink: 0;
  padding: 2px;
  border: 1px solid var(--dsp-line);
  border-radius: 8px;
  background: var(--dsp-raised, var(--input-bg));
}

.dsp-nav-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  padding: 0;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--secondary-text);
  cursor: pointer;
}

.dsp-nav-btn:hover:not(:disabled) {
  color: var(--text-color);
  background: var(--dsp-solid);
}

.dsp-nav-btn:disabled {
  opacity: 0.35;
  cursor: default;
}

.dsp-detail-position {
  min-width: 36px;
  padding: 0 4px;
  color: var(--text-color);
  font-size: var(--sniff-fs-sm, 13px);
  font-variant-numeric: tabular-nums;
  font-weight: 600;
  text-align: center;
}

@media (max-width: 860px) {

  .dsp-detail-title {
    font-size: var(--sniff-fs-title, 18px);
  }
}

@media (max-width: 680px) {

  .dsp-detail {
    min-height: 420px;
  }

  .dsp-detail-head {
    padding-right: 14px;
    padding-left: 14px;
  }
}
</style>
