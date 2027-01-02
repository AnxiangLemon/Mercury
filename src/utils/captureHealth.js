import { formatBytes } from './sniff.js'

// Older backends expose URLs and proxy strings on GetCaptureStatus. Keep only
// the values this view needs and never render arbitrary IPC error text.
export async function readCaptureHealth(api, port) {
  try {
    const snapshot = await api.GetCaptureHealth(port)
    if (typeof snapshot?.running === 'boolean') return snapshot
  } catch { /* try the legacy read-only status below */ }
  try {
    const s = await api.GetCaptureStatus()
    if (typeof s?.running === 'boolean') {
      return {
        partial: true, running: s.running, draining: s.draining,
        port: s.running ? s.port : port, requestCount: s.requestCount,
        systemProxyState: s.systemProxyState, winHttpSyncLimited: s.winHttpSyncLimited,
        transparentMode: s.transparentMode, mitmEnabled: s.mitmEnabled,
        storeFull: s.storeFull, storeBytes: s.storeBytes, storeLimit: s.storeLimit,
      }
    }
  } catch { /* a refresh can retry both commands */ }
  return { unavailable: true }
}

export const healthLabels = { ok: '正常', error: '异常', off: '未启用', unknown: '未知' }

const measured = (n) => Number.isSafeInteger(n) && n >= 0
const ok = (detail) => ({ state: 'ok', detail })
const error = (detail) => ({ state: 'error', detail })
const off = (detail) => ({ state: 'off', detail })
const unknown = (detail = '暂时无法读取，请刷新重试') => ({ state: 'unknown', detail })

function listener(s) {
  if (!measured(s.port) || !s.port || s.port > 65535) return unknown('未读取到有效的监听端口')
  if (s.running) return ok(`正在监听端口 ${s.port}`)
  if (s.listenerDetected) return error(`端口 ${s.port} 已有本机监听，请核对地址或更换端口`)
  if (s.draining) return off('监听已停止，正在保存剩余记录')
  return off(`配置端口 ${s.port}，未启动监听。端口是否可用以启动结果为准`)
}

function systemProxy(s) {
  switch (s.systemProxyState) {
    case 'active':
      if (!s.running) return error('监听已停止，系统代理仍由本应用接管，请检查恢复状态')
      if (s.pacDetected) return error('已接管系统代理，但检测到系统 PAC 自动配置脚本，浏览器可能绕过本地代理')
      if (s.winHttpSyncLimited) return error('已接管系统代理，但 WinHTTP 同步受限，部分程序可能直连')
      return ok('已接管，地址和绕过列表与接管时一致。停止抓包时将尝试恢复')
    case 'recoveryPending':
      return error('系统代理恢复未完成，请在停止抓包后重试恢复')
    case 'changed':
      return error('系统代理或绕过列表已被更改，请核对系统代理设置')
    case 'inactive':
      if (s.transparentMode || s.shimRunning) return off('透明抓包无需接管系统代理')
      if (s.running && s.shimRunning === false && s.transparentMode === false) {
        return error('本地代理正在监听，但未接管系统代理，请检查代理设置')
      }
      return off('本应用未接管系统代理')
    default: return unknown('无法核实系统代理接管和恢复状态')
  }
}

function transparent(s) {
  if (s.shimRunning == null || s.windivertReady == null) return unknown()
  const overlaps = s.processOverlaps > 0 ? `有 ${s.processOverlaps} 项进程同时包含和排除，排除优先` : ''
  if (!s.shimRunning && !s.transparentMode && !s.windivertReady) return off(overlaps || '未启动透明重定向')
  if (!s.running || !s.shimRunning || !s.windivertReady) {
    return error('代理监听、透明重定向和 WinDivert 未全部就绪，请检查透明抓包状态')
  }
  if (overlaps) return error(overlaps)
  return ok('代理监听、透明重定向和 WinDivert 均已就绪')
}

function permissions(s) {
  if (s.helperConnected) return ok('权限助手已连接')
  if (s.elevated) return ok('当前进程具有管理员权限，无需权限助手')
  if (s.helperConnected == null || s.elevated == null) return unknown()
  if (s.transparentMode || s.shimRunning) return error('当前进程没有管理员权限，权限助手未连接')
  return off('未连接权限助手，普通代理抓包无需管理员权限')
}

function certificate(s, ssl) {
  if (s.certInstalled) return ok('本机已信任当前根证书')
  if (s.certExists == null || s.certInstalled == null) return unknown('当前根证书状态不可用')
  const detail = s.certExists ? '未检测到本机信任当前根证书' : '根证书文件不完整或尚未生成'
  return ssl ? error(detail + '，请检查代理设置') : off(detail)
}

function https(s, ssl) {
  if (ssl == null) return unknown()
  if (!ssl) return off('未启用 SSL 解密，HTTPS 正文不可见')
  if (s.sslBypassAll || (s.sslIncludeOnly && s.sslPatterns === 0)) {
    return error('当前主机范围不解密任何 HTTPS 请求，请检查 SSL 设置')
  }
  if (s.certInstalled === false) return error('根证书未就绪，客户端可能拒绝连接')
  if (!s.certInstalled || !measured(s.sslPatterns)) return unknown('已启用 SSL，无法确认解密条件')
  const scope = s.sslIncludeOnly ? '仅解密' : '排除'
  const bypass = s.autoBypassed > 0 ? `，已自动透传 ${s.autoBypassed} 个主机` : ''
  return ok(`${s.running ? '解密已开启' : '已配置解密'}，${scope} ${s.sslPatterns} 条主机规则${bypass}`)
}

function upstream(s) {
  if (s.upstreamEnabled == null) return unknown()
  if (!s.upstreamEnabled) return off('未使用上游代理')
  if (s.upstreamSelfLoop) return error('上游指向本机监听端口，已防止循环转发，请修改上游地址')
  if (s.upstreamBypassAll) return error('绕过列表包含 *，所有请求都会绕过上游代理')
  if (!measured(s.upstreamBypass)) return unknown()
  return ok(`已配置 ${s.upstreamBypass} 条绕过规则，本机回环地址始终直连`)
}

function rules(s) {
  if (s.rulesEnabled == null || !measured(s.enabledRuleCount)) return unknown()
  if (!s.rulesEnabled || !s.enabledRuleCount) return off('没有生效的改包规则')
  if (s.ruleConflict?.length === 2 && s.ruleConflict.every(measured)) {
    const [first, second] = s.ruleConflict
    return error(`规则 ${first} 会提前返回，规则 ${second} 的请求操作无法执行，请调整顺序或条件`)
  }
  return ok(`已启用 ${s.enabledRuleCount} 条，未发现相同条件下提前返回的规则冲突`)
}

function requests(s) {
  if (!measured(s.requestCount)) return unknown()
  if (!s.requestCount) return s.running ? unknown('本次抓包尚未记录请求') : off('当前没有新请求，历史记录和导入记录不计入')
  const date = new Date(s.lastRequestAt)
  if (!s.lastRequestAt || !Number.isFinite(date.getTime())) return unknown(`已记录 ${s.requestCount} 条，最近请求时间不可用`)
  return ok(`${s.running ? '本次' : '上次'}抓包 ${s.requestCount} 条，最近请求于 ${date.toLocaleString('zh-CN', { hour12: false })}`)
}

function quota(s) {
  const usage = measured(s.storeBytes) && measured(s.storeLimit) && s.storeLimit > 0
    ? `${formatBytes(s.storeBytes)} / ${formatBytes(s.storeLimit)}` : ''
  if (s.storeFull) return error(`已达条数或容量上限，请导出并清理历史记录${usage ? ' · ' + usage : ''}`)
  if (!usage || s.storeFull == null) return unknown()
  return ok(usage)
}

function history(s) {
  if (s.historyError) return error('历史恢复或清理失败，请在历史记录中查看错误并备份数据')
  if (s.historyError == null || !measured(s.historyCount) || !measured(s.sessionLimit)) return unknown()
  if (!measured(s.historyLimit)) return error('无法读取历史保留设置，请检查本地配置')
  const retention = s.historyLimit ? `自动保留最近 ${s.historyLimit} 条` : `未开启自动清理，最多 ${s.sessionLimit} 条`
  return ok(`当前 ${s.historyCount} 条，${retention}，${s.persistBodies ? '正文落盘' : '正文不落盘'}`)
}

export function captureHealthGroups(s, configuredSsl) {
  const ssl = s.running ? s.mitmEnabled : configuredSsl
  const group = (title, items) => ({
    title, rows: Object.entries(items).map(([label, result]) => ({ label, ...result })),
  })
  return [
    group('代理与接管', {
      '代理监听': listener(s), '系统代理': systemProxy(s),
      '透明抓包': transparent(s), '权限助手': permissions(s),
    }),
    group('HTTPS 与规则', {
      '根证书': certificate(s, ssl), 'HTTPS 解密': https(s, ssl),
      '上游与绕过': upstream(s), '改包规则': rules(s),
    }),
    group('请求与存储', {
      '最近请求': requests(s), '存储额度': quota(s), '历史记录': history(s),
    }),
  ]
}
