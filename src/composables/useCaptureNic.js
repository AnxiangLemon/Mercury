import { formatBytes } from '@/utils/sniff';
import { ref, computed, watch, onActivated, onDeactivated, onUnmounted, shallowRef } from 'vue';
import { ElLoading } from 'element-plus';
import { showNotification, toastWarning, toastInfo, toastError, reportOperationError } from '@/utils/notification';
import { showSniffStartGuide } from '@/utils/sniffStartGuide';
import { confirmUnsavedCapture } from '@/utils/confirm';
import { STATUS_TYPE, setLoadingProgress } from '@/composables/appStatus';
import * as GoApp from '@/desktop/api';
import { Events } from '@/desktop/runtime';

function isCancelError(error) {
  const detail = error?.message || String(error || '');
  return detail.includes('已取消') || detail.toLowerCase().includes('cancel');
}

async function withExportLoading(task, text = '正在导出 pcap…') {
  const loading = ElLoading.service({
    lock: true,
    text,
    background: 'rgba(0, 0, 0, 0.28)',
  });
  try {
    return await task();
  } finally {
    loading.close();
  }
}
import {
  loadCaptureFilterRules,
  saveCaptureFilterRules,
  parseCaptureFilterText,
  rulesToBpf,
  DEFAULT_BPF,
} from '@/utils/captureFilter';
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore';
import { copyText } from '@/utils/cryptUtils';

/** 批量刷新 UI 的间隔（毫秒） */
const FLUSH_INTERVAL_MS = 80;
/** 待处理队列上限 */
const MAX_PENDING_UPDATES = 2000;
// 没有下一批可供比对时低频复核，给刚写入、尚未送达的批次留出时间。
const IDLE_STATUS_MS = 5000;
const BATCH_GRACE_MS = 500;
// 停止超时后，线程仍可能自行退出且没有尾批。仅在接下来的 10 秒内复核。
const STOP_RECHECK_DELAYS_MS = [500, 1500, 3000, 5000];

/** 稳定 id/stickyKey：切包后可按协议层+字段名恢复选中 */
function layersToTreeNodes(layers) {
  if (!Array.isArray(layers)) return [];
  const protoCount = Object.create(null);
  return layers.map((layer, i) => {
    const baseProto = layer.proto || `L${i}`;
    const n = (protoCount[baseProto] = (protoCount[baseProto] || 0) + 1);
    const protoKey = n > 1 ? `${baseProto}#${n}` : baseProto;
    const layerId = `layer:${protoKey}`;
    const layerMeta =
      layer.length > 0
        ? { offset: layer.offset ?? 0, length: layer.length, base: 'wire' }
        : null;
    const children = (layer.fields || []).map((f) => ({
      id: `${layerId}/field:${f.label}`,
      stickyKey: `${protoKey}|${f.label}`,
      label: `${f.label}: ${f.value}`,
      meta: {
        offset: f.offset ?? 0,
        length: f.length ?? 0,
        base: 'wire',
      },
    }));
    return {
      id: layerId,
      stickyKey: `${protoKey}|`,
      label: layer.summary || layer.proto || `Layer ${i}`,
      proto: layer.proto,
      meta: layerMeta,
      children: children.length ? children : undefined,
    };
  });
}


/** @param {Record<string, any>} [options] */
export function useCaptureNic({ active, filterText, kindFilter } = {}) {
  const devices = ref([]);
  const selectedInterface = ref('');
  const isRunning = ref(false);

  /** @type {import('vue').ShallowRef<Map<string, any>>} 仅连接摘要，不含 payload */
  const connByKey = shallowRef(new Map());
  const connectionOrder = ref([]);
  const packetCount = ref(0);

  /** @type {object[]} */
  let pendingUpdates = [];
  let pendingRowCount = 0;
  let coveredCount = 0;
  let flushTimer = null;
  let tableDirty = false;
  let syncGeneration = 0;
  let readingSnapshot = false;
  let needsSnapshot = false;

  const connRevision = ref(0);

  const selectedConnection = ref(null);
  /** @type {import('vue').Ref<any[]>} 当前选中连接的包页（按需加载） */
  const selectedConnectionPackets = ref([]);
  /** 连接详情总包数（可大于当前页） */
  const selectedConnectionPacketTotal = ref(0);
  const DETAIL_PAGE_SIZE = 1000;
  const detailLoading = ref(false);
  const packetDetailVisible = ref(false);
  const selectedPacket = ref(null);
  const viewMode = ref('hex');
  /** @type {import('vue').Ref<object[]>} el-tree 节点 */
  const packetLayerTree = ref([]);
  const packetRawHex = ref('');
  const packetLayerError = ref('');
  const packetLayerLoading = ref(false);

  const captureFilterText = ref(loadCaptureFilterRules());
  const captureFilterDraft = ref(captureFilterText.value);
  const captureFilterVisible = ref(false);

  const savedInterface = () => getPrefSection('capture')?.selectedInterface || '';

  const persistSelectedInterface = (name) => {
    if (name) {
      patchPrefSection('capture', { selectedInterface: name });
    }
  };

  let unsubscribeNicConn = null;
  let unsubscribeNicCleared = null;
  let unsubscribeNicWarn = null;
  let streamGeneration = 0;

  const parsedCaptureFilter = computed(() => parseCaptureFilterText(captureFilterText.value));
  const captureFilterActive = computed(() => parsedCaptureFilter.value.rules.length > 0);

  const connections = computed(() => connectionOrder.value);

  const selectedDevice = computed(() =>
    devices.value.find((d) => d.name === selectedInterface.value),
  );

  const deviceIPs = computed(() => selectedDevice.value?.ips || []);

  const displayConnections = computed(() => {
    // 依赖 connRevision：flush 后即使数组就地变更也能重跑过滤
    void connRevision.value;
    let list = connectionOrder.value;

    const kind = kindFilter?.value || 'all';
    if (kind !== 'all') {
      const kindMap = { http: 'HTTP', tls: 'TLS', tcp: 'TCP', udp: 'UDP' };
      const target = kindMap[kind];
      if (target) list = list.filter((c) => c.kind === target);
    }

    const f = (filterText?.value || '').trim().toLowerCase();
    if (f) {
      list = list.filter(
        (conn) =>
          conn.srcIP.toLowerCase().includes(f) ||
          conn.dstIP.toLowerCase().includes(f) ||
          String(conn.srcPort).includes(f) ||
          String(conn.dstPort).includes(f) ||
          conn.protocol.toLowerCase().includes(f) ||
          conn.kind.toLowerCase().includes(f),
      );
    }

    return list;
  });

  const buildCaptureBpf = (rules = parsedCaptureFilter.value.rules) => {
    const { bpf, degradedScope } = rulesToBpf(rules, deviceIPs.value);
    return { bpf: bpf || DEFAULT_BPF, degradedScope };
  };

  const isOutbound = (packet, conn) => {
    if (packet?.direction) return packet.direction === 'out';
    return packet.srcIP === conn.srcIP && packet.srcPort === conn.srcPort;
  };

  const formatTime = (timestamp) => {
    if (!timestamp) return '';
    return new Date(timestamp).toLocaleString('zh-CN');
  };

  const formatTimeShort = (timestamp) => {
    if (!timestamp) return '';
    const d = new Date(timestamp);
    const h = String(d.getHours()).padStart(2, '0');
    const m = String(d.getMinutes()).padStart(2, '0');
    const s = String(d.getSeconds()).padStart(2, '0');
    const ms = String(d.getMilliseconds()).padStart(3, '0');
    return `${h}:${m}:${s}.${ms}`;
  };

  const formatHexLines = (hex) => {
    if (!hex) return [];
    const normalized = hex.replace(/[^0-9a-fA-F]/g, '');
    if (!normalized) return [];
    const bytes = [];
    for (let i = 0; i < normalized.length; i += 2) {
      bytes.push(normalized.slice(i, i + 2).toUpperCase());
    }
    const lines = [];
    for (let i = 0; i < bytes.length; i += 16) {
      lines.push(bytes.slice(i, i + 16).join(' '));
    }
    return lines;
  };

  /** 连续 hex，由容器宽度自然折行 */
  const formatHexContinuous = (hex) => {
    if (!hex) return '';
    return hex.replace(/[^0-9a-fA-F]/g, '').toUpperCase();
  };

  const formatHex = (hex) => formatHexContinuous(hex);

  const hexToText = (hex) => {
    if (!hex) return '(空)';
    try {
      let str = '';
      for (let i = 0; i < hex.length; i += 2) {
        const code = parseInt(hex.substr(i, 2), 16);
        str += code >= 32 && code < 127 ? String.fromCharCode(code) : '.';
      }
      return str;
    } catch {
      return '(解析失败)';
    }
  };

  const formatHTTP = (http) => (http ? http.split('\n')[0] : '');
  const headersArray = (headers) =>
    Object.entries(headers || {}).map(([key, value]) => ({ key, value }));

  function resetConnections() {
    cancelStopCheck();
    cancelPendingReads();
    coveredCount = 0;
    lastStatusWarn = '';
    connByKey.value = new Map();
    connectionOrder.value = [];
    packetCount.value = 0;
    closeConnectionDetail();
    closePacketDetail();
    tableDirty = false;
  }

  // 停止、清空、换页和新快照都会使旧列表、包数和详情请求失效。
  function cancelPendingReads() {
    syncGeneration++;
    readingSnapshot = false;
    needsSnapshot = false;
    clearTimeout(flushTimer);
    flushTimer = null;
    pendingUpdates = [];
    pendingRowCount = 0;
    clearTimeout(packetCountTimer);
    packetCountTimer = null;
    clearTimeout(heartbeatTimer);
    heartbeatTimer = null;
    clearTimeout(detailRefreshTimer);
    detailRefreshTimer = null;
    detailFetchSeq++;
    detailLoading.value = false;
  }

  function markTableDirty() {
    tableDirty = true;
  }

  function flushTableIfDirty() {
    if (!tableDirty) return;
    connectionOrder.value = connectionOrder.value.slice();
    connRevision.value += 1;
    tableDirty = false;
  }

  function scheduleConnFlush() {
    if (flushTimer || readingSnapshot) return;
    flushTimer = setTimeout(() => {
      flushTimer = null;
      if (needsSnapshot) void refreshConnections();
      else ingestPendingUpdates();
    }, FLUSH_INTERVAL_MS);
  }

  function upsertConnSummary(summary) {
    if (!summary?.key) return;

    const map = connByKey.value;
    let conn = map.get(summary.key);
    // 必须在 Object.assign 之前取旧计数（selected 与 map 里常是同一引用）
    const prevCount = conn?.packetCount || 0;
    const isSelected = selectedConnection.value?.key === summary.key;
    const nextCount = summary.packetCount || 0;

    // 环形缓冲淘汰光后：后端推 count=0，从前端列表移除
    if (nextCount <= 0) {
      if (conn) {
        map.delete(summary.key);
        const order = connectionOrder.value;
        const idx = order.indexOf(conn);
        if (idx >= 0) order.splice(idx, 1);
        markTableDirty();
      }
      if (isSelected) {
        closeConnectionDetail();
        closePacketDetail();
      }
      return;
    }

    // 网卡记录在清空前只追加。快照已包含的旧事件不能覆盖更新的包数。
    if (nextCount < prevCount) return;
    if (!conn) {
      conn = { ...summary };
      map.set(summary.key, conn);
      connectionOrder.value.push(conn);
      markTableDirty();
    } else {
      Object.assign(conn, summary);
      const order = connectionOrder.value;
      const idx = order.indexOf(conn);
      if (idx >= 0 && idx < order.length - 1) {
        order.splice(idx, 1);
        order.push(conn);
      }
      markTableDirty();
    }

    if (isSelected) {
      selectedConnection.value = conn;
      const shown = selectedConnectionPackets.value?.length || 0;
      if (nextCount !== prevCount || nextCount !== shown) {
        scheduleDetailRefresh(summary.key);
      }
    }
  }

  let detailRefreshTimer = null;
  let detailFetchSeq = 0;
  async function fetchConnectionPackets(connKey, { showLoading = false } = {}) {
    if (!connKey) return;
    const seq = ++detailFetchSeq;
    if (showLoading) detailLoading.value = true;
    try {
      // offset=-1：取最后一页；避免一次拉全连接 hex
      const page = await GoApp.GetConnectionPackets(connKey, -1, DETAIL_PAGE_SIZE);
      if (seq !== detailFetchSeq) return;
      if (selectedConnection.value?.key !== connKey) return;
      const list = page.packets || [];
      const total = page.total ?? list.length;
      selectedConnectionPackets.value = list;
      selectedConnectionPacketTotal.value = total;
      const conn = selectedConnection.value;
      if (conn?.key === connKey) {
        // 摘要以服务端聚合为准；仅在缺失时用页数据兜底
        if (conn.packetCount == null || conn.packetCount < total) {
          conn.packetCount = total;
        }
        const mapConn = connByKey.value.get(connKey);
        if (mapConn && mapConn !== conn && (mapConn.packetCount == null || mapConn.packetCount < total)) {
          mapConn.packetCount = total;
        }
        markTableDirty();
      }
      return true;
    } catch (error) {
      if (seq !== detailFetchSeq) return;
      if (showLoading) {
        reportOperationError('加载连接详情', error);
        selectedConnectionPackets.value = [];
      }
    } finally {
      if (seq === detailFetchSeq) {
        detailLoading.value = false;
      }
    }
  }

  function scheduleDetailRefresh(connKey) {
    if (!connKey || selectedConnection.value?.key !== connKey) return;
    if (!isRunning.value || readingSnapshot || pageSuspended || active?.value === false) return;
    if (detailRefreshTimer) clearTimeout(detailRefreshTimer);
    detailRefreshTimer = setTimeout(() => {
      detailRefreshTimer = null;
      if (pageSuspended || active?.value === false) return;
      const key = selectedConnection.value?.key;
      if (!key || key !== connKey) return;
      fetchConnectionPackets(key);
    }, 120);
  }

  function coveredPackets() {
    // 旧版事件只有摘要数组。在静止复核或切入新版批次时再汇总，避免每批扫表。
    if (coveredCount == null) {
      coveredCount = 0;
      for (const row of connByKey.value.values()) coveredCount += row.packetCount;
    }
    return coveredCount;
  }

  function ingestPendingUpdates() {
    if (pendingUpdates.length === 0) return;
    const batches = pendingUpdates;
    pendingUpdates = [];
    pendingRowCount = 0;
    for (const { rows, from, count } of batches) {
      if (count != null) {
        // 快照可能已覆盖整批或其中一部分。只在两个范围完全断开时补快照。
        if (count <= coveredPackets()) continue;
        if (from > coveredCount) {
          void refreshConnections();
          return;
        }
      }
      for (const summary of rows) upsertConnSummary(summary);
      coveredCount = count;
    }
    flushTableIfDirty();
    refreshPacketCountDebounced();
  }

  let packetCountTimer = null;
  let heartbeatTimer = null;
  let statusRequest = 0;
  let appliedStatusRequest = 0;
  let lastStatusWarn = '';
  function showNicWarning(message) {
    if (!message || message === lastStatusWarn) return;
    lastStatusWarn = message;
    toastWarning(message);
  }

  function applyPacketStatus(st) {
    packetCount.value = st.count ?? 0;
    if (st.writeStopped) {
      showNicWarning(st.lastError || st.warn || '网卡会话文件已停止写入');
      return;
    }
    // droppedQueue 是兼容旧接口的字段名，后端仅在会话包数达到上限后累加。
    if (st.droppedQueue > 0 && (!st.running || !st.warn)) {
      showNicWarning(`网卡会话包数已达上限，${st.droppedQueue} 个包未保存`);
    } else {
      showNicWarning(st.warn || st.lastError);
    }
  }

  function scheduleHeartbeat() {
    clearTimeout(heartbeatTimer);
    if (!isRunning.value || !unsubscribeNicConn || stopCheckTimer || packetCountTimer) return;
    heartbeatTimer = setTimeout(() => void readLiveStatus(true), IDLE_STATUS_MS);
  }

  async function readLiveStatus(checkTail) {
    const generation = syncGeneration;
    const request = ++statusRequest;
    try {
      const st = await GoApp.GetPacketStatus();
      // 只丢弃已被更新结果覆盖的响应。慢请求不能因为后续查询仍在途中就一直被忽略。
      if (generation !== syncGeneration || request < appliedStatusRequest) return;
      appliedStatusRequest = request;
      if (isRunning.value && st.running === false) return syncStoppedCapture(st);
      applyPacketStatus(st);
      if (checkTail && request === statusRequest && !packetCountTimer && !pendingUpdates.length &&
          Number.isSafeInteger(st.count) && st.count !== coveredPackets()) {
        heartbeatTimer = setTimeout(() => {
          if (generation !== syncGeneration || request !== statusRequest) return;
          if (!pendingUpdates.length && st.count !== coveredPackets()) void refreshConnections();
          else scheduleHeartbeat();
        }, BATCH_GRACE_MS);
        return;
      }
    } catch {
      // 临时查询失败，下一次批次或空闲复核时再读。
    }
    if (generation === syncGeneration && request === statusRequest) scheduleHeartbeat();
  }

  function refreshPacketCountDebounced() {
    clearTimeout(heartbeatTimer);
    if (packetCountTimer) return;
    packetCountTimer = setTimeout(() => {
      packetCountTimer = null;
      void readLiveStatus(false);
    }, 250);
  }

  function enqueueConnUpdates(batch) {
    const rows = Array.isArray(batch) ? batch : batch?.rows;
    if (needsSnapshot || !Array.isArray(rows) || !rows.length) return;
    if (pendingRowCount + rows.length > MAX_PENDING_UPDATES) {
      // 仅界面摘要落后。下个刷新周期回读后端，不能当成抓包丢失。
      needsSnapshot = true;
    } else {
      const { from, count } = batch;
      const versioned = Number.isSafeInteger(from) && from >= 0 && Number.isSafeInteger(count) && count > from;
      pendingUpdates.push({ rows, from, count: versioned ? count : null });
      pendingRowCount += rows.length;
    }
    scheduleConnFlush();
  }

  async function loadConnectionsBulk(list) {
    // 切换 TCP/HTTP 视图会 pause → 再 startNicSync 全量刷新；保留右侧详情选中，避免「切回来详情被关掉」
    const prevKey = selectedConnection.value?.key || '';
    const prevPacketId = selectedPacket.value?.id;
    const keepPacketDetail = packetDetailVisible.value && prevPacketId != null;
    const rows = Array.isArray(list) ? list.filter(row => row?.key && row.packetCount > 0) : [];
    coveredCount = rows.reduce((total, row) => total + row.packetCount, 0);
    connByKey.value = new Map(rows.map(row => [row.key, row]));
    connectionOrder.value = rows;
    connRevision.value++;
    tableDirty = false;

    const conn = connByKey.value.get(prevKey);
    if (!conn) {
      closeConnectionDetail();
      closePacketDetail();
      return;
    }
    selectedConnection.value = conn;
    const loaded = await fetchConnectionPackets(prevKey);
    if (!loaded || !keepPacketDetail || selectedConnection.value?.key !== prevKey ||
        !packetDetailVisible.value || selectedPacket.value?.id !== prevPacketId) return;
    const pkt = selectedConnectionPackets.value.find((p) => p.id === prevPacketId);
    if (pkt) {
      if (releasedPacketId === pkt.id) {
        releasedPacketId = '';
        void selectPacket(pkt);
      } else {
        selectedPacket.value = pkt;
      }
    } else {
      closePacketDetail();
    }
  }

  const disableNicStream = () => {
    streamGeneration++;
    cancelStopCheck();
    if (unsubscribeNicConn) {
      GoApp.SetNicPacketStreamEnabled(false).catch(() => {});
      unsubscribeNicConn();
      unsubscribeNicConn = null;
    }
    if (unsubscribeNicCleared) {
      unsubscribeNicCleared();
      unsubscribeNicCleared = null;
    }
    if (unsubscribeNicWarn) {
      unsubscribeNicWarn();
      unsubscribeNicWarn = null;
    }
    cancelPendingReads();
  };

  const bindNicEvents = () => {
    if (unsubscribeNicConn) return;
    const stream = ++streamGeneration;
    unsubscribeNicConn = Events.On('nic-conn-batch', ({ data: batch }) => {
      if (stream === streamGeneration) enqueueConnUpdates(batch);
    });
    unsubscribeNicCleared = Events.On('nic-packets-cleared', () => {
      if (stream === streamGeneration) resetConnections();
    });
    unsubscribeNicWarn = Events.On('nic-capture-warn', ({ data: msg }) => {
      if (stream === streamGeneration && msg) showNicWarning(String(msg));
    });
    return GoApp.SetNicPacketStreamEnabled(true, true).catch(() => {});
  };

  const syncRunningState = async () => {
    const generation = syncGeneration;
    const st = await GoApp.GetPacketStatus();
    if (generation !== syncGeneration) return;
    if (!st.running) return syncStoppedCapture(st);
    isRunning.value = true;
    await startNicSync();
  };

  async function syncStoppedCapture(status = null) {
    isRunning.value = false;
    disableNicStream();
    // 已确认线程退出，再拉取列表，避免使用停止前并发读取的旧快照。
    await refreshConnections(status);
  }

  let stopCheckTimer = null;
  function cancelStopCheck() {
    clearTimeout(stopCheckTimer);
    stopCheckTimer = null;
  }

  function scheduleStopCheck(attempt = 0) {
    if (!isRunning.value || pageSuspended || active?.value === false || attempt >= STOP_RECHECK_DELAYS_MS.length) return;
    const timer = setTimeout(async () => {
      const st = await GoApp.GetPacketStatus().catch(() => null);
      // 切页、清空或启动新会话会使已发出的查询失效。
      if (timer !== stopCheckTimer) return;
      stopCheckTimer = null;
      if (st?.running === false) await syncStoppedCapture(st);
      else scheduleStopCheck(attempt + 1);
    }, STOP_RECHECK_DELAYS_MS[attempt]);
    stopCheckTimer = timer;
  }

  async function reconcileStopFailure() {
    cancelStopCheck();
    scheduleStopCheck();
    await syncRunningState().catch(() => {});
  }

  const clearDataSilent = async () => {
    try {
      await GoApp.ClearPackets();
    } catch (error) {
      // 后端先停抓包再重置存储。失败时保留原表，回读实际运行状态和尾批。
      await reconcileStopFailure();
      throw error;
    }
    isRunning.value = false;
    disableNicStream();
    resetConnections();
  };

  /** @returns {Promise<boolean>} 是否已成功启动（取消/失败为 false） */
  const startCapture = async () => {
    try {
      if (!selectedInterface.value) {
        toastWarning('请先选择网络接口');
        return false;
      }
      const hasData = packetCount.value > 0 || connections.value.length > 0;
      if (hasData) {
        const choice = await confirmUnsavedCapture();
        if (!choice) return false;
        if (choice === 'save') {
          try {
            const path = await GoApp.SelectPcapSaveFile('');
            if (!path) return false;
            const msg = await withExportLoading(() => GoApp.ExportNicPcapToPath(path));
            if (msg) showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
          } catch (error) {
            if (isCancelError(error)) return false;
            reportOperationError('导出 pcap', error);
            return false;
          }
        }
        try {
          await clearDataSilent();
        } catch (error) {
          reportOperationError('清空捕获', error);
          return false;
        }
      }
      const { bpf, degradedScope } = buildCaptureBpf();
      if (degradedScope) {
        toastWarning('当前网卡无本机 IP，remote/local 已按 both 处理');
      }
      const result = await GoApp.StartPacketCapture(selectedInterface.value, bpf);
      cancelStopCheck();
      cancelPendingReads();
      showNotification({ message: result, type: STATUS_TYPE.SUCCESS });
      isRunning.value = true;
      await startNicSync();
      return true;
    } catch (error) {
      await showSniffStartGuide(error, {
        mode: 'nic',
        actionLabel: '启动捕获',
      });
      return false;
    }
  };

  const stopCapture = async () => {
    try {
      const result = await GoApp.StopPacketCapture();
      showNotification({ message: result, type: STATUS_TYPE.SUCCESS });
      await syncStoppedCapture();
    } catch (error) {
      reportOperationError('停止捕获', error);
      // 停止超时时线程可能还在运行，也可能仅是索引写入失败。
      await reconcileStopFailure();
    }
  };

  const refreshConnections = async (knownStatus = null) => {
    cancelPendingReads();
    const generation = syncGeneration;
    readingSnapshot = true;
    // 停止后没有下一批推送，单独重试失败的读取一次。
    const read = async (request) => {
      try {
        return await request();
      } catch (error) {
        if (generation !== syncGeneration || isRunning.value) throw error;
        return request();
      }
    };
    try {
      const [rows, status] = await Promise.allSettled([
        read(GoApp.GetNicConnections),
        knownStatus ?? read(GoApp.GetPacketStatus),
      ]);
      if (generation !== syncGeneration) return;
      if (status.status === 'fulfilled') {
        if (isRunning.value && status.value.running === false) return syncStoppedCapture(status.value);
        applyPacketStatus(status.value);
      } else if (rows.status === 'fulfilled') {
        // 每个已保存的数据包仅归属一个连接，此处使用未经过界面筛选的完整列表。
        packetCount.value = rows.value.reduce((total, row) => total + row.packetCount, 0);
      }
      if (rows.status === 'rejected') throw rows.reason;
      await loadConnectionsBulk(rows.value);
      if (status.status === 'rejected') throw status.reason;
    } catch (e) {
      if (generation === syncGeneration) reportOperationError('刷新网卡捕获记录', e);
    } finally {
      if (generation === syncGeneration) {
        readingSnapshot = false;
        if (needsSnapshot || pendingUpdates.length) scheduleConnFlush();
        scheduleHeartbeat();
      }
    }
  };

  const loadConnectionDetail = async (conn) => {
    if (!conn?.key) return;
    selectedConnectionPackets.value = [];
    await fetchConnectionPackets(conn.key, { showLoading: true });
  };

  const startNicSync = async () => {
    // 先订阅，再取快照。读取期间收到的增量留到快照提交后处理。
    if (isRunning.value && !pageSuspended && active?.value !== false) {
      const generation = syncGeneration;
      await bindNicEvents();
      if (generation !== syncGeneration) return;
    }
    await refreshConnections();
  };

  /** 仅暂停事件流，不清空已抓取的连接（停止捕获后切换选项卡仍可查看） */
  const pauseNicSync = () => {
    disableNicStream();
  };

  const clearData = async () => {
    try {
      const wasRunning = isRunning.value;
      await clearDataSilent();
      const message = wasRunning ? '已停止网卡抓包并清空记录' : '已清空';
      showNotification({ message, type: STATUS_TYPE.SUCCESS });
    } catch (error) {
      reportOperationError('清空捕获', error);
    }
  };

  const openCaptureFilter = () => {
    captureFilterDraft.value = captureFilterText.value;
    captureFilterVisible.value = true;
  };

  const applyCaptureFilterSettings = async () => {
    const draft = captureFilterDraft.value.trim();
    const { rules, errors } = parseCaptureFilterText(draft);
    if (errors.length) {
      toastError(errors[0]);
      return;
    }
    try {
      const { bpf, degradedScope } = buildCaptureBpf(rules);
      if (degradedScope) {
        toastWarning('当前网卡无本机 IP，remote/local 已按 both 处理');
      }
      if (isRunning.value) {
        await GoApp.SetPacketCaptureFilter(bpf);
      }
      captureFilterText.value = draft;
      saveCaptureFilterRules(captureFilterText.value);
      captureFilterVisible.value = false;
      const tip = isRunning.value
        ? '捕获筛选仅对后续数据包生效，已有记录已保留'
        : '捕获筛选已保存，启动抓包时生效';
      showNotification({ message: tip, type: STATUS_TYPE.SUCCESS });
    } catch (error) {
      reportOperationError('应用捕获筛选', error);
    }
  };

  const clearCaptureFilterSettings = async () => {
    try {
      if (isRunning.value) {
        await GoApp.SetPacketCaptureFilter(DEFAULT_BPF);
      }
      captureFilterDraft.value = '';
      captureFilterText.value = '';
      saveCaptureFilterRules('');
      captureFilterVisible.value = false;
      const tip = isRunning.value ? '后续数据包已恢复默认筛选，已有记录已保留' : '捕获筛选已清除';
      showNotification({ message: tip, type: STATUS_TYPE.SUCCESS });
    } catch (error) {
      reportOperationError('清除捕获筛选', error);
    }
  };

  const openConnectionDetail = async (conn) => {
    if (!conn) return;
    const same = selectedConnection.value?.key === conn.key;
    selectedConnection.value = conn;
    // 再次点击同一连接时保持详情打开，不关闭也不强制重载
    if (same) return;
    await loadConnectionDetail(conn);
  };

  const closeConnectionDetail = () => {
    selectedConnection.value = null;
    selectedConnectionPackets.value = [];
    selectedConnectionPacketTotal.value = 0;
  };

  let packetLayerSeq = 0;
  let releasedPacketId = '';
  const selectPacket = async (packet) => {
    const requestSeq = ++packetLayerSeq;
    selectedPacket.value = packet;
    packetDetailVisible.value = true;
    packetLayerTree.value = [];
    packetRawHex.value = packet?.rawHex || '';
    packetLayerError.value = '';
    packetLayerLoading.value = true;
    try {
      const parsed = await GoApp.GetPacketLayerTree(packet.id);
      if (requestSeq !== packetLayerSeq || selectedPacket.value?.id !== packet.id) return;
      packetRawHex.value = parsed.rawHex || packet?.rawHex || '';
      packetLayerTree.value = layersToTreeNodes(parsed.layers || []);
    } catch (error) {
      if (requestSeq !== packetLayerSeq) return;
      packetLayerError.value = error?.message || String(error) || '无法加载协议树';
      packetLayerTree.value = [];
    } finally {
      if (requestSeq === packetLayerSeq) packetLayerLoading.value = false;
    }
  };

  const closePacketDetail = () => {
    packetLayerSeq++;
    releasedPacketId = '';
    selectedPacket.value = null;
    packetDetailVisible.value = false;
    packetLayerTree.value = [];
    packetRawHex.value = '';
    packetLayerError.value = '';
    packetLayerLoading.value = false;
  };

  const exportConnection = async (conn) => {
    if (!conn?.key) return;
    try {
      const text = await GoApp.ExportConnectionHex(conn.key);
      if (!text) {
        toastWarning('该连接没有可导出的数据');
        return;
      }
      const ok = await copyText(text);
      if (ok) {
        showNotification({ message: '已复制到剪贴板', type: STATUS_TYPE.SUCCESS });
      } else {
        reportOperationError('复制', new Error('复制失败'));
      }
    } catch (error) {
      reportOperationError('导出连接', error);
    }
  };

  const exportNicPcap = async () => {
    try {
      const path = await GoApp.SelectPcapSaveFile('');
      if (!path) return;
      const msg = await withExportLoading(() => GoApp.ExportNicPcapToPath(path));
      if (msg) showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
    } catch (error) {
      if (isCancelError(error)) return;
      reportOperationError('导出 pcap', error);
    }
  };

  const exportConnectionPcap = async (conn) => {
    if (!conn?.key) return;
    try {
      const path = await GoApp.SelectPcapSaveFile(`${String(conn.key).slice(0, 60)}.pcap`);
      if (!path) return;
      const msg = await withExportLoading(
        () => GoApp.ExportNicConnectionPcapToPath(conn.key, path),
        '正在导出连接 pcap…',
      );
      if (msg) showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
    } catch (error) {
      if (isCancelError(error)) return;
      reportOperationError('导出连接 pcap', error);
    }
  };

  const importNicPcap = async () => {
    if (isRunning.value) {
      toastWarning('请先停止网卡抓包再导入');
      return;
    }
    let loading = null;
    let unsubProgress = null;
    try {
      const path = await GoApp.SelectPcapOpenFile();
      if (!path) return;
      const base = path.split(/[/\\]/).pop() || 'pcap';
      const formatImportProgress = (p) => {
        const name = p?.fileName || base;
        if (p?.phase === 'flush') {
          return `正在导入 ${name}… 写入会话`;
        }
        const frames = Number(p?.frames) || 0;
        const kept = Number(p?.kept) || 0;
        const pct = Math.min(100, Math.max(0, Math.round(Number(p?.percent) || 0)));
        const framePart = frames > 0 ? `${frames.toLocaleString()} 帧` : '准备中';
        const keptPart = kept > 0 ? ` · 有效 ${kept.toLocaleString()}` : '';
        return `正在导入 ${name}… ${framePart}${keptPart} · ${pct}%`;
      };
      setLoadingProgress(`正在导入 ${base}…`);
      loading = ElLoading.service({
        lock: true,
        text: `正在导入 ${base}…`,
        background: 'rgba(0, 0, 0, 0.28)',
      });
      unsubProgress = Events.On('nic-pcap-import-progress', ({ data: p }) => {
        const text = formatImportProgress(p);
        setLoadingProgress(text);
        loading?.setText?.(text);
      });
      const msg = await GoApp.ImportNicPcapPath(path);
      if (!msg) return;
      showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
      await refreshConnections();
    } catch (error) {
      if (isCancelError(error)) return;
      reportOperationError('导入 pcap', error);
    } finally {
      unsubProgress?.();
      loading?.close();
    }
  };

  const loadDevices = async () => {
    try {
      const prev = selectedInterface.value || savedInterface();
      devices.value = await GoApp.GetPacketDevices();
      if (devices.value.length === 0) {
        selectedInterface.value = '';
        return;
      }
      if (prev && devices.value.some((d) => d.name === prev)) {
        selectedInterface.value = prev;
      } else if (!selectedInterface.value) {
        selectedInterface.value = devices.value[0].name;
      }
      persistSelectedInterface(selectedInterface.value);
    } catch (error) {
      reportOperationError('获取网络接口', error);
      throw error;
    }
  };

  const refreshDevices = async () => {
    if (isRunning.value) {
      toastInfo('嗅探进行中，请先停止后再切换网卡');
      return;
    }
    await loadDevices();
    showNotification({ message: '网卡列表已刷新', type: STATUS_TYPE.SUCCESS });
  };

  const initNicView = async () => {
    await loadDevices();
    await syncRunningState();
  };

  let releaseTimer;
  function scheduleRelease() {
    clearTimeout(releaseTimer);
    releaseTimer = setTimeout(() => {
      if (!pageSuspended && active?.value !== false) return;
      if (!packetDetailVisible.value || !selectedPacket.value?.id) return;
      releasedPacketId = selectedPacket.value.id;
      packetLayerSeq++;
      packetLayerTree.value = [];
      packetRawHex.value = '';
      packetLayerLoading.value = false;
    }, 120000);
  }
  watch(active, async (isActive) => {
    if (isActive && !pageSuspended) {
      clearTimeout(releaseTimer);
      await syncRunningState();
      startDetailPoll();
    } else {
      scheduleRelease();
      stopDetailPoll();
      pauseNicSync();
    }
  });

  watch(selectedInterface, (name) => {
    if (name && !isRunning.value) {
      persistSelectedInterface(name);
    }
  });

  // 选中连接期间：摘要包数变化或定时拉取，保证右侧包列表自动刷新
  let detailPollTimer = null;
  /** 顶层标签页被 keep-alive 停用后，避免后台继续轮询/收流 */
  let pageSuspended = false;

  const stopDetailPoll = () => {
    if (detailPollTimer) {
      clearInterval(detailPollTimer);
      detailPollTimer = null;
    }
  };

  const startDetailPoll = () => {
    stopDetailPoll();
    const key = selectedConnection.value?.key;
    if (!key || !isRunning.value || pageSuspended || active?.value === false) return;
    scheduleDetailRefresh(key);
    detailPollTimer = setInterval(() => {
      if (selectedConnection.value?.key === key) {
        scheduleDetailRefresh(key);
      }
    }, 500);
  };

  watch(
    () => [selectedConnection.value?.key, selectedConnection.value?.packetCount, isRunning.value],
    () => {
      startDetailPoll();
    },
  );

  onActivated(async () => {
    if (!pageSuspended) return;
    pageSuspended = false;
    if (active?.value === false) return;
    clearTimeout(releaseTimer);
    await syncRunningState();
    startDetailPoll();
  });

  onDeactivated(() => {
    pageSuspended = true;
    scheduleRelease();
    stopDetailPoll();
    pauseNicSync();
  });

  onUnmounted(() => {
    pageSuspended = true;
    clearTimeout(releaseTimer);
    stopDetailPoll();
    disableNicStream();
  });

  const hasVirtualDevice = computed(() => devices.value.some((d) => d.virtual));

  const showTunHint = computed(() => {
    if (!hasVirtualDevice.value) return false;
    const dev = selectedDevice.value;
    return !dev || !dev.virtual;
  });

  const showRawFallbackHint = computed(
    () => devices.value.length > 0 && devices.value.every((d) => d.name?.startsWith('raw://')),
  );

  return {
    devices,
    selectedInterface,
    selectedDevice,
    hasVirtualDevice,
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
    viewMode,
    packetLayerTree,
    packetRawHex,
    packetLayerError,
    packetLayerLoading,
    connections,
    displayConnections,
    connRevision,
    captureFilterText,
    captureFilterDraft,
    captureFilterVisible,
    captureFilterActive,
    parsedCaptureFilter,
    isOutbound,
    formatTime,
    formatTimeShort,
    formatBytes,
    formatHex,
    formatHexLines,
    formatHexContinuous,
    hexToText,
    formatHTTP,
    headersArray,
    syncRunningState,
    initNicView,
    startCapture,
    stopCapture,
    clearData,
    openCaptureFilter,
    applyCaptureFilterSettings,
    clearCaptureFilterSettings,
    openConnectionDetail,
    closeConnectionDetail,
    selectPacket,
    closePacketDetail,
    exportConnection,
    exportNicPcap,
    exportConnectionPcap,
    importNicPcap,
    loadDevices,
    refreshDevices,
  };
}
