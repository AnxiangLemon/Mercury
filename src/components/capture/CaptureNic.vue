<template>
  <div class="capture-nic">
    <p v-if="showTunHint" class="nic-clash-hint">
      检测到 TUN 网卡，抓自定义 TCP 请选择带 <strong>TUN</strong> 标记的接口
    </p>
    <p v-else-if="showRawFallbackHint" class="nic-clash-hint">
      未检测到 Npcap，已切换为 Windows 原生<strong>免驱</strong>模式（需管理员权限；安装 Npcap 后可获取完整网卡列表）
    </p>

    <div ref="nicMainRef" class="nic-main">
      <div
        class="nic-top-row"
        :class="{ 'list-full': !packetDetailVisible || !selectedPacket }"
        :style="nicTopRowStyle"
      >
        <div class="nic-list-panel">
          <span class="nic-revision" aria-hidden="true">{{ connRevision }}</span>
          <el-auto-resizer v-if="displayConnections.length > 0">
            <template #default="{ height, width }">
              <el-table-v2
                ref="connTableRef"
                class="nic-conn-table"
                :columns="getTableColumns(width)"
                :data="displayConnections"
                :width="width"
                :height="height"
                :header-height="36"
                :row-height="34"
                :row-class="rowClassName"
                :row-event-handlers="rowEventHandlers"
              />
            </template>
          </el-auto-resizer>
          <EmptyState
            v-else
            title="暂无网络连接"
            hint="开始捕获并产生流量后，连接会显示在这里"
          >
            <template #icon>
              <span class="nic-empty-bolt" aria-hidden="true">⌁</span>
            </template>
          </EmptyState>
        </div>

        <template v-if="selectedConnection">
          <div class="nic-detail-area">
            <div class="nic-detail-panel">
              <div class="nic-detail-header">
                <div class="nic-detail-title">
                  <span class="kind-badge" :class="'kind-' + selectedConnection.kind.toLowerCase()">
                    {{ selectedConnection.kind }}
                  </span>
                  <span class="conn-stat">{{ selectedConnection.packetCount }} 包</span>
                  <span class="conn-stat">{{ formatBytes(selectedConnection.totalBytes) }}</span>
                </div>
                <button
                  type="button"
                  class="nic-detail-close-btn"
                  title="关闭"
                  @click="onCloseConnectionDetail"
                >
                  <el-icon :size="16"><Close /></el-icon>
                </button>
              </div>

              <div class="dissect-bar">
                <el-select
                  v-model="selectedDissectorId"
                  size="small"
                  placeholder="选择解析器"
                  class="dissect-select"
                  :disabled="liveParsingThisConn"
                >
                  <el-option
                    v-for="d in enabledDissectors"
                    :key="d.id"
                    :label="d.name"
                    :value="d.id"
                  />
                </el-select>
                <el-button
                  v-if="!liveParsingThisConn"
                  type="primary"
                  size="small"
                  :loading="dissectBusy"
                  @click="onStartDissect"
                >
                  {{ liveParsingOtherConn ? '解析此连接' : '开始解析' }}
                </el-button>
                <el-button
                  v-else
                  type="danger"
                  size="small"
                  :loading="dissectBusy"
                  @click="onStopDissect"
                >
                  停止
                </el-button>
                <el-button
                  v-if="canOpenDissectPanel"
                  size="small"
                  @click="dissectPanelVisible = true"
                >
                  打开面板
                </el-button>
              </div>

              <div class="nic-detail-body">
                <div class="nic-detail-packets-col">
                  <div v-if="detailLoading" class="nic-detail-loading">加载中…</div>
                  <DetailRows
                    v-else
                    :key="selectedConnection.key"
                    v-slot="{ index }"
                    class="packet-list-inner nic-detail-packets"
                    :count="detailPackets.length"
                    :row-height="36"
                  >
                    <div
                      :key="detailPackets[index].id"
                      class="packet-item"
                      :class="{ active: selectedPacket?.id === detailPackets[index].id && packetDetailVisible }"
                      @click="onSelectPacket(detailPackets[index])"
                    >
                      <div class="packet-header">
                        <span
                          class="pkt-dir-badge"
                          :class="{ outbound: isOutbound(detailPackets[index], selectedConnection) }"
                          :title="isOutbound(detailPackets[index], selectedConnection) ? '发送' : '接收'"
                        >
                          <el-icon :size="12">
                            <TopRight v-if="isOutbound(detailPackets[index], selectedConnection)" />
                            <BottomLeft v-else />
                          </el-icon>
                        </span>
                        <span class="packet-time">{{ formatTimeShort(detailPackets[index].timestamp) }}</span>
                        <span class="packet-size">{{ formatBytes(detailPackets[index].payloadSize) }}</span>
                        <span v-if="detailPackets[index].headers?.HTTP" class="packet-http" :title="formatHTTP(detailPackets[index].headers.HTTP)">
                          {{ formatHTTP(detailPackets[index].headers.HTTP) }}
                        </span>
                      </div>
                    </div>
                  </DetailRows>
                  <p v-if="detailPacketsTruncated" class="nic-detail-export-hint">
                    仅显示最近 {{ DETAIL_PACKET_LIMIT }} 个包（共
                    {{ selectedConnectionPacketTotal || selectedConnection.packetCount }} 个）
                  </p>
                </div>
              </div>
            </div>
          </div>
        </template>
      </div>

      <template v-if="packetDetailVisible && selectedPacket">
        <div
          class="resize-bar resize-bar-h"
          title="拖动调整列表高度"
          @mousedown="startNicDetailResize"
        />
        <div class="detail-panel-head nic-packet-detail-head">
          <span class="detail-head-title">
            {{ selectedPacket.protocol }}
            · {{ formatBytes(selectedPacket.payloadSize) }}
            · {{ formatTime(selectedPacket.timestamp) }}
            <span v-if="packetLayerLoading" class="detail-loading-hint">加载分层…</span>
          </span>
          <button
            type="button"
            class="detail-close-btn"
            title="关闭详情 (Esc)"
            @click="closePacketDetail"
          >
            <el-icon :size="16"><Close /></el-icon>
          </button>
        </div>
        <div class="nic-packet-detail-row">
          <div class="nic-packet-detail-pane nic-packet-tree-pane">
            <div v-if="packetLayerLoading" class="layer-tree-hint">加载分层树…</div>
            <div v-else-if="packetLayerError" class="layer-tree-hint layer-tree-error">
              {{ packetLayerError }}
            </div>
            <ProtocolTree
              v-else
              :nodes="packetLayerTree"
              @hover="onPacketTreeHover"
              @copy-hex="onTreeCopyHex"
              @copy-row="onTreeCopyRow"
              @copy-subtree="onTreeCopySubtree"
            />
          </div>
          <div class="nic-packet-detail-pane nic-packet-hex-pane">
            <HexRangeViewer
              :hex="packetDetailHex"
              :highlight="packetHexHighlight"
            />
          </div>
        </div>
      </template>
    </div>

    <DissectSessionPanel
      v-model:selected-index="selectedFrameIndex"
      :visible="dissectPanelVisible"
      :conn-key="sessionConnKey"
      :frames="frames"
      :rows="timelineRows"
      :live-active="liveDissectActive"
      :need-more-hint="needMoreHint"
      :dissector-name="selectedDissectorName"
      :format-time-short="formatTimeShort"
      @close="dissectPanelVisible = false"
    />

    <el-dialog
      v-model="captureFilterVisible"
      title="捕获筛选"
      width="480px"
      top="12vh"
      append-to-body
      class="capture-filter-dialog"
    >
      <p class="capture-filter-help">
        输入一条或多条以空格或回车分隔的规则：
      </p>
      <ul class="capture-filter-examples">
        <li><code>include:remote:tcp</code> — 只抓有远端端点的 TCP（不限端口）</li>
        <li><code>include:remote:tcp:8080</code> — 只抓远端 TCP 8080</li>
        <li><code>include:both:udp:53-139</code> — 抓取 UDP 端口 53–139</li>
        <li><code>exclude:both:tcpudp:192.168.0.1-192.168.0.100</code> — 排除 IP 段</li>
      </ul>
      <el-input
        v-model="captureFilterDraft"
        type="textarea"
        :rows="4"
        placeholder=""
        spellcheck="false"
      />
      <template #footer>
        <el-button @click="captureFilterVisible = false">取消</el-button>
        <el-button @click="clearCaptureFilterSettings">清除</el-button>
        <el-button type="primary" @click="applyCaptureFilterSettings">确定</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<script setup>
import { toRef, watch, computed, onMounted, onUnmounted, ref, h, nextTick } from 'vue';
import { ElTooltip } from 'element-plus';
import { Close, Upload, TopRight, BottomLeft, CopyDocument } from '@element-plus/icons-vue';
import { showNotification, toastWarning } from '@/utils/notification';
import { STATUS_TYPE } from '@/composables/appStatus';
import { copyText } from '@/utils/cryptUtils';
import { useCaptureNic } from '@/composables/useCaptureNic';
import { useDissect } from '@/composables/useDissect';
import ProtocolTree from '@/components/capture/ProtocolTree.vue';
import DetailRows from './DetailRows.vue';
import HexRangeViewer from '@/components/capture/HexRangeViewer.vue';
import DissectSessionPanel from '@/components/capture/DissectSessionPanel.vue';
import EmptyState from '@/components/ui/EmptyState.vue'
import { SNIFF_DETAIL_TOP_RATIO } from '@/components/capture/captureLayout';
import './capture-common.css';
import './capture-nic.css';

const props = defineProps({
  active: { type: Boolean, default: true },
  proxyRunning: { type: Boolean, default: false },
  filterText: { type: String, default: '' },
  kindFilter: { type: String, default: 'all' },
  captureView: { type: String, default: 'tcp' },
});

const emit = defineEmits([
  'update:running',
  'update:filterText',
  'update:captureFilterActive',
  'update:stats',
  'update:devices',
]);

const {
  devices,
  selectedInterface,
  showTunHint,
  showRawFallbackHint,
  isRunning,
  packetCount,
  selectedConnection,
  selectedConnectionPackets,
  selectedConnectionPacketTotal,
  detailLoading,
  packetDetailVisible,
  selectedPacket,
  packetLayerTree,
  packetRawHex,
  packetLayerError,
  packetLayerLoading,
  connections,
  displayConnections,
  connRevision,
  isOutbound,
  formatTime,
  formatTimeShort,
  formatBytes,
  formatHTTP,
  startCapture: startCaptureNic,
  stopCapture: stopCaptureNic,
  clearData: clearNicData,
  refreshDevices,
  openCaptureFilter,
  applyCaptureFilterSettings,
  clearCaptureFilterSettings,
  captureFilterVisible,
  captureFilterDraft,
  captureFilterActive,
  closeConnectionDetail,
  openConnectionDetail,
  selectPacket,
  closePacketDetail,
  exportConnection,
  exportNicPcap,
  exportConnectionPcap,
  importNicPcap,
  initNicView,
  loadDevices,
} = useCaptureNic({
  active: toRef(props, 'active'),
  filterText: toRef(props, 'filterText'),
  kindFilter: toRef(props, 'kindFilter'),
});

const packetDetailHex = computed(
  () => packetRawHex.value || selectedPacket.value?.payload || '',
);

const nicMainRef = ref(null);
const nicTopRowPx = ref(0);
let nicResizeMode = null;
let nicResizeStartY = 0;
let nicResizeStartH = 0;

const nicTopRowStyle = computed(() =>
  packetDetailVisible.value && selectedPacket.value && nicTopRowPx.value > 0
    ? { height: `${nicTopRowPx.value}px` }
    : { flex: '1', minHeight: 0 },
);

const clamp = (n, min, max) => Math.min(max, Math.max(min, n));

function initNicTopRowHeight() {
  const el = nicMainRef.value;
  if (!el) return;
  const h = el.clientHeight;
  nicTopRowPx.value = clamp(Math.floor(h * SNIFF_DETAIL_TOP_RATIO), 180, h - 150);
}

function onNicResizeMove(e) {
  const main = nicMainRef.value;
  if (!main || nicResizeMode !== 'v') return;
  const maxH = main.clientHeight - 120;
  nicTopRowPx.value = clamp(nicResizeStartH + (e.clientY - nicResizeStartY), 100, maxH);
}

function onNicResizeEnd() {
  nicResizeMode = null;
  document.removeEventListener('mousemove', onNicResizeMove);
  document.removeEventListener('mouseup', onNicResizeEnd);
  document.body.style.cursor = '';
  document.body.style.userSelect = '';
}

function startNicDetailResize(e) {
  e.preventDefault();
  nicResizeMode = 'v';
  nicResizeStartY = e.clientY;
  nicResizeStartH = nicTopRowPx.value || nicMainRef.value?.querySelector('.nic-top-row')?.clientHeight || 200;
  document.body.style.userSelect = 'none';
  document.body.style.cursor = 'row-resize';
  document.addEventListener('mousemove', onNicResizeMove);
  document.addEventListener('mouseup', onNicResizeEnd);
}

async function onSelectPacket(packet) {
  const wasOpen = packetDetailVisible.value;
  await selectPacket(packet);
  if (!wasOpen) {
    await nextTick();
    requestAnimationFrame(initNicTopRowHeight);
  }
}

const connTableRef = ref(null);

function isEditableKeyTarget(el) {
  if (!el || typeof el !== 'object') return false;
  const node = el.nodeType === 3 ? el.parentElement : el;
  if (!(node instanceof Element)) return false;
  const tag = node.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  if (node instanceof HTMLElement && node.isContentEditable) return true;
  return !!node.closest('input, textarea, select, [contenteditable="true"]');
}

async function onSelectConnection(conn) {
  if (!conn) return;
  closePacketDetail();
  await openConnectionDetail(conn);
}

async function navigateConnection(delta) {
  const list = displayConnections.value;
  if (!list.length) return;
  const key = selectedConnection.value?.key;
  let idx = key ? list.findIndex((c) => c.key === key) : -1;
  if (idx < 0) {
    idx = delta > 0 ? 0 : list.length - 1;
  } else {
    idx = Math.max(0, Math.min(list.length - 1, idx + delta));
  }
  const conn = list[idx];
  if (!conn) return;
  if (conn.key !== selectedConnection.value?.key) {
    await onSelectConnection(conn);
  }
  await nextTick();
  connTableRef.value?.scrollToRow?.(idx, 'smart');
}

function onNicGlobalKeydown(e) {
  if (!props.active) return;
  if (e.key === 'Escape' && packetDetailVisible.value) {
    closePacketDetail();
    return;
  }
  if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
  if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
  if (isEditableKeyTarget(e.target)) return;
  if (captureFilterVisible.value) return;
  if (!displayConnections.value.length) return;
  e.preventDefault();
  navigateConnection(e.key === 'ArrowDown' ? 1 : -1);
}

function onCloseConnectionDetail() {
  closePacketDetail();
  closeConnectionDetail();
}

const {
  dissectors,
  enabledDissectors,
  selectedDissectorId,
  sessionConnKey,
  sessionActive,
  needMoreHint,
  frames,
  timelineRows,
  selectedFrameIndex,
  busy: dissectBusy,
  loadDissectors,
  selectDissectorFor,
  setTimelinePackets,
  startSession,
  stopSession,
} = useDissect();

watch(
  selectedConnectionPackets,
  (packets) => {
    if (!sessionConnKey.value || sessionConnKey.value === selectedConnection.value?.key) {
      setTimelinePackets(packets);
    }
  },
  { immediate: true },
);

const selectedDissectorName = computed(() => {
  const id = selectedDissectorId.value;
  const d = (dissectors.value || []).find((x) => x.id === id);
  return d?.name || id || '';
});

const dissectPanelVisible = ref(false);

const packetHexHighlight = ref(null);

function rangeFromNode(node) {
  if (!node) return null;
  const meta = node.meta;
  if (meta && meta.length > 0) {
    return {
      offset: Number(meta.offset) || 0,
      length: Number(meta.length) || 0,
      base: String(meta.base || 'plain').toLowerCase(),
    };
  }
  return null;
}

function onPacketTreeHover(node) {
  const range = rangeFromNode(node);
  packetHexHighlight.value = range ? { offset: range.offset, length: range.length } : null;
}

function cleanHexDigits(hex) {
  return String(hex || '').replace(/[^0-9a-fA-F]/g, '');
}

function sliceHexByMeta(hex, meta) {
  if (!meta || !(meta.length > 0)) return '';
  const clean = cleanHexDigits(hex);
  const start = Math.max(0, (Number(meta.offset) || 0) * 2);
  const end = start + Math.max(0, (Number(meta.length) || 0) * 2);
  return clean.slice(start, end);
}

function formatSubtreeText(node, indent = 0) {
  if (!node) return '';
  const pad = '  '.repeat(indent);
  let out = `${pad}${node.label || ''}\n`;
  for (const child of node.children || []) {
    out += formatSubtreeText(child, indent + 1);
  }
  return out;
}

async function copyTreeText(text, okMsg) {
  const payload = String(text || '').trimEnd();
  if (!payload) {
    toastWarning('没有可复制的内容');
    return;
  }
  const ok = await copyText(payload);
  if (ok) {
    showNotification({ message: okMsg || '已复制', type: STATUS_TYPE.SUCCESS });
  } else {
    toastWarning('复制失败');
  }
}

function onTreeCopyHex(node) {
  const meta = node?.meta;
  const hex = sliceHexByMeta(packetDetailHex.value, meta);
  copyTreeText(hex, '已复制十六进制');
}

function onTreeCopyRow(node) {
  copyTreeText(node?.label || '', '已复制本行');
}

function onTreeCopySubtree(node) {
  copyTreeText(formatSubtreeText(node), '已复制节点及子节点');
}

watch([packetLayerTree, packetDetailVisible], () => {
  packetHexHighlight.value = null;
});

/** 实时解析：仅网卡监听中且会话未关 */
const liveDissectActive = computed(() => isRunning.value && sessionActive.value);

const liveParsingThisConn = computed(
  () =>
    liveDissectActive.value &&
    !!selectedConnection.value?.key &&
    selectedConnection.value.key === sessionConnKey.value,
);

const liveParsingOtherConn = computed(
  () =>
    liveDissectActive.value &&
    !!selectedConnection.value?.key &&
    selectedConnection.value.key !== sessionConnKey.value,
);

const canOpenDissectPanel = computed(
  () =>
    frames.value.length > 0 ||
    (liveDissectActive.value && sessionConnKey.value === selectedConnection.value?.key),
);

watch(
  () => selectedConnection.value?.key,
  (key) => {
    if (key && !liveParsingThisConn.value) selectDissectorFor(selectedConnection.value);
  },
);

async function onStartDissect() {
  const key = selectedConnection.value?.key;
  if (!key) return;
  setTimelinePackets(selectedConnectionPackets.value);
  dissectPanelVisible.value = true;
  const ok = await startSession(key, { live: isRunning.value });
  if (!ok && !timelineRows.value.length) {
    dissectPanelVisible.value = false;
  }
}

async function onStopDissect() {
  await stopSession();
}

/** 重新开始抓包前先停解析，避免旧会话续吃同五元组新流 */
async function startCapture() {
  if (sessionActive.value || sessionConnKey.value) {
    await stopSession();
  }
  dissectPanelVisible.value = false;
  return startCaptureNic();
}

/** 停止网卡后不再有 live 数据，同步停解析（已解析帧仍保留可查看） */
async function stopCapture() {
  if (sessionActive.value || sessionConnKey.value) {
    await stopSession();
  }
  return stopCaptureNic();
}

async function clearData() {
  if (sessionActive.value || sessionConnKey.value) {
    await stopSession();
  }
  dissectPanelVisible.value = false;
  closePacketDetail();
  await clearNicData();
}

const DETAIL_PACKET_LIMIT = 1000;
const connectionNumbers = computed(() => {
  void connRevision.value;
  return new Map(connections.value.map((connection, index) => [connection.key, index + 1]));
});
/** 后端已按页返回最近 N 包，前端直接展示 */
const detailPackets = computed(() => selectedConnectionPackets.value || []);

const detailPacketsTruncated = computed(
  () => (selectedConnectionPacketTotal.value || selectedConnection.value?.packetCount || 0) > DETAIL_PACKET_LIMIT,
);

function formatEndpoint(ip, port) {
  return `${String(ip).includes(':') ? `[${ip}]` : ip}:${port}`;
}

function renderEndpointCell(rowData) {
  const src = formatEndpoint(rowData.srcIP, rowData.srcPort);
  const dst = formatEndpoint(rowData.dstIP, rowData.dstPort);
  const app = rowData.appName ? ` (${rowData.appName})` : '';
  const full = `${src} → ${dst}${app}`;
  return h(
    ElTooltip,
    { content: full, placement: 'top', showAfter: 400 },
    () =>
      h('div', { class: 'conn-table-endpoints' }, [
        h('span', { class: 'conn-endpoint' }, src),
        h('span', { class: 'conn-arrow' }, '→'),
        h('span', { class: 'conn-endpoint highlight' }, dst),
        rowData.appName
          ? h('span', { class: 'conn-time', style: 'margin-left:6px;opacity:0.78;' }, `[${rowData.appName}]`)
          : null,
      ]),
  );
}

const NIC_COL = {
  seq: 44,
  kind: 68,
  time: 112,
  packets: 48,
  bytes: 84,
  actions: 56,
};
const NIC_TABLE_FIXED_COL_WIDTH =
  NIC_COL.seq + NIC_COL.kind + NIC_COL.time + NIC_COL.packets + NIC_COL.bytes + NIC_COL.actions;

/** @returns {import('element-plus').Column[]} */
function getTableColumns(width) {
  const tableWidth = Math.max(480, Math.floor(width) || 480);
  const endpointsWidth = Math.max(160, tableWidth - NIC_TABLE_FIXED_COL_WIDTH);

  return [
    {
      key: 'seq',
      title: 'ID',
      width: NIC_COL.seq,
      align: 'left',
      class: 'col-seq',
      headerClass: 'col-seq',
      cellRenderer: ({ rowData }) =>
        h('span', { class: 'seq-no' }, String(connectionNumbers.value.get(rowData.key) || '—')),
    },
    {
      key: 'kind',
      title: '类型',
      width: NIC_COL.kind,
      cellRenderer: ({ rowData }) =>
        h(
          'span',
          { class: ['kind-badge', `kind-${String(rowData.kind).toLowerCase()}`] },
          rowData.kind,
        ),
    },
    {
      key: 'endpoints',
      title: '连接',
      width: endpointsWidth,
      cellRenderer: ({ rowData }) => renderEndpointCell(rowData),
    },
    {
      key: 'firstSeen',
      align: 'right',
      title: '时间',
      width: NIC_COL.time,
      cellRenderer: ({ rowData }) =>
        h('span', { class: 'conn-time' }, formatTimeShort(rowData.firstSeen)),
    },
    {
      key: 'packetCount',
      title: '包数',
      width: NIC_COL.packets,
      align: 'right',
      cellRenderer: ({ rowData }) =>
        h('span', { class: 'conn-stat' }, `${rowData.packetCount}`),
    },
    {
      key: 'totalBytes',
      title: '总字节',
      width: NIC_COL.bytes,
      align: 'right',
      cellRenderer: ({ rowData }) =>
        h('span', { class: 'conn-stat' }, formatBytes(rowData.totalBytes)),
    },
    {
      key: 'export',
      title: '',
      width: NIC_COL.actions,
      cellRenderer: ({ rowData }) =>
        h('span', { class: 'nic-row-actions' }, [
          h(
            'button',
            {
              type: 'button',
              class: 'nic-row-export-btn',
              title: '复制 hex',
              onClick: (event) => {
                event.stopPropagation();
                exportConnection(rowData);
              },
            },
            [h(CopyDocument)],
          ),
          h(
            'button',
            {
              type: 'button',
              class: 'nic-row-export-btn',
              title: '导出 pcap',
              onClick: (event) => {
                event.stopPropagation();
                exportConnectionPcap(rowData);
              },
            },
            [h(Upload)],
          ),
        ]),
    },
  ];
}

const rowClassName = ({ rowData }) =>
  selectedConnection.value?.key === rowData.key ? 'nic-row-active' : '';

const rowEventHandlers = {
  onClick: ({ rowData }) => onSelectConnection(rowData),
};

watch(
  () => props.active,
  (active) => {
    if (active) {
      nextTick(() => window.dispatchEvent(new Event('resize')));
    }
  },
);

watch(isRunning, (running) => emit('update:running', running), { immediate: true });
watch(captureFilterActive, (active) => emit('update:captureFilterActive', active), { immediate: true });

watch(
  [packetCount, () => connections.value.length, devices, selectedInterface],
  () => {
    emit('update:stats', {
      packetCount: packetCount.value,
      connectionCount: connections.value.length,
    });
    emit('update:devices', {
      devices: devices.value || [],
      selectedInterface: selectedInterface.value || '',
    });
  },
  { immediate: true, deep: true },
);

const setSelectedInterface = (name) => {
  selectedInterface.value = name || '';
};

defineExpose({
  startCapture,
  stopCapture,
  isRunning,
  selectedInterface,
  setSelectedInterface,
  devices,
  packetCount,
  connections,
  loadDevices,
  refreshDevices,
  openCaptureFilter,
  reloadDissectors: loadDissectors,
  clearData,
  exportNicPcap,
  importNicPcap,
});

onMounted(async () => {
  window.addEventListener('keydown', onNicGlobalKeydown);
  await loadDissectors();
  await initNicView();
});

onUnmounted(() => {
  window.removeEventListener('keydown', onNicGlobalKeydown);
  onNicResizeEnd();
});
</script>
