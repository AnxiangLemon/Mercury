// 抓包正文的展示处理：文本化、二进制判定、预览截断。
import { hexCopyPayload, hasVisibleText } from '@/utils/sniff';

export const BODY_PREVIEW_LIMIT = 64 * 1024;

export function prettyBody(text, contentType) {
  const t = asPlainText(text);
  if (!t) return '';
  const ct = String(contentType || '').toLowerCase();
  const looksJson = ct.includes('json') || /^\s*[[{]/.test(t);
  if (!looksJson || t.length > 1024 * 1024) return t;
  try {
    return JSON.stringify(JSON.parse(t), null, 2);
  } catch {
    return t;
  }
}

export function bodyPreview(text, expanded) {
  const t = String(text || '');
  if (expanded || t.length <= BODY_PREVIEW_LIMIT) {
    return { text: t, truncated: false };
  }
  return {
    text: `${t.slice(0, BODY_PREVIEW_LIMIT)}\n\n… 已省略 ${t.length - BODY_PREVIEW_LIMIT} 个字符（点下方“加载全部”）`,
    truncated: true,
  };
}

export const toHexFromText = (text) => {
  if (!text) return '';
  const enc = new TextEncoder().encode(text);
  return [...enc].map((b) => b.toString(16).padStart(2, '0')).join('');
};

/** 保证展示/复制始终是纯字符串，避免数组被 Vue 序列化进正文 */
export const asPlainText = (value) => {
  if (value == null) return '';
  if (typeof value === 'string') return value;
  if (Array.isArray(value)) {
    return value
      .map((item) => {
        if (item == null) return '';
        if (typeof item === 'string') return item;
        if (typeof item === 'object' && item.text != null) return String(item.text);
        return '';
      })
      .join('\n');
  }
  return String(value);
};

export const isBinaryBodyPlaceholder = (text) =>
  /^\[binary \d+ bytes/i.test(String(text || '').trim());

export const sideIsBinaryBody = (row, side) => {
  if (!row) return false;
  if (side === 'req' ? row.requestBodyBinary : row.responseBodyBinary) return true;
  const body = side === 'req' ? row.requestBody : row.responseBody;
  if (isBinaryBodyPlaceholder(body)) return true;
  const ct = String(row.contentType || '').toLowerCase();
  if (ct.includes('octet-stream') || ct.includes('protobuf') || ct.includes('grpc')) return true;
  const hex = asPlainText(side === 'req' ? row.requestBodyHex : row.responseBodyHex);
  if (hex && !hasVisibleText(body)) return true;
  return false;
};

export const formatParamsCopy = (params) =>
  (params || []).map(({ key, value }) => `${key}=${value ?? ''}`).join('\n');

/** Hex：去掉空白后整段输出，由 CSS 按容器宽度自然折行 */
export const hexFlowText = (hexSrc) => {
  const src = asPlainText(hexSrc);
  if (!src) return null;
  const truncIdx = src.indexOf('\n…');
  const note = truncIdx >= 0 ? src.slice(truncIdx + 1) : '';
  const hex = hexCopyPayload(src);
  if (!hex && !note) return null;
  return { hex, note };
};
