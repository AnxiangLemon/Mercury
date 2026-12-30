import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

const DEFAULT_CONFIG = {
  host: '127.0.0.1',
  port: 8888,
  /** null = 证书已安装时自动开启 SSL；false = 用户手动关闭 */
  enableMITM: null,
  /** HTTP 列表自动投递解析器 */
  httpAutoDissect: false,
  /** 是否把请求/响应正文写入磁盘（关闭后重启只恢复摘要/头） */
  persistBodies: true,
}

function normalizeHost(host) {
  const h = String(host || '').trim()
  return h || DEFAULT_CONFIG.host
}

export function loadSniffConfig() {
  try {
    const parsed = getPrefSection('sniff') || {}
    const port = Number(parsed.port)
    return {
      host: normalizeHost(parsed.host),
      port: port >= 1024 && port <= 65535 ? port : DEFAULT_CONFIG.port,
      enableMITM: parsed.enableMITM === false ? false : null,
      httpAutoDissect: !!parsed.httpAutoDissect,
      persistBodies: parsed.persistBodies !== false,
    }
  } catch {
    return { ...DEFAULT_CONFIG }
  }
}

export function saveSniffConfig(config) {
  patchPrefSection('sniff', {
    host: normalizeHost(config.host),
    port: config.port,
    enableMITM: config.enableMITM === false ? false : null,
    httpAutoDissect: !!config.httpAutoDissect,
    persistBodies: config.persistBodies !== false,
  })
}

/** 解析 host:port / [ipv6]:port */
export function parseListenAddr(text) {
  const s = String(text || '').trim()
  if (!s) return null
  const m6 = s.match(/^\[([^\]]+)\]:(\d+)$/)
  if (m6) {
    const port = Number(m6[2])
    if (!Number.isFinite(port)) return null
    return { host: m6[1].trim(), port }
  }
  const idx = s.lastIndexOf(':')
  if (idx <= 0) return null
  const host = s.slice(0, idx).trim()
  const port = Number(s.slice(idx + 1).trim())
  if (!host || !Number.isFinite(port)) return null
  return { host, port }
}

export function formatListenAddr(host, port) {
  const h = normalizeHost(host)
  if (h.includes(':') && !h.startsWith('[')) return `[${h}]:${port}`
  return `${h}:${port}`
}

/** 证书已信任时默认开启 SSL，除非用户曾手动关闭 */
export function resolveEnableMITM(certInstalled, savedEnableMITM) {
  if (!certInstalled) return false
  if (savedEnableMITM === false) return false
  return true
}
