/**
 * 捕获筛选规则 → 网卡 BPF（类似 RawCap 语法）
 * 格式: include|exclude : remote|local|both : tcp|udp|tcpudp [ : 端口|端口范围|IP|IP范围 ]
 * 第四段可选：省略时按协议+范围匹配全部端口/IP
 */

import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

const RULE_RE =
  /^(include|exclude):(remote|local|both):(tcp|udp|tcpudp)(?::(.+))?$/i;

const DEFAULT_BPF = 'tcp or udp';

export function loadCaptureFilterRules() {
  try {
    return getPrefSection('capture')?.filterRules || ''
  } catch {
    return ''
  }
}

export function saveCaptureFilterRules(text) {
  patchPrefSection('capture', { filterRules: text || '' })
}

export function parseCaptureFilterText(text) {
  const raw = (text || '').trim();
  if (!raw) return { rules: [], errors: [] };

  const tokens = raw.split(/[\s\n\r]+/).filter(Boolean);
  const rules = [];
  const errors = [];

  tokens.forEach((token, idx) => {
    const m = token.match(RULE_RE);
    if (!m) {
      errors.push(`第 ${idx + 1} 条格式无效: ${token}`);
      return;
    }
    const [, action, scope, proto, value] = m;
    const target = value ? parseTarget(value) : { valueType: 'any' };
    if (target.error) {
      errors.push(`第 ${idx + 1} 条: ${target.error}`);
      return;
    }
    rules.push({
      action: action.toLowerCase(),
      scope: scope.toLowerCase(),
      proto: proto.toLowerCase(),
      ...target,
    });
  });

  return { rules, errors };
}

function parseTarget(value) {
  if (/^\d+-\d+$/.test(value)) {
    const [a, b] = value.split('-').map(Number);
    if (a > b) return { error: '端口范围无效' };
    return { valueType: 'port', portMin: a, portMax: b };
  }
  if (/^\d+$/.test(value)) {
    const p = Number(value);
    return { valueType: 'port', portMin: p, portMax: p };
  }
  if (/^[\da-f.:]+-[\da-f.:]+$/i.test(value) && value.includes('.')) {
    const [start, end] = value.split('-');
    if (!isValidIP(start) || !isValidIP(end)) return { error: 'IP 范围无效' };
    return { valueType: 'ip', ipStart: start, ipEnd: end };
  }
  if (isValidIP(value)) {
    return { valueType: 'ip', ipStart: value, ipEnd: value };
  }
  return { error: `无法识别目标: ${value}` };
}

function isValidIP(ip) {
  if (!ip) return false;
  if (ip.includes(':')) return /^[\da-f:]+$/i.test(ip);
  const parts = ip.split('.');
  if (parts.length !== 4) return false;
  return parts.every((p) => {
    const n = Number(p);
    return Number.isInteger(n) && n >= 0 && n <= 255;
  });
}

function ipv4ToNum(ip) {
  const p = ip.split('.').map(Number);
  return ((p[0] << 24) | (p[1] << 16) | (p[2] << 8) | p[3]) >>> 0;
}

/**
 * 将解析后的规则编译为 libpcap BPF。
 * @returns {{ bpf: string, degradedScope: boolean }}
 */
export function rulesToBpf(rules, deviceIPs = []) {
  const localIPs = [...new Set((deviceIPs || []).filter(Boolean))];
  const hasLocal = localIPs.length > 0;
  let degradedScope = false;

  if (!rules?.length) {
    return { bpf: DEFAULT_BPF, degradedScope: false };
  }

  const compile = (rule) => {
    let scope = rule.scope;
    if ((scope === 'remote' || scope === 'local') && !hasLocal) {
      scope = 'both';
      degradedScope = true;
    }
    return compileRule(rule, scope, localIPs);
  };

  const includes = rules.filter((r) => r.action === 'include');
  const excludes = rules.filter((r) => r.action === 'exclude');

  let bpf = includes.length
    ? includes.map(compile).map(paren).join(' or ')
    : DEFAULT_BPF;

  for (const ex of excludes) {
    bpf = `${paren(bpf)} and not ${paren(compile(ex))}`;
  }

  return { bpf, degradedScope };
}

/** 包一层括号。不能仅凭首尾是 () 就跳过，否则 (a) or (b) 会被误判为已成组，导致 not (a) or (b)。 */
function paren(expr) {
  const s = String(expr || '').trim();
  if (!s) return '()';
  if (isSingleParenGroup(s)) return s;
  return `(${s})`;
}

function isSingleParenGroup(s) {
  if (s.length < 2 || s[0] !== '(' || s[s.length - 1] !== ')') return false;
  let depth = 0;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (ch === '(') depth += 1;
    else if (ch === ')') {
      depth -= 1;
      if (depth === 0 && i !== s.length - 1) return false;
      if (depth < 0) return false;
    }
  }
  return depth === 0;
}

function protoExpr(proto) {
  if (proto === 'tcp') return 'tcp';
  if (proto === 'udp') return 'udp';
  return '(tcp or udp)';
}

function orJoin(parts) {
  return parts.filter(Boolean).map(paren).join(' or ');
}

function srcLocalExpr(localIPs) {
  return orJoin(localIPs.map((ip) => `src host ${ip}`));
}

function dstLocalExpr(localIPs) {
  return orJoin(localIPs.map((ip) => `dst host ${ip}`));
}

function portClause(dir, portMin, portMax) {
  const prefix = dir ? `${dir} ` : '';
  if (portMin === portMax) return `${prefix}port ${portMin}`;
  return `${prefix}portrange ${portMin}-${portMax}`;
}

function hostClause(dir, ip) {
  return dir ? `${dir} host ${ip}` : `host ${ip}`;
}

/** IPv4 区间：dir 为空时匹配 src 或 dst */
function ipv4RangeClause(dir, start, end) {
  const s = ipv4ToNum(start);
  const e = ipv4ToNum(end);
  if (s === e) return hostClause(dir, start);
  if (!dir) {
    return `((ip[12:4] >= ${s} and ip[12:4] <= ${e}) or (ip[16:4] >= ${s} and ip[16:4] <= ${e}))`;
  }
  const off = dir === 'src' ? 12 : 16;
  return `(ip[${off}:4] >= ${s} and ip[${off}:4] <= ${e})`;
}

function ipClause(dir, ipStart, ipEnd) {
  if (ipStart.includes(':') || ipEnd.includes(':')) {
    // IPv6：仅支持单地址
    return hostClause(dir, ipStart);
  }
  return ipv4RangeClause(dir, ipStart, ipEnd);
}

function compileRule(rule, scope, localIPs) {
  const proto = protoExpr(rule.proto);
  const srcLocal = hasParts(localIPs) ? srcLocalExpr(localIPs) : '';
  const dstLocal = hasParts(localIPs) ? dstLocalExpr(localIPs) : '';

  if (rule.valueType === 'any') {
    if (scope === 'both') return proto;
    if (scope === 'local') {
      return `${proto} and ${paren(orJoin([srcLocal, dstLocal].filter(Boolean)))}`;
    }
    // remote: 排除两端皆本机
    return `${proto} and not ${paren(`${paren(srcLocal)} and ${paren(dstLocal)}`)}`;
  }

  if (rule.valueType === 'port') {
    const { portMin, portMax } = rule;
    if (scope === 'both') {
      return `${proto} and ${portClause('', portMin, portMax)}`;
    }
    if (scope === 'remote') {
      const srcSide = `${portClause('src', portMin, portMax)} and not ${paren(srcLocal)}`;
      const dstSide = `${portClause('dst', portMin, portMax)} and not ${paren(dstLocal)}`;
      return `${proto} and ${paren(`${paren(srcSide)} or ${paren(dstSide)}`)}`;
    }
    const srcSide = `${portClause('src', portMin, portMax)} and ${paren(srcLocal)}`;
    const dstSide = `${portClause('dst', portMin, portMax)} and ${paren(dstLocal)}`;
    return `${proto} and ${paren(`${paren(srcSide)} or ${paren(dstSide)}`)}`;
  }

  // IP / IP 段
  const { ipStart, ipEnd } = rule;
  if (scope === 'both') {
    return `${proto} and ${ipClause('', ipStart, ipEnd)}`;
  }
  if (scope === 'remote') {
    const srcSide = `${ipClause('src', ipStart, ipEnd)} and not ${paren(srcLocal)}`;
    const dstSide = `${ipClause('dst', ipStart, ipEnd)} and not ${paren(dstLocal)}`;
    return `${proto} and ${paren(`${paren(srcSide)} or ${paren(dstSide)}`)}`;
  }
  const srcSide = `${ipClause('src', ipStart, ipEnd)} and ${paren(srcLocal)}`;
  const dstSide = `${ipClause('dst', ipStart, ipEnd)} and ${paren(dstLocal)}`;
  return `${proto} and ${paren(`${paren(srcSide)} or ${paren(dstSide)}`)}`;
}

function hasParts(arr) {
  return Array.isArray(arr) && arr.length > 0;
}

export { DEFAULT_BPF };
