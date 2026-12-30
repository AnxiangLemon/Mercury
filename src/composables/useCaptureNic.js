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
  let flushTimer = null;
  let tableDirty = false;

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
    cancelConnFlush();
    connByKey.value = new Map();
    connectionOrder.value = [];
    packetCount.value = 0;
    selectedConnection.value = null;
    selectedConnectionPackets.value = [];
    selectedConnectionPacketTotal.value = 0;
    tableDirty = false;
  }

  function cancelConnFlush() {
    if (flushTimer) {
      clearTimeout(flushTimer);
      flushTimer = null;
    }
    pendingUpdates = [];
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
    if (flushTimer) return;
    flushTimer = setTimeout(() => {
      flushTimer = null;
      ingestPendingUpdates();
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
        selectedConnection.value = null;
        selectedConnectionPackets.value = [];
        selectedConnectionPacketTotal.value = 0;
      }
      return;
    }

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
      // 增减都刷新，避免淘汰后摘要已降、详情仍旧，或摘要虚高、详情已少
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
    } catch (error) {
      if (seq !== detailFetchSeq) return;
      if (showLoading) {
        reportOperationError('加载连接详情', error);
        selectedConnectionPackets.value = [];
      }
    } finally {
      if (showLoading && seq === detailFetchSeq) {
        detailLoading.value = false;
      }
    }
  }

  function scheduleDetailRefresh(connKey) {
    if (!connKey || selectedConnection.value?.key !== connKey) return;
    if (pageSuspended || active?.value === false) return;
    if (detailRefreshTimer) clearTimeout(detailRefreshTimer);
    detailRefreshTimer = setTimeout(() => {
      detailRefreshTimer = null;
      if (pageSuspended || active?.value === false) return;
      const key = selectedConnection.value?.key;
      if (!key || key !== connKey) return;
      fetchConnectionPackets(key);
    }, 120);
  }

  function ingestPendingUpdates() {
    if (pendingUpdates.length === 0) return;
    const batch = pendingUpdates;
    pendingUpdates = [];
    for (const summary of batch) {
      upsertConnSummary(summary);
    }
    flushTableIfDirty();
    refreshPacketCountDebounced();
  }

  let packetCountTimer = null;
  let lastStatusWarn = '';
  function refreshPacketCountDebounced() {
    if (packetCountTimer) return;
    packetCountTimer = setTimeout(async () => {
      packetCountTimer = null;
      try {
        const st = await GoApp.GetPacketStatus();
        packetCount.value = st.count ?? 0;
        const warn = st.warn || (st.writeStopped ? '网卡会话磁盘配额已满，已停止写入' : '') ||
          (st.droppedQueue > 0 ? `抓包队列拥堵，已丢弃 ${st.droppedQueue} 包` : '');
        if (warn && warn !== lastStatusWarn) {
          lastStatusWarn = warn;
          toastWarning(warn);
        }
      } catch {
        /* ignore */
      }
    }, 250);
  }

  function enqueueConnUpdates(batch) {
    if (!Array.isArray(batch) || batch.length === 0) return;
    for (const summary of batch) {
      if (!summary?.key) continue;
      if (pendingUpdates.length >= MAX_PENDING_UPDATES) {
        pendingUpdates.shift();
      }
      pendingUpdates.push(summary);
    }
    scheduleConnFlush();
  }

  function loadConnectionsBulk(list) {
    // 切换 TCP/HTTP 视图会 pause → 再 startNicSync 全量刷新；保留右侧详情选中，避免「切回来详情被关掉」
    const prevKey = selectedConnection.value?.key || '';
    const prevPacketId = selectedPacket.value?.id;
    const keepPacketDetail = packetDetailVisible.value && prevPacketId != null;
    const prevPackets = selectedConnectionPackets.value;

    cancelConnFlush();
    connByKey.value = new Map();
    connectionOrder.value = [];
    packetCount.value = 0;
    tableDirty = false;

    if (!Array.isArray(list)) {
      selectedConnection.value = null;
      selectedConnectionPackets.value = [];
      closePacketDetail();
      return;
    }
    for (const summary of list) {
      upsertConnSummary(summary);
    }
    flushTableIfDirty();

    if (!prevKey) {
      selectedConnection.value = null;
      selectedConnectionPackets.value = [];
      return;
    }
    const conn = connByKey.value.get(prevKey);
    if (!conn) {
      selectedConnection.value = null;
      selectedConnectionPackets.value = [];
      closePacketDetail();
      return;
    }
    selectedConnection.value = conn;
    selectedConnectionPackets.value = prevPackets;
    void (async () => {
      await fetchConnectionPackets(prevKey);
      if (!keepPacketDetail || selectedConnection.value?.key !== prevKey ||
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
    })();
  }

  const disableNicStream = () => {
    GoApp.SetNicPacketStreamEnabled(false).catch(() => {});
    if (unsubscribeNicConn) {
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
    cancelConnFlush();
  };

  const bindNicEvents = () => {
    if (unsubscribeNicConn) return;
    GoApp.SetNicPacketStreamEnabled(true).catch(() => {});
    unsubscribeNicConn = Events.On('nic-conn-batch', ({ data: batch }) => enqueueConnUpdates(batch));
    unsubscribeNicCleared = Events.On('nic-packets-cleared', () => {
      resetConnections();
    });
    unsubscribeNicWarn = Events.On('nic-capture-warn', ({ data: msg }) => {
      if (msg) toastWarning(String(msg));
    });
  };

  const syncRunningState = async () => {
    const st = await GoApp.GetPacketStatus();
    isRunning.value = st.running;
    packetCount.value = st.count ?? 0;
  };

  const clearDataSilent = async () => {
    cancelConnFlush();
    resetConnections();
    closePacketDetail();
    await GoApp.ClearPackets();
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
      disableNicStream();
      const result = await GoApp.StopPacketCapture();
      showNotification({ message: result, type: STATUS_TYPE.SUCCESS });
      isRunning.value = false;
    } catch (error) {
      reportOperationError('停止捕获', error);
    }
  };

  const refreshConnections = async () => {
    try {
      const [connData, st] = await Promise.all([
        GoApp.GetNicConnections(),
        GoApp.GetPacketStatus(),
      ]);
      loadConnectionsBulk(connData);
      packetCount.value = st.count ?? 0;
    } catch (e) {
      console.error('刷新失败:', e);
    }
  };

  const loadConnectionDetail = async (conn) => {
    if (!conn?.key) return;
    selectedConnectionPackets.value = [];
    await fetchConnectionPackets(conn.key, { showLoading: true });
  };

  const startNicSync = async () => {
    await refreshConnections();
    // 刷新期间页签可能已被切走，避免异步回落时重新订阅后台事件。
    if (isRunning.value && !pageSuspended && active?.value !== false) {
      bindNicEvents();
    }
  };

  /** 仅暂停事件流，不清空已抓取的连接（停止捕获后切换选项卡仍可查看） */
  const pauseNicSync = () => {
    disableNicStream();
  };

  const clearData = async () => {
    try {
      cancelConnFlush();
      resetConnections();
      await GoApp.ClearPackets();
      showNotification({ message: '已清空', type: STATUS_TYPE.SUCCESS });
    } catch (error) {
      reportOperationError('清空捕获', error);
    }
  };

  const openCaptureFilter = () => {
    captureFilterDraft.value = captureFilterText.value;
    captureFilterVisible.value = true;
  };

  const applyCaptureFilterSettings = async () => {
    const { rules, errors } = parseCaptureFilterText(captureFilterDraft.value);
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
        // 旧连接未经过新过滤器，清空以免列表仍显示无关流量
        await clearDataSilent();
      }
      captureFilterText.value = captureFilterDraft.value.trim();
      saveCaptureFilterRules(captureFilterText.value);
      captureFilterVisible.value = false;
      const tip = isRunning.value
        ? `捕获筛选已应用并清空旧数据`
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
      const tip = isRunning.value ? '捕获筛选已清除并恢复默认 BPF' : '捕获筛选已清除';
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
    await startNicSync();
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
      await startNicSync();
      startDetailPoll();
    } else {
      scheduleRelease();
      stopDetailPoll();
      pauseNicSync();
    }
  });

  watch(isRunning, async (running) => {
    if (running && active?.value !== false) {
      await startNicSync();
    } else if (!running) {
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
    await startNicSync();
    startDetailPoll();
  });

  onDeactivated(() => {
    pageSuspended = true;
    scheduleRelease();
    stopDetailPoll();
    pauseNicSync();
  });

  onUnmounted(() => {
    clearTimeout(releaseTimer);
    stopDetailPoll();
    if (detailRefreshTimer) {
      clearTimeout(detailRefreshTimer);
      detailRefreshTimer = null;
    }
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
