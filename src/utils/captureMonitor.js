import { formatBytes } from './sniff.js'

const measured = n => Number.isSafeInteger(n) && n >= 0
const count = n => measured(n) ? String(n) : '未知'
const size = n => !measured(n) ? '未知' : n >= 1024 ** 3
  ? (n / 1024 ** 3).toFixed(1) + ' GB' : formatBytes(n)

// An old or unavailable backend should never look like an idle listener.
// Only numeric counters and explicit booleans can enter the view or baseline.
export function monitorSample(raw) {
  if (typeof raw?.running !== 'boolean' || !measured(raw.epoch) || !measured(raw.sampleMs)) return null
  const sample = { running: raw.running, epoch: raw.epoch, sampleMs: raw.sampleMs }
  for (const key of ['requestCount', 'activeConnections', 'activeRequests', 'uploadBytes', 'downloadBytes',
    'rejectedCount', 'wsQueueDropped', 'wsQueueBytes', 'wsQueueLimit', 'bodyBufferBytes', 'bodyBufferLimit',
    'historyCount', 'historyLimit', 'sessionLimit', 'storeBytes', 'storeLimit', 'databaseBytes', 'diskAvailable']) {
    sample[key] = measured(raw[key]) ? raw[key] : null
  }
  for (const key of ['draining', 'storeFull', 'persistBodies', 'historyWritable', 'historyError']) {
    sample[key] = typeof raw[key] === 'boolean' ? raw[key] : null
  }
  return sample
}

export function monitorView(s, previous) {
  if (!s) return { unavailable: true }
  const elapsed = s.running && previous?.running && previous.epoch === s.epoch
    ? s.sampleMs - previous.sampleMs : 0
  function rate(key, bytes = false) {
    if (!s.running) return '—'
    if (!measured(s[key])) return '未知'
    if (elapsed <= 0 || !measured(previous[key]) || s[key] < previous[key]) return '采样中'
    const value = (s[key] - previous[key]) * 1000 / elapsed
    if (bytes) return value > 0 && value < 1 ? '<1 B/s' : size(Math.round(value)) + '/s'
    return (value > 0 && value < 0.01 ? '<0.01' : Number(value.toFixed(2))) + ' 条/s'
  }
  function gauge(key, label, limit, format = size) {
    const value = s[key]
    return { key, label, value, limit, valid: measured(value) && measured(limit) && limit > 0,
      text: format(value) + ' / ' + format(limit) }
  }
  const warnings = []
  if (s.historyWritable === false) {
    warnings.push('无法写入历史，本次抓包仅保留在内存，退出前请导出。')
  } else if (s.historyError) {
    warnings.push(s.historyWritable
      ? '历史正文清理未完成，请检查历史记录并重试清理。'
      : '历史恢复或清理失败，无法确认写入状态，退出前请导出。')
  }
  if (s.storeFull) warnings.push('历史额度已满，请先导出需要保留的会话，再清理历史。')
  if (s.diskAvailable === 0) warnings.push('数据盘没有可用空间，可能无法保存新会话。')
  if (s.rejectedCount > 0) warnings.push('有会话未能记录，请检查历史额度、保留策略和写入状态。')
  if (s.wsQueueDropped > 0) warnings.push('部分 WebSocket 消息未进入保存队列，转发不受此限制。')
  const retention = !measured(s.historyLimit) ? '保留条数未知' : s.historyLimit
    ? '自动保留最近 ' + s.historyLimit + ' 条，超出后清理旧记录' : '未开启自动清理'
  let bodies = '正文落盘状态未知'
  if (s.historyWritable === false) bodies = '仅保留在内存'
  else if (s.persistBodies === false) bodies = '正文不落盘'
  else if (s.historyWritable && s.persistBodies) bodies = '正文落盘'
  return {
    running: s.running,
    status: s.running ? '正在抓包' : s.draining ? '正在保存记录' : '监听已停止',
    rates: [
      ['客户端上行', rate('uploadBytes', true)], ['客户端下行', rate('downloadBytes', true)],
      ['新增记录', rate('requestCount')],
    ],
    counters: [
      ['客户端连接', count(s.activeConnections)], ['活跃 HTTP / WS', count(s.activeRequests)],
      [s.running || s.draining ? '本次记录' : '上次记录', count(s.requestCount)],
      ['未记录会话', count(s.rejectedCount)], ['WS 队列丢弃', count(s.wsQueueDropped)],
    ],
    pressure: [
      gauge('bodyBufferBytes', '正文暂存预留', s.bodyBufferLimit),
      gauge('wsQueueBytes', 'WS 写入队列', s.wsQueueLimit),
    ],
    storage: [
      gauge('historyCount', '历史条数', s.sessionLimit, count),
      gauge('storeBytes', '历史额度', s.storeLimit),
    ],
    retention: retention + ' · ' + bodies,
    database: size(s.databaseBytes),
    available: size(s.diskAvailable),
    warnings,
  }
}
