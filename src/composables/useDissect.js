import { ref, shallowRef, computed, onUnmounted } from 'vue';
import * as GoApp from '@/desktop/api';
import { Events } from '@/desktop/runtime';
import { toastError, toastSuccess, toastWarning, reportOperationError } from '@/utils/notification';
import { dissectorPresentation, findDissectorForConnection } from '@/utils/dissectorPresentation';
import { createDissectEventGate } from '@/utils/dissectEventGate';
import { buildTimelineRows, mergeFrames } from '@/utils/dissectTimeline';

/** 攒批合入界面的间隔，避免每帧都重排整个列表 */
const FRAME_FLUSH_MS = 30;

function emptyDraft() {
  return {
    id: '',
    name: '',
    enabled: true,
    http: { url: 'http://127.0.0.1:27050/dissect', headers: {} },
    timeoutMs: 10000,
    historyOrder: 'time',
    match: {
      bindings: ['tcp-stream'],
      priority: 0,
      protocol: ['TCP'],
      dstPort: [],
      process: [],
      method: [],
      host: [],
      hostSuffix: [],
      pathPrefix: [],
      pathContains: [],
      pathRegex: '',
      urlContains: [],
      contentType: [],
    },
  };
}

export function useDissect() {
  const dissectors = ref([]);
  const selectedDissectorId = ref('');
  const sessionId = ref('');
  const sessionConnKey = ref('');
  const sessionStatus = ref(''); // opened|needMore|frame|error|closed
  const needMoreHint = ref('');
  /** 各方向最近一次半包进度 { out: { have, want }, in: … } */
  const needMoreByDirection = ref({});
  /** @type {import('vue').ShallowRef<any[]>} */
  const frames = shallowRef([]);
  const timelinePackets = ref([]);
  const selectedFrameIndex = ref(-1);
  const configVisible = ref(false);
  const draft = ref(emptyDraft());
  const editingId = ref('');
  const busy = ref(false);

  let unsub = null;
  const gate = createDissectEventGate();
  let incomingFrames = [];
  let flushTimer = null;
  let starting = false;

  const enabledDissectors = computed(() =>
    (dissectors.value || []).filter((d) => d.enabled),
  );

  const selectedFrame = computed(() => {
    const i = selectedFrameIndex.value;
    if (i < 0 || i >= frames.value.length) return null;
    return frames.value[i];
  });

  const timelineRows = computed(() => buildTimelineRows({
    frames: frames.value,
    packets: timelinePackets.value,
    active: sessionActive.value,
    needMore: needMoreByDirection.value,
  }));

  const sessionActive = computed(
    () => !!sessionId.value && sessionStatus.value !== 'closed' && sessionStatus.value !== 'error',
  );

  async function loadDissectors() {
    try {
      const raw = await GoApp.ListDissectors();
      dissectors.value = JSON.parse(raw || '[]');
      if (!selectedDissectorId.value && enabledDissectors.value.length) {
        selectedDissectorId.value = enabledDissectors.value[0].id;
      }
    } catch (e) {
      reportOperationError('加载解析器', e);
    }
  }

  /** 选中连接后，按解析器配置的端口自动选择；没有匹配时保留当前选择 */
  function selectDissectorFor(conn) {
    const match = findDissectorForConnection(enabledDissectors.value, conn);
    if (match) selectedDissectorId.value = match.id;
  }

  function flushFrames() {
    clearTimeout(flushTimer);
    flushTimer = null;
    if (!incomingFrames.length) return;
    const batch = incomingFrames;
    incomingFrames = [];
    const keepId = selectedFrame.value?.frameId || '';
    frames.value = mergeFrames(frames.value, batch);
    if (keepId) {
      // 有选中帧时始终钉住，不因新解析结果跳走；排序后按 frameId 回定位
      selectedFrameIndex.value = frames.value.findIndex((f) => f.frameId === keepId);
    } else if (!starting) {
      selectedFrameIndex.value = frames.value.length - 1;
    }
  }

  function resetFrames() {
    clearTimeout(flushTimer);
    flushTimer = null;
    incomingFrames = [];
    frames.value = [];
    selectedFrameIndex.value = -1;
    needMoreByDirection.value = {};
  }

  function bindEvents() {
    if (unsub) return;
    unsub = Events.On('dissect:result', ({ data: ev }) => {
      if (!gate.accept(ev)) return;
      if (ev.status === 'opened') {
        if (sessionId.value || starting) sessionStatus.value = 'opened';
        return;
      }
      if (ev.status === 'closed') {
        flushFrames();
        sessionStatus.value = 'closed';
        sessionId.value = '';
        // 不在此清 needMoreHint：离线完成后可能保留静态提示；用户停止由 stopSession 清理
        return;
      }
      if (ev.status === 'needMore') {
        // 缓冲已空时的 0/5 是空转重试，已有帧时不要盖住「实时」状态
        const have = Number(ev.have) || 0;
        const want = Number(ev.want) || 0;
        if (have > 0) {
          const direction = ev.direction === 'in' ? 'in' : 'out';
          needMoreByDirection.value = { ...needMoreByDirection.value, [direction]: { have, want } };
        }
        // 已停止的会话只补收帧与半包进度，不再改动状态
        if (!sessionId.value && !starting) return;
        if (have <= 0 && (frames.value.length > 0 || incomingFrames.length > 0)) {
          return;
        }
        sessionStatus.value = 'needMore';
        if (ev.summary) {
          needMoreHint.value = ev.summary;
        } else if (want > 0) {
          needMoreHint.value = `等待更多数据 ${have}/${want}`;
        } else {
          needMoreHint.value = '等待解析器返回…';
        }
        return;
      }
      if (ev.status === 'error') {
        // 已停止后迟到的错误、解析器进程退出：不弹窗刷屏
        if (!sessionId.value || sessionStatus.value === 'closed') {
          return;
        }
        const errText = String(ev.error || '');
        if (
          /connection refused|connectex|actively refused|No connection could be made|broken pipe|EOF/i.test(
            errText,
          )
        ) {
          sessionStatus.value = 'error';
          needMoreHint.value = '解析器未连接（请先启动外部解析器）';
          return;
        }
        sessionStatus.value = 'error';
        needMoreHint.value = '';
        toastError(ev.error || '解析失败');
        return;
      }
      if (ev.status === 'frame') {
        // 会话停止后仍会收到排队中的帧：照常收下，只是不再恢复会话状态
        if (sessionId.value || starting) sessionStatus.value = 'frame';
        needMoreHint.value = '';
        incomingFrames.push({
          frameIndex: ev.frameIndex || frames.value.length + incomingFrames.length + 1,
          frameId: ev.frameId || `${ev.direction || 'out'}-${ev.wireStart || 0}-${ev.wireEnd || 0}`,
          timestamp: ev.timestamp || '',
          captureIndex: ev.captureIndex || 0,
          captureSeq: Number(ev.captureSeq) || 0,
          wireStart: Number(ev.wireStart) || 0,
          wireEnd: Number(ev.wireEnd) || 0,
          startCaptureId: ev.startCaptureId || '',
          endCaptureId: ev.endCaptureId || '',
          captureIds: Array.isArray(ev.captureIds) ? ev.captureIds : [],
          parseStatus: ev.parseStatus || 'parsed',
          decryptStatus: ev.decryptStatus || 'unknown',
          encryptType: Number(ev.encryptType) || 0,
          bodyDecryptStatus: ev.bodyDecryptStatus || '',
          dissectorId: ev.dissectorId || '',
          title: ev.title || '',
          summary: ev.summary || '',
          plainHex: ev.plainHex || '',
          plainText: ev.plainText || '',
          wireHex: ev.wireHex || '',
          tree: Array.isArray(ev.tree) ? ev.tree : [],
          head: Array.isArray(ev.head) ? ev.head : [],
          body: ev.body || '',
          protoStack: Array.isArray(ev.protoStack) ? ev.protoStack : [],
          expert: Array.isArray(ev.expert) ? ev.expert : [],
          ...dissectorPresentation(ev),
          label: ev.label || '',
          cmd: ev.cmd || '',
          packSeq: ev.packSeq || 0,
        });
        flushTimer ??= setTimeout(flushFrames, FRAME_FLUSH_MS);
      }
    });
  }

  function setTimelinePackets(packets) {
    timelinePackets.value = Array.isArray(packets) ? packets : [];
  }

  /**
   * @param {string} connKey
   * @param {{ live?: boolean }} [opts] live=true 保持会话吃新包；否则喂完历史即停（保留 frames）
   */
  async function startSession(connKey, opts = {}) {
    const live = !!opts.live;
    if (!connKey) {
      toastWarning('请先选择连接');
      return false;
    }
    if (!selectedDissectorId.value) {
      toastWarning('请选择解析器');
      return false;
    }
    busy.value = true;
    starting = true;
    try {
      bindEvents();
      if (sessionId.value) {
        await GoApp.StopDissectSession(sessionId.value).catch(() => {});
      }
      // 先清空 sessionId，避免启动阶段新会话事件被旧 id 过滤掉
      sessionId.value = '';
      gate.begin(connKey);
      resetFrames();
      needMoreHint.value = '';
      sessionStatus.value = '';
      const raw = await GoApp.StartDissectSession(connKey, selectedDissectorId.value);
      const info = JSON.parse(raw || '{}');
      const sid = info.sessionId || '';
      gate.bind(sid);
      sessionConnKey.value = connKey;
      // 连接可能在启动期间就已关闭
      sessionId.value = gate.closed ? '' : sid;
      sessionStatus.value = gate.closed ? 'closed' : 'opened';

      if (!live) {
        // 离线/历史：无 live 喂数，结束会话；帧可能仍在排队，等 closed 到达才算收完
        if (sid) {
          await GoApp.StopDissectSession(sid).catch(() => {});
          await gate.waitClosed();
        }
        sessionId.value = '';
        sessionStatus.value = 'closed';
      }

      flushFrames();
      if (!selectedFrame.value && frames.value.length) {
        selectedFrameIndex.value = frames.value.length - 1;
      }
      if (!live) {
        if (frames.value.length) toastSuccess('解析完成');
        else toastWarning(needMoreHint.value || '无解析结果');
        return true;
      }

      toastSuccess('已开始实时解析');
      return true;
    } catch (e) {
      reportOperationError('开始解析', e);
      return false;
    } finally {
      starting = false;
      busy.value = false;
    }
  }

  async function stopSession() {
    if (!sessionId.value) return;
    busy.value = true;
    const sid = sessionId.value;
    // 先清空本地会话，忽略随后迟到的 dissect:result 错误事件
    sessionId.value = '';
    sessionStatus.value = 'closed';
    needMoreHint.value = '';
    try {
      await GoApp.StopDissectSession(sid);
    } catch (e) {
      const msg = String(e?.message || e || '');
      if (!/connection refused|connectex|actively refused/i.test(msg)) {
        reportOperationError('停止解析', e);
      }
    } finally {
      busy.value = false;
    }
  }

  function openConfig(edit) {
    if (edit) {
      editingId.value = edit.id;
      draft.value = {
        id: edit.id,
        name: edit.name,
        enabled: edit.enabled,
        http: edit.http || { url: '', headers: {} },
        timeoutMs: edit.timeoutMs || 10000,
        // 旧配置没有该字段，后端按 direction 处理
        historyOrder: edit.historyOrder || 'direction',
        match: {
          ...emptyDraft().match,
          ...(edit.match || {}),
          bindings: edit.match?.bindings?.length ? [...edit.match.bindings] : ['tcp-stream'],
        },
      };
    } else {
      editingId.value = '';
      draft.value = emptyDraft();
    }
    configVisible.value = true;
  }

  async function saveConfig() {
    const d = draft.value;
    if (!d.id?.trim() || !d.name?.trim()) {
      toastWarning('id 与 name 必填');
      return false;
    }
    /** @type {Record<string, any>} */
    const m = d.match || {};
    const payload = {
      id: d.id.trim(),
      name: d.name.trim(),
      enabled: !!d.enabled,
      transport: 'http',
      http: { url: d.http?.url || '', headers: d.http?.headers || {} },
      timeoutMs: Number(d.timeoutMs) || 10000,
      historyOrder: d.historyOrder,
      match: {
        bindings: Array.isArray(m.bindings) ? m.bindings : ['tcp-stream'],
        priority: Number(m.priority) || 0,
        protocol: m.protocol || [],
        dstPort: m.dstPort || [],
        process: m.process || [],
        method: m.method || [],
        host: m.host || [],
        hostSuffix: m.hostSuffix || [],
        pathPrefix: m.pathPrefix || [],
        pathContains: m.pathContains || [],
        pathRegex: m.pathRegex || '',
        urlContains: m.urlContains || [],
        contentType: m.contentType || [],
      },
    };
    try {
      const raw = await GoApp.SaveDissector(JSON.stringify(payload));
      dissectors.value = JSON.parse(raw || '[]');
      selectedDissectorId.value = payload.id;
      toastSuccess('解析器已保存');
      return true;
    } catch (e) {
      reportOperationError('保存解析器', e);
      return false;
    }
  }

  async function removeDissector(id) {
    try {
      const raw = await GoApp.DeleteDissector(id);
      dissectors.value = JSON.parse(raw || '[]');
      if (selectedDissectorId.value === id) {
        selectedDissectorId.value = enabledDissectors.value[0]?.id || '';
      }
      toastSuccess('已删除');
    } catch (e) {
      reportOperationError('删除解析器', e);
    }
  }

  async function pingDissector(id) {
    try {
      const raw = await GoApp.PingDissector(id);
      const pong = JSON.parse(raw || '{}');
      toastSuccess(`连通: ${pong.name || id}`);
    } catch (e) {
      reportOperationError('测试连通', e);
    }
  }

  async function setDissectorEnabled(id, enabled) {
    const d = (dissectors.value || []).find((x) => x.id === id);
    if (!d) return false;
    try {
      const payload = { ...d, enabled: !!enabled };
      const raw = await GoApp.SaveDissector(JSON.stringify(payload));
      dissectors.value = JSON.parse(raw || '[]');
      if (editingId.value === id) draft.value.enabled = !!enabled;
      return true;
    } catch (e) {
      reportOperationError('更新启用状态', e);
      return false;
    }
  }

  async function openDir() {
    try {
      const dir = await GoApp.GetDissectorsDir();
      if (dir) await GoApp.OpenDir(dir);
    } catch (e) {
      reportOperationError('打开目录', e);
    }
  }

  onUnmounted(() => {
    clearTimeout(flushTimer);
    if (typeof unsub === 'function') unsub();
    unsub = null;
    if (sessionId.value) {
      GoApp.StopDissectSession(sessionId.value).catch(() => {});
    }
  });

  return {
    dissectors,
    enabledDissectors,
    selectedDissectorId,
    sessionId,
    sessionConnKey,
    sessionStatus,
    sessionActive,
    needMoreHint,
    frames,
    timelineRows,
    selectedFrameIndex,
    selectedFrame,
    configVisible,
    draft,
    editingId,
    busy,
    loadDissectors,
    selectDissectorFor,
    setTimelinePackets,
    startSession,
    stopSession,
    openConfig,
    saveConfig,
    removeDissector,
    pingDissector,
    setDissectorEnabled,
    openDir,
  };
}
