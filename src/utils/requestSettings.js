// 每个请求自己的发送选项。
export const PROXY_MODES = [
  { value: 'none', label: '直连' },
  { value: 'system', label: '系统代理' },
  { value: 'mercury', label: 'Mercury 抓包代理' },
  { value: 'custom', label: '自定义' },
]

/**
 * @typedef {{ insecure: boolean, noRedirect: boolean, useCookieJar: boolean, bodyOnGet: boolean,
 *   proxyMode: string, proxyUrl: string, timeout: number }} RequestSettings
 * @type {Readonly<RequestSettings>}
 */
const DEFAULTS = Object.freeze({
  insecure: false,
  noRedirect: false,
  useCookieJar: false,
  bodyOnGet: false,
  proxyMode: 'none',
  proxyUrl: '',
  timeout: 60,
})

/** 补齐缺省值并丢弃未知字段 */
export function normalizeSettings(settings) {
  const out = { ...DEFAULTS }
  for (const key of Object.keys(DEFAULTS)) {
    if (typeof settings?.[key] === typeof DEFAULTS[key]) out[key] = settings[key]
  }
  if (!PROXY_MODES.some(mode => mode.value === out.proxyMode)) out.proxyMode = 'none'
  if (!Number.isInteger(out.timeout) || out.timeout < 1 || out.timeout > 3600) out.timeout = DEFAULTS.timeout
  return out
}

/** Keep only active settings supported by the current gRPC transport. */
export function normalizeGrpcSettings(saved) {
  const { proxyMode, proxyUrl, timeout } = normalizeSettings(saved)
  const messageKind = saved?.messageKind === 'hex' ? 'hex' : 'json'
  const value = (key, fallback = '') => typeof saved?.[key] === 'string' ? saved[key] : fallback
  return {
    target: value('target'), method: value('method'), metadata: value('metadata'),
    message: value('message', messageKind === 'json' ? '{}' : ''), messageKind,
    proxyMode, proxyUrl, timeout,
  }
}

/** 与默认值不同的选项数，用于页签角标 */
export function changedSettings(settings) {
  const value = normalizeSettings(settings)
  return Object.keys(DEFAULTS).filter((key) => key !== 'proxyUrl' && value[key] !== DEFAULTS[key]).length
}

/** 转成后端 Payload 字段 */
export function settingsPayload(settings) {
  const { bodyOnGet: _, ...payload } = normalizeSettings(settings)
  if (payload.proxyMode !== 'custom') payload.proxyUrl = ''
  return payload
}
