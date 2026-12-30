import { computed, reactive } from 'vue'
import { clientActivity, utf8Length } from '@/utils/clientActivity'
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'

const MAX_MESSAGES = 2000
const MAX_DEBUG = 200

/** @typedef {'idle' | 'connecting' | 'open' | 'closed' | 'error'} WsStatus */

const state = reactive({
  url: 'ws://127.0.0.1:18901/',
  status: /** @type {WsStatus} */ ('idle'),
  lastError: '',
  sendText: '',
  clearOnSend: false,
  clearOnReceive: false,
  jsonDecode: false,
  paused: false,
  pingIntervalSec: 1,
  pingPayload: 'PING',
  pingRunning: false,
  /** @type {{ id: number, time: string, dir: 'up' | 'down' | 'sys', text: string }[]} */
  messages: [],
  /** @type {{ id: number, time: string, text: string }[]} */
  debugLines: [],
  prefsLoaded: false,
})

let socket = null
let pingTimer = null
let msgSeq = 0
let debugSeq = 0

function nowTime() {
  const d = new Date()
  const p = (n) => String(n).padStart(2, '0')
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

function pushDebug(text) {
  state.debugLines.push({ id: ++debugSeq, time: nowTime(), text })
  if (state.debugLines.length > MAX_DEBUG) {
    state.debugLines.splice(0, state.debugLines.length - MAX_DEBUG)
  }
}

function formatIncoming(raw) {
  const text = typeof raw === 'string' ? raw : String(raw)
  if (!state.jsonDecode) return text
  try {
    return JSON.stringify(JSON.parse(text), null, 2)
  } catch {
    return text
  }
}

function pushMessage(dir, text) {
  if (dir === 'down' && state.paused) return
  if (dir === 'down' && state.clearOnReceive) {
    state.messages.length = 0
  }
  state.messages.push({
    id: ++msgSeq,
    time: nowTime(),
    dir,
    text,
  })
  if (state.messages.length > MAX_MESSAGES) {
    state.messages.splice(0, state.messages.length - MAX_MESSAGES)
  }
}

function loadPrefs() {
  if (state.prefsLoaded) return
  const p = getPrefSection('wsTester') || {}
  if (typeof p.url === 'string' && p.url.trim()) state.url = p.url
  if (typeof p.clearOnSend === 'boolean') state.clearOnSend = p.clearOnSend
  if (typeof p.clearOnReceive === 'boolean') state.clearOnReceive = p.clearOnReceive
  if (typeof p.jsonDecode === 'boolean') state.jsonDecode = p.jsonDecode
  if (typeof p.pingIntervalSec === 'number' && p.pingIntervalSec > 0) {
    state.pingIntervalSec = p.pingIntervalSec
  }
  if (typeof p.pingPayload === 'string') state.pingPayload = p.pingPayload
  state.prefsLoaded = true
  if (!state.debugLines.length) {
    pushDebug('初始化完成')
  }
}

function persistPrefs() {
  patchPrefSection('wsTester', {
    url: state.url,
    clearOnSend: state.clearOnSend,
    clearOnReceive: state.clearOnReceive,
    jsonDecode: state.jsonDecode,
    pingIntervalSec: state.pingIntervalSec,
    pingPayload: state.pingPayload,
  })
}

function stopPingTimer() {
  if (pingTimer != null) {
    clearInterval(pingTimer)
    pingTimer = null
  }
  state.pingRunning = false
}

function isOpen() {
  return socket && socket.readyState === WebSocket.OPEN
}

function connect() {
  loadPrefs()
  const url = String(state.url || '').trim()
  if (!url) {
    pushDebug('URL 为空')
    state.status = 'error'
    state.lastError = 'URL 为空'
    return
  }
  if (!/^wss?:\/\//i.test(url)) {
    pushDebug('URL 必须以 ws:// 或 wss:// 开头')
    state.status = 'error'
    state.lastError = '非法 URL'
    return
  }

  if (socket) {
    try {
      socket.onopen = null
      socket.onclose = null
      socket.onerror = null
      socket.onmessage = null
      socket.close()
    } catch {
      /* ignore */
    }
    socket = null
  }
  stopPingTimer()

  state.status = 'connecting'
  state.lastError = ''
  persistPrefs()
  pushDebug(`连接中… ${url}`)

  const started = performance.now()
  try {
    socket = new WebSocket(url)
    // Preserve the ordering of binary and text frames.
    socket.binaryType = 'arraybuffer'
  } catch (err) {
    state.status = 'error'
    clientActivity('WS', 'error', { durationMs: performance.now() - started })
    state.lastError = String(err?.message || err)
    pushDebug(`创建失败: ${state.lastError}`)
    socket = null
    return
  }

  socket.onopen = () => {
    clientActivity('WS', 'open', { durationMs: performance.now() - started })
    state.status = 'open'
    pushDebug('已连接')
    pushMessage('sys', 'connected')
  }

  socket.onclose = (ev) => {
    clientActivity('WS', 'close', { status: ev.code, durationMs: performance.now() - started })
    stopPingTimer()
    state.status = 'closed'
    const reason = ev?.reason ? ` ${ev.reason}` : ''
    pushDebug(`已断开${reason} (code=${ev?.code ?? '?'})`)
    pushMessage('sys', `disconnected code=${ev?.code ?? '?'}`)
    socket = null
  }

  socket.onerror = () => {
    clientActivity('WS', 'error', { durationMs: performance.now() - started })
    state.status = 'error'
    state.lastError = 'WebSocket error'
    pushDebug('连接错误')
  }

  const owner = socket
  socket.onmessage = (ev) => {
    const data = ev?.data
    if (typeof data === 'string') {
      clientActivity('WS', 'receive', { bytes: utf8Length(data) })
      pushMessage('down', formatIncoming(data))
      return
    }
    if (data instanceof Blob) {
      clientActivity('WS', 'receive', { bytes: data.size })
      void data.arrayBuffer().then(buf => {
        if (socket === owner) pushBinary(buf)
      }).catch(() => {
        if (socket === owner) pushMessage('down', `[Blob ${data.size} bytes]`)
      })
      return
    }
    if (data instanceof ArrayBuffer) {
      clientActivity('WS', 'receive', { bytes: data.byteLength })
      pushBinary(data)
      return
    }
    pushMessage('down', String(data))
  }
}

function pushBinary(buffer) {
  try {
    const text = new TextDecoder('utf-8', { fatal: true }).decode(buffer)
    if (!text.includes('\0')) {
      pushMessage('down', formatIncoming(text))
      return
    }
  } catch { /* Arbitrary binary data is displayed as Hex. */ }
  const sample = new Uint8Array(buffer, 0, Math.min(buffer.byteLength, 64))
  const hex = Array.from(sample, b => b.toString(16).padStart(2, '0')).join(' ')
  pushMessage('down', '[Binary ' + buffer.byteLength + ' bytes] ' + hex + (buffer.byteLength > sample.length ? ' …' : ''))
}

function disconnect() {
  stopPingTimer()
  if (!socket) {
    state.status = 'idle'
    pushDebug('当前无连接')
    return
  }
  pushDebug('主动断开…')
  try {
    socket.close()
  } catch (err) {
    pushDebug(`断开异常: ${err?.message || err}`)
    socket = null
    state.status = 'closed'
  }
}

function send(text = state.sendText, clearDraft = true) {
  const payload = String(text ?? '')
  if (!isOpen()) {
    pushDebug('未连接，无法发送')
    return false
  }
  try {
    socket.send(payload)
    clientActivity('WS', 'send', { bytes: utf8Length(payload) })
    pushMessage('up', payload)
    if (clearDraft && state.clearOnSend) state.sendText = ''
    return true
  } catch (err) {
    pushDebug(`发送失败: ${err?.message || err}`)
    return false
  }
}

function startPing() {
  if (!isOpen()) {
    pushDebug('未连接，无法开始定时发送')
    return
  }
  stopPingTimer()
  const sec = Math.max(0.2, Number(state.pingIntervalSec) || 1)
  state.pingIntervalSec = sec
  state.pingRunning = true
  persistPrefs()
  pushDebug(`定时发送已启动 · 每 ${sec}s`)
  pingTimer = setInterval(() => {
    if (!isOpen()) {
      stopPingTimer()
      return
    }
    send(state.pingPayload, false)
  }, Math.round(sec * 1000))
}

function stopPing() {
  if (!state.pingRunning) return
  stopPingTimer()
  pushDebug('定时发送已停止')
}

function clearMessages() {
  state.messages.length = 0
}

function clearDebug() {
  state.debugLines.length = 0
}

export function useWsSession() {
  loadPrefs()

  const connected = computed(() => state.status === 'open')
  const statusLabel = computed(() => {
    switch (state.status) {
      case 'open':
        return '已连接'
      case 'connecting':
        return '连接中'
      case 'closed':
        return '已断开'
      case 'error':
        return state.lastError ? `错误: ${state.lastError}` : '错误'
      default:
        return '尚未连接'
    }
  })

  return {
    state,
    connected,
    statusLabel,
    connect,
    disconnect,
    send,
    startPing,
    stopPing,
    clearMessages,
    clearDebug,
    persistPrefs,
    loadPrefs,
  }
}
