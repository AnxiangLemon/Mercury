import { ref } from 'vue';
import { toastError } from '@/utils/notification';
import * as GoApp from '@/desktop/api';
import { isTruncatedBody } from '@/utils/httpBodyModel';
import { asPlainText, isBinaryBodyPlaceholder } from '@/utils/sniffBody';

/** 大正文按字节而非 JS 字符数读取，整个预览仍受 128 MiB 上限约束。 */
export async function readDetailChunk(id, part, index, offset) {
  const chunk = await GoApp.GetCapturePartChunk(id, part, index, offset, 4 * 1024 * 1024);
  if (chunk.total > 128 * 1024 * 1024) throw new Error('正文过大，请使用 HAR 导出查看');
  if (!chunk.eof && chunk.byteOffset <= offset) throw new Error('正文分块偏移未前进');
  return chunk;
}

/** 详情大正文按需分块加载与缓存。 */
export function useSniffDetailParts({ selectedId }) {
  /** 详情大正文/WS 帧懒加载缓存：`id|part|index` -> string */
  const detailParts = ref({});
  const detailPartsLoading = ref({});

  const detailPartKey = (id, part, index = 0) => `${id}|${part}|${index}`;

  function getDetailPart(part, index = 0) {
    const id = selectedId.value;
    if (!id) return '';
    const v = detailParts.value[detailPartKey(id, part, index)];
    return v == null ? '' : String(v);
  }

  function detailPartLoading(part, index = 0) {
    const id = selectedId.value;
    return Boolean(id && detailPartsLoading.value[detailPartKey(id, part, index)]);
  }

  function hasDetailPart(part, index = 0) {
    const id = selectedId.value;
    return Boolean(id && detailParts.value[detailPartKey(id, part, index)] != null);
  }

  function clearDetailPart(part, index = 0) {
    const id = selectedId.value;
    if (!id) return;
    const key = detailPartKey(id, part, index);
    delete detailPartsLoading.value[key];
    delete detailParts.value[key];
  }

  async function fetchDetailPartChunked(id, part, index, current) {
    let offset = 0;
    let out = '';
    for (;;) {
      const chunk = await readDetailChunk(id, part, index, offset);
      if (!current()) return '';
      if (typeof chunk?.data === 'string') out += chunk.data;
      const next = Number(chunk?.byteOffset) || 0;
      if (chunk?.eof || next <= offset) break;
      offset = next;
    }
    return out;
  }

  async function ensureDetailPart(part, index = 0, opts = {}) {
    const id = selectedId.value;
    if (!id) return '';
    const key = detailPartKey(id, part, index);
    if (detailParts.value[key] != null) return detailParts.value[key];
    if (detailPartsLoading.value[key]) return '';
    const task = Symbol(key);
    detailPartsLoading.value[key] = task;
    const current = () => id === selectedId.value && detailPartsLoading.value[key] === task;
    try {
      const value = await fetchDetailPartChunked(id, part, index, current);
      if (!current()) return '';
      detailParts.value = { ...detailParts.value, [key]: String(value ?? '') };
      return value;
    } catch (e) {
      if (!current()) return '';
      console.error('GetCapturePartChunk', part, e);
      // 失败不写缓存，保留重试入口。
      if (opts.notify) toastError(`加载正文失败：${e?.message || e}`);
      return '';
    } finally {
      if (current()) delete detailPartsLoading.value[key];
    }
  }

  async function fetchCaptureDetail(id) {
    if (!id) return null;
    // WebSocket 正文按稳定帧号分页，普通元数据刷新无需复制整条消息历史。
    const detail = await GoApp.GetCaptureDetail(id, false);
    if (!detail || typeof detail !== 'object') return detail;
    detail.requestBody = asPlainText(detail.requestBody);
    detail.responseBody = asPlainText(detail.responseBody);
    detail.requestRaw = asPlainText(detail.requestRaw);
    detail.responseRaw = asPlainText(detail.responseRaw);
    detail.requestBodyHex = asPlainText(detail.requestBodyHex);
    detail.responseBodyHex = asPlainText(detail.responseBodyHex);
    // 兼容未返回截断标记的旧后端/旧快照。
    if (!detail.requestBodyTruncated && isTruncatedBody(detail.requestBody)) {
      detail.requestBodyTruncated = true;
    }
    if (!detail.responseBodyTruncated && isTruncatedBody(detail.responseBody)) {
      detail.responseBodyTruncated = true;
    }
    // 兼容旧后端的提示文案；有 Hex 时去掉提示，避免 Text/Hex 都异常
    if (isBinaryBodyPlaceholder(detail.requestBody)) {
      detail.requestBody = '';
      detail.requestBodyBinary = true;
    }
    if (isBinaryBodyPlaceholder(detail.responseBody)) {
      detail.responseBody = '';
      detail.responseBodyBinary = true;
    }
    return detail;
  }

  return {
    detailParts, detailPartsLoading, detailPartKey, getDetailPart, detailPartLoading,
    hasDetailPart, clearDetailPart, ensureDetailPart, fetchCaptureDetail,
  };
}
