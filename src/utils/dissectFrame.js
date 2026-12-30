// 协议解析帧的展示文案与 Hex 处理。
export function cleanHexDigits(hex) {
  return String(hex || '').replace(/[^0-9a-fA-F]/g, '');
}

export function looksLikeHex(text) {
  const clean = cleanHexDigits(text);
  if (!clean || clean.length % 2 !== 0) return false;
  const stripped = String(text || '').replace(/\s+/g, '');
  return /^[0-9a-fA-F]+$/.test(stripped);
}

/** 空格分隔的连续 hex，由容器宽度自然换行 */
export function formatHexSpaced(hex) {
  const clean = cleanHexDigits(hex).toLowerCase();
  if (!clean) return '';
  const parts = [];
  for (let i = 0; i + 1 < clean.length; i += 2) {
    parts.push(clean.slice(i, i + 2));
  }
  return parts.join(' ');
}

export function directionLabel(f) {
  const d = String(f?.direction || '').toLowerCase();
  if (d === 'out' || d === 'send' || d === 'outbound') return '发送';
  if (d === 'in' || d === 'recv' || d === 'receive' || d === 'inbound') return '接收';
  const s = `${f?.summary || ''} ${f?.title || ''}`.toLowerCase();
  if (/\bout\b|发送/.test(s)) return '发送';
  if (/\bin\b|接收/.test(s)) return '接收';
  return '—';
}

export function isOutbound(f) {
  return directionLabel(f) === '发送';
}

export function byteLenFromHex(hex) {
  if (!hex) return 0;
  return Math.floor(String(hex).replace(/[^0-9a-fA-F]/g, '').length / 2);
}

export function formatCompactBytes(n) {
  if (!n || n < 0) return '0';
  if (n < 1024) return String(n);
  if (n < 1024 * 1024) {
    const v = n / 1024;
    return `${v >= 10 ? v.toFixed(0) : v.toFixed(1).replace(/\.0$/, '')}k`;
  }
  const v = n / (1024 * 1024);
  return `${v >= 10 ? v.toFixed(0) : v.toFixed(1).replace(/\.0$/, '')}m`;
}

export function sizeLabel(f) {
  const n = byteLenFromHex(f?.body) || byteLenFromHex(f?.plainHex) || byteLenFromHex(f?.wireHex);
  return n ? formatCompactBytes(n) : '—';
}

export function statusKind(f) {
  if (f?.parseStatus === 'unmapped' || f?.parseStatus === 'error') return 'error';
  return 'ok';
}

export function statusLabel(f) {
  return f?.parseStatus === 'error' || f?.parseStatus === 'unmapped' ? '解析异常' : '已解析';
}

export function cgiOf(f) {
  if (f?.cgi) return String(f.cgi);
  const m = String(f?.title || f?.summary || '').match(/Cgi\s*[:=]?\s*(\d+)/i);
  return m?.[1] || '';
}

/** 列表里的指令列：微信 Cgi 优先，其他协议用解析器给出的 cmd */
export function commandOf(f) {
  return cgiOf(f) || String(f?.cmd || '');
}

/** 详情 Body：解析器没给 body 时依次回退到明文文本与明文 hex */
export function bodyOf(f) {
  return String(f?.body || f?.plainText || f?.plainHex || '');
}

export function labelOf(f) {
  const s = String(f?.label || '').trim();
  return s || '—';
}

export function primaryFrame(row) {
  return row?.frames?.[0] || null;
}

export function rowStatusKind(row) {
  if (row?.parseStatus === 'parsed') return 'ok';
  if (row?.parseStatus === 'unmapped' || row?.parseStatus === 'error') return 'error';
  if (row?.parseStatus === 'merged') return 'merged';
  return 'pending';
}

export function rowStatusLabel(row) {
  if (row?.parseStatus === 'parsed') {
    const n = row.frames.length;
    return `${n} 帧 · 已解析`;
  }
  if (row?.parseStatus === 'merged') return '已合并到后续帧';
  if (row?.parseStatus === 'error') return '解析异常';
  if (row?.parseStatus === 'unmapped') return '未映射到抓包';
  const progress = row?.progress
    ? ` ${formatCompactBytes(row.progress.have)}/${formatCompactBytes(row.progress.want)}`
    : '';
  if (row?.parseStatus === 'unparsed') return progress ? `数据未收全${progress}` : '未解析';
  return `等待更多数据${progress}`;
}

export function rowDirection(row) {
  return row?.direction || primaryFrame(row)?.direction || '';
}
