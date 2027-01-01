import { ref, computed, watch } from 'vue';
import { formatBytes, formatDuration, wsFrameId, hexCopyPayload, hexToLatin1Preview, extractHttpBody, hasVisibleText, parseQueryParams, parseBodyParams, sessionProtocol, wrapHexForDisplay } from '@/utils/sniff';
import { readDetailChunk } from './useSniffDetailParts';
import { useSseEvents } from './useSseEvents';
import {
  asPlainText, prettyBody, BODY_PREVIEW_LIMIT, sideIsBinaryBody, isBinaryBodyPlaceholder,
  toHexFromText, formatParamsCopy, hexFlowText, bodyPreview,
} from '@/utils/sniffBody';

/** 详情展示：请求/响应各视图、WebSocket 与 SSE 内容。 */
export function useSniffDetailView({
  selected, getDetailPart, detailPartLoading, selectedWsIndex, reqViewMode, resViewMode,
  detailPartKey, detailParts, ensureDetailPart, selectedId, sideTab, reqTab, resTab, wsViewMode,
  hasDetailPart, clearDetailPart, detailLoading, active, running,
}) {
  const isWsSession = computed(
    () => sessionProtocol(selected.value) === 'WebSocket' || selected.value?.protocol === 'WebSocket',
  );
  const isSseSession = computed(() => sessionProtocol(selected.value) === 'SSE');
  const sse = useSseEvents({
    selected, running, read: readDetailChunk,
    visible: computed(() => active.value && isSseSession.value && sideTab.value === 'sse' && !detailLoading.value),
  });
  const wsMessages = computed(() =>
    Array.isArray(selected.value?.wsMessages) ? selected.value.wsMessages : [],
  );
  const selectedWsFrame = computed(() => {
    const list = wsMessages.value;
    const i = selectedWsIndex.value;
    if (i < 0 || i >= list.length) return null;
    return list[i];
  });
  /** WsFrame.Index 是稳定的；滚动淘汰旧帧后数组下标会变，但 Index 不会。 */
  const selectedWsStableIndex = computed(() => {
    const fr = selectedWsFrame.value;
    if (!fr) return -1;
    return wsFrameId(fr, selectedWsIndex.value);
  });
  const selectedWsHex = computed(() => {
    const fr = selectedWsFrame.value;
    if (!fr) return '';
    return hexCopyPayload(asPlainText(fr.contentHex)) ||
      getDetailPart('ws-hex', selectedWsStableIndex.value);
  });
  const selectedWsText = computed(() => {
    const fr = selectedWsFrame.value;
    if (!fr) return '';
    if (fr.binary || fr.type === 2) {
      return '（二进制消息，请切换到 Hex 查看）';
    }
    const text = asPlainText(fr.text);
    if (text) return text;
    const hex = selectedWsHex.value;
    return hex ? hexToLatin1Preview(hex) : '';
  });

  const reqParams = computed(() => {
    const row = selected.value;
    if (!row) return [];
    const reqContentType =
      row.headers?.['Content-Type'] || row.headers?.['content-type'] || '';
    // 完整正文已按需加载时用它解析参数，避免只分析到预览片段。
    const body = getDetailPart('req-body') || row.requestBody;
    return [
      ...parseQueryParams(row.path),
      ...parseBodyParams(body, reqContentType),
    ];
  });

  const reqBodyExpanded = ref(false);
  const resBodyExpanded = ref(false);

  const reqBodyText = computed(() => {
    if (!selected.value) return '';
    return prettyBody(resolveBodyText(selected.value, 'req'), selected.value.contentType);
  });
  const resBodyText = computed(() => {
    if (!selected.value) return '';
    return prettyBody(resolveBodyText(selected.value, 'res'), selected.value.contentType);
  });
  const reqBodyTruncated = computed(
    () => !reqBodyExpanded.value && reqBodyText.value.length > BODY_PREVIEW_LIMIT,
  );
  const resBodyTruncated = computed(
    () => !resBodyExpanded.value && resBodyText.value.length > BODY_PREVIEW_LIMIT,
  );

  const overviewRequest = computed(() => {
    if (!selected.value) return '';
    const s = selected.value;
    const clientLine = s.appName
      ? `应用: ${s.appName} · 客户端: ${s.clientAddr || '-'}`
      : `客户端: ${s.clientAddr || '-'}`;
    const lines = [
      `${s.method} ${s.url}`,
      `协议: ${s.protocol} · ${s.httpVersion || '-'}`,
      clientLine,
      `服务器: ${s.serverIP || s.host || '-'} · 耗时: ${formatDuration(s.duration)} · 大小: ${formatBytes(s.totalSize)}`,
      `请求体: ${formatBytes(s.requestSize || 0)} · 响应体: ${formatBytes(s.responseSize || 0)}`,
    ];
    if (s.protocol === 'WebSocket' && s.wsMessageCount) {
      lines.push(`WebSocket 消息: ${s.wsMessageCount} 帧`);
    }
    if (s.error) lines.push(`错误: ${s.error}`);
    return lines.join('\n');
  });

  /** 请求体短于 Content-Length 时提示（解析常会因此失败） */
  const bodyIncompleteHint = computed(() => {
    const s = selected.value;
    if (!s) return '';
    const err = String(s.error || '');
    if (err.includes('请求体不完整')) return err;
    return '';
  });

  /** chunked + 过期 Content-Length 提示：请求体完整，只是头不一致，勿误判为半包 */
  const clMismatchHint = computed(() => {
    const s = selected.value;
    if (!s) return '';
    const err = String(s.error || '');
    if (err.includes('Content-Length=') && err.includes('以 chunked 为准')) return err;
    return '';
  });

  const syncBodyViewModes = (row) => {
    if (!row) {
      reqViewMode.value = 'text';
      resViewMode.value = 'text';
      return;
    }
    reqViewMode.value = sideIsBinaryBody(row, 'req') ? 'hex' : 'text';
    resViewMode.value = sideIsBinaryBody(row, 'res') ? 'hex' : 'text';
  };

  /** 解析可展示的连续 hex（优先后端字段，与 Hex 页同一数据源） */
  const resolveBodyHex = (row, side) => {
    if (!row) return '';
    const lazyPart = side === 'req' ? 'req-hex' : 'resp-hex';
    const stored = asPlainText(
      side === 'req' ? row.requestBodyHex : row.responseBodyHex,
    ) || getDetailPart(lazyPart);
    const fromStored = hexCopyPayload(stored);
    if (fromStored) return fromStored;
    // 预览不是完整正文，不能拿预览文本冒充完整 Hex；等后端按需返回。
    if (side === 'req' ? row.requestBodyLazy : row.responseBodyLazy) return '';
    // 仅对可见文本体做 UTF-8→hex
    const text = asPlainText(side === 'req' ? row.requestBody : row.responseBody);
    if (!hasVisibleText(text) || isBinaryBodyPlaceholder(text) || sideIsBinaryBody(row, side)) {
      return '';
    }
    return toHexFromText(text);
  };

  /** Text 正文：可读文本 →「原始」body 段 → hex 预览 */
  const resolveBodyText = (row, side) => {
    if (!row) return '';
    // 用户已加载完整正文：优先使用，预览阶段回退到后端内联预览。
    const fullPart = side === 'req' ? 'req-body' : 'resp-body';
    const fullKey = detailPartKey(row.id, fullPart);
    if (detailParts.value[fullKey] != null) {
      return asPlainText(detailParts.value[fullKey]);
    }
    let text = asPlainText(side === 'req' ? row.requestBody : row.responseBody);
    if (isBinaryBodyPlaceholder(text)) text = '';

    // 正常文本体直接显示
    if (hasVisibleText(text) && !sideIsBinaryBody(row, side)) {
      return text;
    }

    // 与「原始」页同一段 body（用户可见的乱码来源）
    const fromRaw = extractHttpBody(
      asPlainText(side === 'req' ? row.requestRaw : row.responseRaw),
    );
    if (fromRaw) return fromRaw;

    const hex = resolveBodyHex(row, side);
    if (hex) {
      const preview = hexToLatin1Preview(hex);
      if (preview) return preview;
    }
    return text;
  };

  /** 请求/响应体原文（复制用，无行号） */
  const paneBodyRaw = (side, viewMode) => {
    const row = selected.value;
    if (!row) return '';
    if (viewMode === 'hex') {
      return resolveBodyHex(row, side);
    }
    return resolveBodyText(row, side);
  };

  async function loadFullBody(side) {
    if (!selected.value) return;
    await ensureDetailPart(side === 'req' ? 'req-body' : 'resp-body', 0, { notify: true });
  }

  function queueDetailParts() {
    if (!active.value || !selected.value || !selectedId.value) return;
    if (sideTab.value === 'req') {
      if (reqTab.value === 'raw') void ensureDetailPart('req-raw');
      if (
        reqTab.value === 'body' &&
        reqViewMode.value === 'hex' &&
        (selected.value?.requestBodyBinary || selected.value?.requestBodyLazy)
      ) {
        void ensureDetailPart('req-hex');
      }
    } else if (sideTab.value === 'res') {
      if (resTab.value === 'raw') void ensureDetailPart('resp-raw');
      if (
        resTab.value === 'body' &&
        resViewMode.value === 'hex' &&
        (selected.value?.responseBodyBinary || selected.value?.responseBodyLazy)
      ) {
        void ensureDetailPart('resp-hex');
      }
    } else if (sideTab.value === 'messages' && wsViewMode.value === 'hex' && selectedWsIndex.value >= 0) {
      if (selectedWsStableIndex.value >= 0) {
        void ensureDetailPart('ws-hex', selectedWsStableIndex.value);
      }
    }
  }

  const reqBodyPreview = computed(
    () => Boolean(selected.value?.requestBodyLazy) && !hasDetailPart('req-body'),
  );
  const resBodyPreview = computed(
    () => Boolean(selected.value?.responseBodyLazy) && !hasDetailPart('resp-body'),
  );
  const reqBodyLoading = computed(() => detailPartLoading('req-body'));
  const resBodyLoading = computed(() => detailPartLoading('resp-body'));

  const reqPaneRaw = computed(() => {
    if (!selected.value) return '';
    if (reqTab.value === 'overview') return overviewRequest.value;
    if (reqTab.value === 'raw') {
      return asPlainText(selected.value.requestRaw) || getDetailPart('req-raw');
    }
    if (reqTab.value === 'params') return formatParamsCopy(reqParams.value);
    if (reqTab.value === 'body') return paneBodyRaw('req', reqViewMode.value);
    return '';
  });

  const showResRawTab = computed(() => {
    const row = selected.value;
    if (!row) return false;
    const raw = asPlainText(row.responseRaw);
    if (raw.trim()) return true;
    // 大正文的 Raw 由分块接口懒加载，这里按“是否有响应”显示页签。
    return Boolean(row.statusCode || row.responseSize > 0 || Object.keys(row.responseHeaders || {}).length);
  });

  const showResBodyTab = computed(() => {
    const row = selected.value;
    if (!row) return false;
    if (row.responseBodyHex || row.responseBodyBinary) return true;
    const body = asPlainText(row.responseBody);
    if (!body || !body.trim()) return false;
    if (isBinaryBodyPlaceholder(body)) return Boolean(asPlainText(row.responseBodyHex));
    return true;
  });

  const dissectFrames = computed(() => {
    const frames = selected.value?.dissectFrames;
    return Array.isArray(frames) ? frames : [];
  });
  const hasDissectFrames = computed(() => dissectFrames.value.length > 0);
  const showDissectTab = computed(() => {
    const st = String(selected.value?.dissectStatus || '');
    return (
      hasDissectFrames.value ||
      st === 'parsed' ||
      st === 'pending' ||
      st === 'error' ||
      st === 'skipped'
    );
  });

  const resPaneRaw = computed(() => {
    if (!selected.value) return '';
    if (sideTab.value === 'messages' || resTab.value === 'messages') {
      if (wsViewMode.value === 'hex') {
        return selectedWsHex.value || selectedWsText.value;
      }
      return selectedWsText.value;
    }
    if (resTab.value === 'raw') {
      return asPlainText(selected.value.responseRaw) || getDetailPart('resp-raw');
    }
    if (resTab.value === 'body') return paneBodyRaw('res', resViewMode.value);
    return '';
  });

  const reqIsHexBody = computed(
    () => reqTab.value === 'body' && reqViewMode.value === 'hex',
  );
  const resIsHexBody = computed(
    () => resTab.value === 'body' && resViewMode.value === 'hex',
  );

  const reqHexFlow = computed(() => {
    if (!reqIsHexBody.value) return null;
    return hexFlowText(resolveBodyHex(selected.value, 'req') || selected.value?.requestBodyHex);
  });

  const resHexFlow = computed(() => {
    if (!resIsHexBody.value) return null;
    return hexFlowText(resolveBodyHex(selected.value, 'res') || selected.value?.responseBodyHex);
  });

  const reqRawLoading = computed(
    () => reqTab.value === 'raw' && detailPartLoading('req-raw'),
  );
  const resRawLoading = computed(
    () => resTab.value === 'raw' && detailPartLoading('resp-raw'),
  );
  const reqHexLoading = computed(
    () => reqIsHexBody.value && detailPartLoading('req-hex'),
  );
  const resHexLoading = computed(
    () => resIsHexBody.value && detailPartLoading('resp-hex'),
  );
  const wsHexLoading = computed(
    () =>
      sideTab.value === 'messages' &&
      wsViewMode.value === 'hex' &&
      selectedWsIndex.value >= 0 &&
      detailPartLoading('ws-hex', selectedWsStableIndex.value),
  );

  const reqPaneContent = computed(() => {
    if (reqIsHexBody.value) return '';
    // 请求体 Text：直接解析，避免 viewMode 异常时走错分支导致空白
    if (reqTab.value === 'body') {
      return bodyPreview(reqBodyText.value, reqBodyExpanded.value).text;
    }
    return asPlainText(reqPaneRaw.value);
  });

  const resPaneContent = computed(() => {
    if (resIsHexBody.value) return '';
    if (resTab.value === 'body') {
      return bodyPreview(resBodyText.value, resBodyExpanded.value).text;
    }
    return asPlainText(resPaneRaw.value);
  });

  const reqPaneCopyText = computed(() => asPlainText(reqPaneRaw.value));
  const resPaneCopyText = computed(() => asPlainText(resPaneRaw.value));

  const selectWsFrame = (index) => {
    selectedWsIndex.value = index;
    const fr = wsMessages.value[index];
    if (fr) wsViewMode.value = fr.binary ? 'hex' : 'text';
  };

  watch(isWsSession, (ws) => {
    if (!ws && sideTab.value === 'messages') {
      sideTab.value = 'req';
    }
  });

  watch([selectedId, active], () => queueDetailParts(), { flush: 'post' });
  watch(
    [reqTab, resTab, reqViewMode, resViewMode, sideTab, selectedWsIndex, selectedWsStableIndex, wsViewMode],
    queueDetailParts,
  );
  // 摘要先到、详情后到：详情带回 lazy 标记时补一次按需加载。
  watch(
    () => [selected.value?.requestBodyLazy, selected.value?.responseBodyLazy],
    () => queueDetailParts(),
    { flush: 'post' },
  );
  // SSE 事件单独增量读取。普通响应页缓存只在同一会话继续增长后失效。
  watch(
    [selectedId, () => selected.value?.responseSize],
    ([id], [previous]) => {
      if (!isSseSession.value || id !== previous || sideTab.value !== 'sse') return;
      for (const part of ['resp-body', 'resp-raw', 'resp-hex']) clearDetailPart(part);
    },
    { flush: 'post' },
  );

  watch(
    [
      showResRawTab,
      showResBodyTab,
      isWsSession,
      showDissectTab,
      detailLoading,
      () => selected.value?.id,
    ],
    () => {
      // 新会话详情还在加载时，摘要里没有 body，不能据此把“响应体”降级成“原始”。
      if (detailLoading.value) return;
      // 耗时与规则页对所有会话可见，不依赖正文或解析结果是否存在。
      if (sideTab.value === 'timing' || sideTab.value === 'rules') return;
      if (sideTab.value === 'messages' && isWsSession.value) return;
      if (sideTab.value === 'sse' && isSseSession.value) return;
      if (sideTab.value === 'dissect' && showDissectTab.value) return;
      if (sideTab.value === 'dissect' && !showDissectTab.value) {
        sideTab.value = 'req';
        return;
      }
      if (sideTab.value === 'req' || sideTab.value === 'res') {
        if (resTab.value === 'raw' && !showResRawTab.value && showResBodyTab.value) {
          resTab.value = 'body';
        } else if (resTab.value === 'body' && !showResBodyTab.value && showResRawTab.value) {
          resTab.value = 'raw';
        }
        return;
      }
      if (isWsSession.value) {
        sideTab.value = 'messages';
        return;
      }
      sideTab.value = 'req';
      if (showResRawTab.value) resTab.value = 'raw';
      else if (showResBodyTab.value) resTab.value = 'body';
      else resTab.value = 'raw';
    },
  );

  const selectedWsHexDisplay = computed(() => wrapHexForDisplay(selectedWsHex.value));

  return {
    isWsSession, isSseSession, ...sse, wsMessages, selectedWsFrame,
    selectedWsText, reqParams, reqBodyExpanded, resBodyExpanded, reqBodyTruncated,
    resBodyTruncated, overviewRequest, bodyIncompleteHint, clMismatchHint, syncBodyViewModes,
    resolveBodyText, loadFullBody, reqBodyPreview, resBodyPreview, reqBodyLoading, resBodyLoading,
    showResRawTab, showResBodyTab, dissectFrames, hasDissectFrames, showDissectTab, reqHexFlow,
    resHexFlow, reqRawLoading, resRawLoading, reqHexLoading, resHexLoading, wsHexLoading,
    reqPaneContent, resPaneContent, reqPaneCopyText, resPaneCopyText, selectWsFrame,
    selectedWsHexDisplay,
  };
}
