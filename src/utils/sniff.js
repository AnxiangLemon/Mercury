/** @typedef {'all'|'HTTP'|'HTTPS'|'WebSocket'|'SSE'|'HTTP1'|'HTTP2'|'JSON'|'XML'|'文本'|'HTML'|'JS'|'图片'|'媒体'|'二进制'|'1xx'|'2xx'|'3xx'|'4xx'|'5xx'} SniffFilter */

/** 二级栏常用筛选 */
export const HTTP_FILTER_PRIMARY = [
  { key: 'all', label: '全部' },
  { key: 'HTTP', label: 'HTTP' },
  { key: 'HTTPS', label: 'HTTPS' },
  { key: 'WebSocket', label: 'WS' },
];

/** 「更多」下拉中的筛选 */
export const HTTP_FILTER_MORE = [
  { key: 'JSON', label: 'JSON' },
  { key: 'SSE', label: 'SSE' },
  { key: 'HTTP1', label: 'HTTP1' },
  { key: 'HTTP2', label: 'HTTP2' },
  { key: 'XML', label: 'XML' },
  { key: '文本', label: '文本' },
  { key: 'HTML', label: 'HTML' },
  { key: 'JS', label: 'JS' },
  { key: '图片', label: '图片' },
  { key: '媒体', label: '媒体' },
  { key: '二进制', label: '二进制' },
  { key: 'error', label: '错误' },
  { key: '1xx', label: '1xx' },
  { key: '2xx', label: '2xx' },
  { key: '3xx', label: '3xx' },
  { key: '4xx', label: '4xx' },
  { key: '5xx', label: '5xx' },
];

export function formatBytes(n) {
  if (!n || n <= 0) return '0 B';
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) {
    const v = n / 1024;
    return `${v >= 10 ? v.toFixed(0) : v.toFixed(1).replace(/\.0$/, '')} KB`;
  }
  const v = n / (1024 * 1024);
  return `${v >= 10 ? v.toFixed(0) : v.toFixed(1).replace(/\.0$/, '')} MB`;
}

export function formatDuration(ms) {
  if (ms == null || ms < 0) return '-';
  if (ms < 1000) return `${ms}ms`;
  return `${(ms / 1000).toFixed(3)}s`;
}

/** 列表时间列 HH:mm:ss */
export function formatClock(ts) {
  if (!ts) return '-';
  const d = ts instanceof Date ? ts : new Date(ts);
  if (Number.isNaN(d.getTime())) return '-';
  const pad = (n) => String(n).padStart(2, '0');
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

/** WebSocket 帧序号（后端 index，缺失时用列表下标） */
export function wsFrameId(fr, fallbackIndex = 0) {
  if (fr != null && Number.isFinite(Number(fr.index))) return Number(fr.index);
  return fallbackIndex;
}

/** WebSocket 收发时间 HH:mm:ss.SSS */
export function formatWsTime(ts) {
  if (!ts) return '-';
  const d = ts instanceof Date ? ts : new Date(ts);
  if (Number.isNaN(d.getTime())) return '-';
  const pad = (n, w = 2) => String(n).padStart(w, '0');
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
}

/** WebSocket 列表预览（不用于 title，避免二进制悬浮乱码） */
export function wsFramePreview(fr) {
  if (!fr) return '';
  if (fr.binary || fr.type === 2) return '二进制消息';
  const text = String(fr.text || '').replace(/\s+/g, ' ').trim();
  if (!text) return '';
  return text.length > 80 ? `${text.slice(0, 80)}…` : text;
}

export function statusDotType(row) {
  if (row.error) return 'danger';
  const c = row.statusCode;
  if (!c) return 'info';
  if (c >= 200 && c < 300) return 'success';
  if (c >= 300 && c < 400) return 'warning';
  if (c >= 400) return 'danger';
  return 'info';
}

/** 兼容历史数据中的协议名 */
export function sessionProtocol(row) {
  const p = row?.protocol;
  if (p === 'MMTLS') return 'HTTP';
  return p || 'HTTP';
}

/** @returns {{ type: string, label: string, title: string }} */
export function resourceIconMeta(row) {
  const cat = row.contentCategory || '';
  const proto = sessionProtocol(row);
  if (proto === 'WebSocket') return { type: 'ws', label: 'WS', title: 'WebSocket' };
  if (row.protocol === 'SSE') return { type: 'sse', label: 'SSE', title: 'SSE' };
  if (row.method === 'CONNECT' || row.tunneled) return { type: 'tls', label: 'TLS', title: 'HTTPS 隧道' };
  if (cat === 'JSON') return { type: 'json', label: '{}', title: 'JSON' };
  if (cat === 'HTML') return { type: 'html', label: '<>', title: 'HTML' };
  if (cat === 'JS') return { type: 'js', label: 'JS', title: 'JavaScript' };
  if (cat === '图片') return { type: 'img', label: 'IMG', title: '图片' };
  if (cat === '媒体') return { type: 'media', label: 'AV', title: '媒体' };
  if (cat === 'XML') return { type: 'xml', label: 'XML', title: 'XML' };
  if (cat === '文本') return { type: 'text', label: 'TXT', title: '文本' };
  if (cat === '二进制') return { type: 'bin', label: 'BIN', title: '二进制' };
  if (proto === 'HTTPS') return { type: 'https', label: 'https', title: 'HTTPS' };
  return { type: 'http', label: 'http', title: 'HTTP' };
}

/**
 * @param {Record<string, any>} row
 * @param {string} filter
 * @param {string} search
 */
export function matchSession(row, filter, search) {
  if (filter && filter !== 'all') {
    if (['HTTP', 'HTTPS', 'WebSocket', 'SSE'].includes(filter)) {
      if (sessionProtocol(row) !== filter) return false;
    } else if (filter === 'HTTP1' || filter === 'HTTP2') {
      if (row.httpVersion !== filter) return false;
    } else if (['JSON', 'XML', '文本', 'HTML', 'JS', '图片', '媒体', '二进制'].includes(filter)) {
      if (row.contentCategory !== filter) return false;
    } else if (filter === 'error') {
      if (!row.error && !(Number(row.statusCode) >= 400)) return false;
    } else if (/^\dxx$/.test(filter)) {
      if (row.statusClass !== filter) return false;
    }
  }

  const q = String(search || '').trim().toLowerCase();
  if (!q) return true;

  const st = String(row.dissectStatus || '');
  const dissectTagText = [
    row.dissectLabel,
    row.dissectCmd,
    row.dissectSummary,
    row.dissectorId,
    st === 'pending' ? '解析中' : '',
    st === 'error' ? '失败 解析失败' : '',
    st === 'parsed' ? '已解析' : '',
  ]
    .filter(Boolean)
    .join(' ')
    .toLowerCase();

  const haystack = [
    row.url,
    row.host,
    row.path,
    row.method,
    row.statusCode,
    row.statusClass,
    row.appName,
    row.clientAddr,
    dissectTagText,
  ]
    .filter(Boolean)
    .join(' ')
    .toLowerCase();

  // 支持 status:4xx / method:post / host:example.com / app:chrome 语法。
  for (const token of q.split(/\s+/).filter(Boolean)) {
    const idx = token.indexOf(':');
    if (idx > 0) {
      const key = token.slice(0, idx);
      const value = token.slice(idx + 1);
      if (!value) continue;
      if (key === 'status') {
        if (String(row.statusCode || '').toLowerCase() !== value &&
            String(row.statusClass || '').toLowerCase() !== value) return false;
        continue;
      }
      if (key === 'method') {
        if (String(row.method || '').toLowerCase() !== value) return false;
        continue;
      }
      if (key === 'host') {
        if (!String(row.host || '').toLowerCase().includes(value)) return false;
        continue;
      }
      if (key === 'app') {
        if (!String(row.appName || '').toLowerCase().includes(value)) return false;
        continue;
      }
    }
    if (!haystack.includes(token)) return false;
  }
  return true;
}

/** 去掉 Hex 末尾截断说明行，得到可复制的连续十六进制 */
export function hexCopyPayload(hex) {
  if (!hex) return '';
  const i = hex.indexOf('\n…');
  return (i >= 0 ? hex.slice(0, i) : hex).replace(/\s/g, '');
}

/** 将连续 hex 还原为 Text 预览（控制字符显示为 `.`，高字节按 latin1） */
export function hexToLatin1Preview(hex) {
  const raw = hexCopyPayload(hex);
  if (!raw) return '';
  let out = '';
  for (let i = 0; i + 1 < raw.length; i += 2) {
    const b = parseInt(raw.slice(i, i + 2), 16);
    if (Number.isNaN(b)) continue;
    if (b === 9 || b === 10 || b === 13 || (b >= 32 && b < 127) || b >= 128) {
      out += String.fromCharCode(b);
    } else {
      out += '.';
    }
  }
  return out;
}

/** SSE 只剥去冒号后的第一个空格。空 data 也是可派发事件。 */
export function parseSseBlock(raw) {
  let event = '';
  let id = '';
  const data = [];
  for (const line of raw.split('\n')) {
    if (line.startsWith('event:')) event = line.slice(6).trim();
    else if (line.startsWith('id:')) id = line.slice(3).trim();
    else if (line === 'data') data.push('');
    else if (line.startsWith('data:')) data.push(line.slice(line[5] === ' ' ? 6 : 5));
  }
  return event || id || data.length
    ? { event, id, data: data.join('\n'), hasData: Boolean(data.length) }
    : null;
}

export function parseSseEvents(text) {
  return String(text || '').replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n')
    .split('\n\n').flatMap((raw, index) => {
      const block = parseSseBlock(raw);
      return block ? [{ index, ...block, raw }] : [];
    });
}

/** 从 HTTP 原始报文中取出 body（与「原始」页乱码同源） */
export function extractHttpBody(httpRaw) {
  if (!httpRaw) return '';
  const s = String(httpRaw);
  const crlf = s.indexOf('\r\n\r\n');
  if (crlf >= 0) return s.slice(crlf + 4);
  const lf = s.indexOf('\n\n');
  if (lf >= 0) return s.slice(lf + 2);
  return '';
}

/** 是否包含足够可显示字符（避免全是控制符时 Text 看起来像空白） */
export function hasVisibleText(text) {
  if (!text) return false;
  const s = String(text);
  let visible = 0;
  const n = Math.min(s.length, 4096);
  for (let i = 0; i < n; i += 1) {
    const c = s.charCodeAt(i);
    if (c === 9 || c === 10 || c === 13 || (c >= 32 && c !== 127)) visible += 1;
  }
  return visible / n > 0.15;
}

/** Hex 展示：连续 hex 按固定列宽换行（仅显示，不含行号） */
export function wrapHexForDisplay(hex, cols = 64) {
  const raw = hexCopyPayload(hex);
  if (!raw) return '';
  const lines = [];
  for (let i = 0; i < raw.length; i += cols) {
    lines.push(raw.slice(i, i + cols));
  }
  const trunc = hex.includes('\n…') ? hex.slice(hex.indexOf('\n…')) : '';
  return lines.join('\n') + trunc;
}

export function parseQueryParams(path) {
  if (!path || !path.includes('?')) return [];
  const qs = path.split('?')[1];
  const params = new URLSearchParams(qs);
  return [...params.entries()].map(([key, value]) => ({ key, value }));
}

/** 解析请求体里的参数：form-urlencoded 或 JSON 顶层字段。 */
export function parseBodyParams(text, contentType) {
  const body = String(text || '').trim();
  if (!body) return [];
  const ct = String(contentType || '').toLowerCase();
  if (ct.includes('application/x-www-form-urlencoded')) {
    try {
      return [...new URLSearchParams(body).entries()].map(([key, value]) => ({ key, value }));
    } catch {
      return [];
    }
  }
  if (ct.includes('json') || /^[[{]/.test(body)) {
    try {
      const value = JSON.parse(body);
      if (!value || typeof value !== 'object' || Array.isArray(value)) return [];
      return Object.entries(value).map(([key, v]) => ({
        key,
        value: v != null && typeof v === 'object' ? JSON.stringify(v) : String(v ?? ''),
      }));
    } catch {
      return [];
    }
  }
  return [];
}
