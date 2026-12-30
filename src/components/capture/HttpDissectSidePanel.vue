<template>
  <div class="hds-panel">
    <div v-if="!displayFrames.length" class="hds-empty">
      {{ frames?.length ? '仅有填充/握手帧，无业务解析结果' : '暂无解析数据' }}
    </div>
    <div v-else class="hds-scroll">
      <section
        v-for="(fr, idx) in displayFrames"
        :key="frameKey(fr, idx)"
        class="hds-block"
        :class="{ outbound: isOut(fr) }"
      >
        <header class="hds-block-head">
          <span
            class="hds-dir-badge"
            :class="{ outbound: isOut(fr) }"
            :title="isOut(fr) ? '发送' : '接收'"
          >
            <el-icon :size="13">
              <TopRight v-if="isOut(fr)" />
              <BottomLeft v-else />
            </el-icon>
          </span>
          <span class="hds-dir-text">{{ isOut(fr) ? '发送' : '接收' }}</span>
          <strong class="hds-cgi" :title="cgiOf(fr) || fr.cmd || ''">{{ cgiOf(fr) || fr.cmd || '—' }}</strong>
          <span class="hds-label" :title="labelOf(fr)">{{ labelOf(fr) }}</span>
          <span class="hds-size">{{ sizeLabel(fr) }}</span>
          <span class="hds-status-badge" :class="`is-${statusKind(fr)}`">
            <span class="st-dot" :class="`st-${statusKind(fr)}`" />
            {{ statusLabel(fr) }}
          </span>
        </header>

        <div class="hds-block-body">
          <section v-if="headRowsOf(fr).length" class="hds-card">
            <div class="hds-card-head">
              <span>Head</span>
              <small>{{ headRowsOf(fr).length }} 项</small>
            </div>
            <table class="hds-head-table">
              <thead>
                <tr>
                  <th>字段</th>
                  <th>值</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="row in headRowsOf(fr)" :key="row.id">
                  <td class="hds-head-name">{{ row.name }}</td>
                  <td class="hds-head-value" :title="row.value">{{ row.value }}</td>
                </tr>
              </tbody>
            </table>
          </section>
          <section v-else class="hds-card hds-card-empty">暂无字段</section>

          <section class="hds-card hds-body-card" :class="{ collapsed: !isBodyOpen(fr, idx) }">
            <div class="hds-card-head hds-body-toggle" @click="toggleBody(fr, idx)">
              <span class="hds-fold-icon" aria-hidden="true">{{ isBodyOpen(fr, idx) ? '▾' : '▸' }}</span>
              <span>Body</span>
              <small v-if="byteLenOf(bodySource(fr))">{{ formatBytes(byteLenOf(bodySource(fr))) }}</small>
              <div class="hds-body-actions" @click.stop>
                <button
                  v-if="bodyTextOf(fr, idx)"
                  type="button"
                  class="hds-copy-btn"
                  :disabled="!canParsePb(fr, idx) || pbBusyKey === frameKey(fr, idx)"
                  @click="parseBodyPb(fr, idx)"
                >
                  {{ pbBusyKey === frameKey(fr, idx) ? '解析中…' : 'PB解析' }}
                </button>
                <button
                  v-if="bodyTextOf(fr, idx)"
                  type="button"
                  class="hds-copy-btn"
                  @click="copyBody(fr, idx)"
                >
                  复制
                </button>
              </div>
            </div>
            <template v-if="isBodyOpen(fr, idx)">
              <div v-if="bodyTextOf(fr, idx) || bodySource(fr)" class="hds-body-editor">
                <DataTextEditor
                  :model-value="bodyTextOf(fr, idx)"
                  placeholder="Body"
                  empty-selection-uses-all
                  inline-tree-result
                  @update:model-value="setBodyText(fr, idx, $event)"
                />
              </div>
              <p v-else class="hds-muted">暂无 Body 数据</p>
            </template>
          </section>
        </div>
      </section>
    </div>
  </div>
</template>

<script setup>
import { computed, reactive, ref, watch } from 'vue';
import { BottomLeft, TopRight } from '@element-plus/icons-vue';
import DataTextEditor from '@/components/Data/DataTextEditor.vue';
import { DissectPbDecode, UnPbByHex } from '@/desktop/api';
import { copyText } from '@/utils/cryptUtils';
import { showNotification, toastWarning, toastError } from '@/utils/notification';
import { STATUS_TYPE } from '@/composables/appStatus';
import { decodePbBody, isHexBody } from '@/utils/pbPresentation';

const props = defineProps({
  frames: { type: /** @type {import('vue').PropType<any[]>} */ (Array), default: () => [] },
  dissectorId: { type: String, default: '' },
});

/** @type {import('vue').Reactive<Record<string, string>>} */
const bodyTexts = reactive({});
/** Body 默认收起；key 存在表示展开 */
const bodyOpen = reactive({});
const pbBusyKey = ref('');

function isOut(f) {
  const d = String(f?.direction || '').toLowerCase();
  return d !== 'in' && d !== 'recv' && d !== 'receive' && d !== 'response' && d !== 'server';
}

function isNoiseFrame(f) {
  if (!f) return true;
  const label = String(f.label || '').trim();
  const title = String(f.title || '').trim();
  const low = label.toLowerCase();
  if (low === 'pad' || title.toLowerCase().includes('mmtls pad')) return true;
  const cgi = Number(f.cgi) || 0;
  if (cgi > 0) return false;
  const u = label.toUpperCase();
  if (u.startsWith('MMTLS') || ['APP', 'EARLY', 'HS', 'END', 'RESYNC', 'PAD'].includes(u)) {
    return true;
  }
  if (!label && !title && !f.body && !f.plainText && !f.plainHex && !f.head?.length) return true;
  return false;
}

function scoreFrame(f) {
  let s = 0;
  if (Number(f?.cgi) > 0) s += 4;
  if (f?.body || f?.plainHex || f?.plainText) s += 2;
  if (Array.isArray(f?.head) && f.head.length) s += 1;
  return s;
}

const displayFrames = computed(() => {
  const all = Array.isArray(props.frames) ? props.frames : [];
  // 握手/填充帧的筛选只针对微信；其他协议按解析器给出的顺序全部显示
  if (!all.some((f) => Number(f.cgi) > 0 || /^mmtls/i.test(f.title || ''))) return all;
  const outs = all.filter((f) => isOut(f));
  const ins = all.filter((f) => !isOut(f));

  const pickSide = (list) => {
    if (!list.length) return [];
    const biz = list.filter((f) => !isNoiseFrame(f));
    if (biz.length) {
      return [...biz].sort((a, b) => scoreFrame(b) - scoreFrame(a));
    }
    const scored = [...list].sort((a, b) => scoreFrame(b) - scoreFrame(a));
    return scoreFrame(scored[0]) > 0 ? [scored[0]] : [];
  };

  // 发送在上，接收在下
  return [...pickSide(outs), ...pickSide(ins)];
});

function frameKey(f, idx) {
  return `${isOut(f) ? 'out' : 'in'}-${cgiOf(f) || 'x'}-${idx}`;
}

function cgiOf(f) {
  const n = Number(f?.cgi) || 0;
  if (n > 0) return String(n);
  const m = String(f?.title || f?.summary || '').match(/Cgi\s*[:=]?\s*(\d+)/i);
  return m?.[1] || '';
}

function labelOf(f) {
  const lb = String(f?.label || '').trim();
  if (lb && !/^mmtls/i.test(lb) && lb.toLowerCase() !== 'pad' && lb.toUpperCase() !== 'APP') {
    return lb;
  }
  return String(f?.title || f?.summary || '').trim() || '—';
}

function statusKind(f) {
  const st = String(f?.parseStatus || '').toLowerCase();
  if (st === 'error' || st === 'unmapped') return 'error';
  if (st === 'pending') return 'pending';
  const dec = String(f?.decryptStatus || '').toLowerCase();
  if (dec === 'failed' || dec === 'fail') return 'warn';
  return 'ok';
}

function statusLabel(f) {
  const st = String(f?.parseStatus || '').toLowerCase();
  if (st === 'error' || st === 'unmapped') return '解析异常';
  if (st === 'pending') return '解析中';
  const dec = String(f?.decryptStatus || '').toLowerCase();
  if (dec === 'failed' || dec === 'fail') return '解密失败';
  return '已解析';
}

function cleanHexDigits(hex) {
  return String(hex || '').replace(/[^0-9a-fA-F]/g, '');
}

function looksLikeHex(text) {
  const clean = cleanHexDigits(text);
  if (!clean || clean.length % 2 !== 0) return false;
  return /^[0-9a-fA-F]+$/.test(String(text || '').replace(/\s+/g, ''));
}

function formatHexSpaced(hex) {
  const clean = cleanHexDigits(hex).toLowerCase();
  if (!clean) return '';
  const parts = [];
  for (let i = 0; i + 1 < clean.length; i += 2) parts.push(clean.slice(i, i + 2));
  return parts.join(' ');
}

function bodySource(f) {
  if (!f) return '';
  if (f.body) return String(f.body);
  if (f.plainText) return String(f.plainText);
  if (f.plainHex) return String(f.plainHex);
  if (f.wireHex) return String(f.wireHex);
  return '';
}

function byteLenOf(raw) {
  if (!raw) return 0;
  if (looksLikeHex(raw)) return Math.floor(cleanHexDigits(raw).length / 2);
  return new TextEncoder().encode(raw).length;
}

function sizeLabel(f) {
  const n = byteLenOf(bodySource(f));
  if (!n) return '—';
  return formatBytes(n);
}

function formatBytes(n) {
  const v = Number(n) || 0;
  if (v < 1024) return `${v}B`;
  if (v < 1024 * 1024) return `${(v / 1024).toFixed(1)}k`;
  return `${(v / (1024 * 1024)).toFixed(1)}M`;
}

function headRowsOf(f) {
  const raw = f?.head;
  if (!Array.isArray(raw)) return [];
  return raw
    .map((row, i) => ({
      id: `${i}-${row?.name || ''}`,
      name: String(row?.name ?? '').trim() || '—',
      value: row?.value == null || row?.value === '' ? '—' : String(row.value),
    }))
    .filter((r) => r.name !== '—');
}

function bodyTextOf(f, idx) {
  return bodyTexts[frameKey(f, idx)] || '';
}

function setBodyText(f, idx, text) {
  bodyTexts[frameKey(f, idx)] = text;
}

function isBodyOpen(f, idx) {
  return !!bodyOpen[frameKey(f, idx)];
}

function toggleBody(f, idx) {
  const key = frameKey(f, idx);
  bodyOpen[key] = !bodyOpen[key];
}

function canParsePb(f, idx) {
  return isHexBody(bodyTextOf(f, idx) || bodySource(f));
}

watch(
  displayFrames,
  (list) => {
    for (const k of Object.keys(bodyOpen)) delete bodyOpen[k];
    for (let i = 0; i < list.length; i += 1) {
      const f = list[i];
      const key = frameKey(f, i);
      if (bodyTexts[key] != null) continue;
      const raw = bodySource(f);
      bodyTexts[key] = looksLikeHex(raw) ? formatHexSpaced(raw) : raw;
    }
  },
  { immediate: true },
);

async function parseBodyPb(f, idx) {
  if (!f) return;
  const key = frameKey(f, idx);
  const input = bodyTextOf(f, idx) || bodySource(f);
  if (!isHexBody(input)) {
    toastWarning('Body 需要为完整 hex 数据');
    return;
  }
  const hex = cleanHexDigits(input);
  const cgi = Number(f.cgi) || Number(cgiOf(f)) || 0;
  const direction = isOut(f) ? 'out' : 'in';
  pbBusyKey.value = key;
  try {
    const { text: pretty, label, warning } = await decodePbBody({
      decode: () => DissectPbDecode(props.dissectorId, hex, cgi, direction),
      decodeRaw: () => UnPbByHex(hex),
    });
    if (!pretty) {
      toastWarning('解析结果为空');
      return;
    }
    bodyTexts[key] = pretty;
    showNotification({
      message: warning ? `${label}: ${warning}` : label,
      type: warning ? STATUS_TYPE.WARNING : STATUS_TYPE.SUCCESS,
    });
  } catch (e) {
    toastError(e?.message || String(e) || 'PB 解析失败');
  } finally {
    pbBusyKey.value = '';
  }
}

async function copyBody(f, idx) {
  const raw = bodyTextOf(f, idx) || bodySource(f);
  const payload = looksLikeHex(raw) ? cleanHexDigits(raw) : String(raw || '').trim();
  if (!payload) {
    toastWarning('没有可复制的内容');
    return;
  }
  const ok = await copyText(payload);
  if (ok) showNotification({ message: '已复制 Body', type: STATUS_TYPE.SUCCESS });
  else toastWarning('复制失败');
}
</script>

<style scoped>
.hds-panel {
  --hds-solid: var(--dialog-solid-bg, var(--app-backdrop-base, var(--bg-color)));
  --hds-surface: var(--hds-solid);
  --hds-raised: color-mix(in srgb, var(--hds-solid) 90%, var(--text-color) 10%);
  --hds-line: color-mix(in srgb, var(--border-color) 55%, var(--hds-solid));
  flex: 1 1 auto;
  width: 100%;
  min-height: 0;
  height: 100%;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: var(--hds-solid);
  color: var(--text-color);
}

.hds-scroll {
  flex: 1 1 auto;
  min-height: 0;
  overflow-x: hidden;
  overflow-y: auto;
  overscroll-behavior: contain;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 12px 14px 16px;
  box-sizing: border-box;
  background: var(--hds-surface);
}

.hds-block {
  flex: 0 0 auto;
  border: 1px solid var(--hds-line);
  border-radius: 10px;
  overflow: visible;
  background: var(--hds-solid);
}

.hds-block-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 12px 14px;
  border-bottom: 1px solid var(--hds-line);
  background: var(--hds-solid);
  min-width: 0;
}

.hds-dir-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  border-radius: 999px;
  flex-shrink: 0;
  border: none;
  color: var(--capture-dir-in);
  background: color-mix(in srgb, var(--capture-dir-in) 16%, var(--hds-solid));
}

.hds-dir-badge.outbound {
  color: var(--capture-dir-out);
  background: color-mix(in srgb, var(--capture-dir-out) 16%, var(--hds-solid));
}

.hds-dir-text {
  flex-shrink: 0;
  font-size: var(--sniff-fs-xs, 12px);
  font-weight: 650;
  color: var(--text-color);
}

.hds-cgi {
  flex-shrink: 0;
  font-size: var(--sniff-fs, 14px);
  font-weight: 650;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  color: var(--text-color);
}

.hds-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--sniff-fs, 14px);
  font-weight: 600;
  color: var(--text-color);
}

.hds-size {
  flex-shrink: 0;
  font-size: var(--sniff-fs-sm, 13px);
  font-variant-numeric: tabular-nums;
  color: var(--secondary-text);
}

.hds-status-badge {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex-shrink: 0;
  padding: 3px 8px;
  border: 1px solid var(--status-success-border, color-mix(in srgb, var(--el-color-success) 35%, transparent));
  border-radius: 999px;
  font-size: var(--sniff-fs-xs, 12px);
  font-weight: 650;
  color: var(--status-success-fg, var(--el-color-success));
  background: var(--status-success-bg, color-mix(in srgb, var(--el-color-success) 12%, transparent));
}

.hds-status-badge.is-error {
  border-color: var(--status-danger-border, color-mix(in srgb, var(--el-color-danger) 35%, transparent));
  color: var(--status-danger-fg, var(--el-color-danger));
  background: var(--status-danger-bg, color-mix(in srgb, var(--el-color-danger) 12%, transparent));
}

.hds-status-badge.is-warn,
.hds-status-badge.is-pending {
  border-color: var(--status-warning-border, color-mix(in srgb, var(--el-color-warning) 35%, transparent));
  color: var(--status-warning-fg, var(--el-color-warning));
  background: var(--status-warning-bg, color-mix(in srgb, var(--el-color-warning) 12%, transparent));
}

.st-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: currentColor;
  box-shadow: 0 0 0 3px color-mix(in srgb, currentColor 13%, transparent);
}

.hds-block-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 12px 14px 14px;
  background: var(--hds-surface);
}

.hds-card {
  border: 1px solid var(--hds-line);
  border-radius: 10px;
  overflow: visible;
  background: var(--hds-solid);
}

.hds-card-empty,
.hds-muted {
  margin: 0;
  padding: 20px 14px;
  color: var(--secondary-text);
  font-size: var(--sniff-fs, 14px);
  text-align: center;
}

.hds-card-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  border-bottom: 1px solid var(--hds-line);
  color: var(--text-color);
  font-size: var(--sniff-fs, 14px);
  font-weight: 650;
}

.hds-body-card.collapsed .hds-card-head {
  border-bottom: none;
}

.hds-body-toggle {
  cursor: pointer;
  user-select: none;
}

.hds-body-toggle:hover {
  background: var(--hds-raised);
}

.hds-fold-icon {
  display: inline-flex;
  width: 1em;
  flex-shrink: 0;
  color: var(--secondary-text);
  font-size: 12px;
  line-height: 1;
}

.hds-card-head small {
  font-weight: 500;
  font-size: var(--sniff-fs-sm, 13px);
  color: var(--secondary-text);
}

.hds-body-actions {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

.hds-copy-btn {
  padding: 2px 8px;
  border: 1px solid var(--hds-line);
  border-radius: 6px;
  background: transparent;
  color: var(--primary-color);
  font-size: var(--sniff-fs-sm, 13px);
  cursor: pointer;
}

.hds-copy-btn:hover:not(:disabled) {
  background: var(--primary-muted-bg);
  text-decoration: none;
}

.hds-copy-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.hds-head-table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
}

.hds-head-table th,
.hds-head-table td {
  padding: 7px 14px;
  border-bottom: 1px solid color-mix(in srgb, var(--border-color) 55%, transparent);
  text-align: left;
  vertical-align: top;
  white-space: normal;
  overflow: visible;
  word-break: break-word;
  overflow-wrap: anywhere;
}

.hds-head-table th {
  width: 36%;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 13px);
  font-weight: 600;
  background: var(--hds-raised);
}

.hds-head-table thead th:last-child {
  width: 64%;
}

.hds-head-name {
  width: 36%;
  color: var(--secondary-text);
  font-size: var(--sniff-fs-sm, 13px);
}

.hds-head-value {
  color: var(--text-color);
  font-family: var(--font-mono);
  font-size: var(--sniff-fs, 14px);
  font-weight: 600;
}

.hds-body-editor {
  overflow: visible;
  min-height: 160px;
}

.hds-body-editor :deep(.data-text-editor) {
  height: auto !important;
  min-height: 160px;
  max-height: none !important;
  overflow: visible !important;
}

.hds-body-editor :deep(.full-textarea) {
  flex: none !important;
  min-height: 160px;
  height: auto !important;
  max-height: none !important;
  field-sizing: content;
  overflow: visible !important;
  resize: vertical;
  white-space: pre-wrap;
  word-break: break-word;
  overflow-wrap: anywhere;
  background: var(--input-bg, var(--hds-solid));
  color: var(--editor-text-color, var(--text-color));
}

.hds-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px 16px;
  color: var(--secondary-text);
  font-size: var(--sniff-fs, 14px);
  text-align: center;
  background: var(--hds-solid);
}
</style>
