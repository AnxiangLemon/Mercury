import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const {
  useSniffProxyControl, useSniffSelection, loadSniffSessionsFromBackend, clearSniffSessions, applySniffBatch,
  sniffSessions, historyHost, historyHasMore, mock, effectScope, ref,
} = await loadModule([
  'composables/sniff/useSniffProxyControl.js', 'composables/sniff/useSniffSelection.js',
  'composables/useSniffSessions.js', 'desktop/api.js',
], {
  '../node_modules/element-plus/es/index.mjs': 'export const ElMessageBox = {}',
  'desktop/api.js': `
    export { effectScope, ref } from 'vue'
    export const mock = {}
    export const GetCaptureStatus = async () => mock.proxy
    export const GetGlobalRedirectStatus = async () => mock.redirect
    export const GetCapturePage = async (...args) => {
      mock.pageReads++
      return mock.page?.(...args) ?? { items: [], hasMore: false }
    }
    export const GetCaptureSummary = async () => {}
    export const GetCaptureChanges = (...args) => mock.changes(...args)
    export const GetCaptureWsPage = (...args) => mock.wsPage(...args)
    export const StartHTTPDissect = async () => {}
    export const StopGlobalRedirect = async () => mock.stopRedirect()
    export const StopCapture = async () => mock.stopCapture()
    export const RetrySystemProxyRestore = async () => mock.retry()
    export const GetCertStatus = async () => ({ installed: true })
    export const SetHTTPAutoDissect = async () => {}
    export const StartCapture = async () => mock.startCapture()
    export const StartTransparentCapture = async () => mock.startTransparent()
    export const StartGlobalRedirect = async () => mock.startRedirect()
    export const DiagnoseHTTPSProxy = async () => {}
    export const SetSniffPersistBodies = async () => {}
    export const InstallRootCert = async () => {}
    export const RegenerateRootCert = async () => {}
    export const OpenCertDirectory = async () => {}
  `,
  'desktop/runtime.js': `
    import { mock } from './api.js'
    export const Events = { On(name, fn) {
      mock.events.set(name, fn)
      return () => mock.events.delete(name)
    } }
  `,
  'utils/preferencesStore.js': 'export const getPrefSection = () => ({}), patchPrefSection = () => {}',
  'utils/confirm.js': 'export const confirmDialog = async () => {}',
  'utils/sniffStartGuide.js': 'export const showSniffStartGuide = async () => {}',
  'utils/notification.js': `
    import { mock } from '../desktop/api.js'
    export const toastError = message => mock.errors.push(message)
    export const showNotification = () => {}, toastWarning = () => {}, toastInfo = () => {}
  `,
})

const stopped = { running: false, transparentMode: false, systemProxyState: 'inactive' }
const noRedirect = { shimRunning: false, windivertReady: false }
const pendingRestore = { ...stopped, systemProxyState: 'recoveryPending', systemProxyMessage: '恢复系统代理失败' }

async function setup(t, proxy, redirect = noRedirect, options = {}) {
  clearSniffSessions()
  Object.assign(mock, {
    proxy, redirect, events: new Map(), errors: [], pageReads: 0, page: undefined,
    stopCapture: undefined, stopRedirect: undefined, retry: undefined,
  })
  const scope = effectScope()
  const ui = scope.run(() => useSniffProxyControl({ applySessionBatch() {}, ...options }))
  t.after(() => { ui.stopAutoRefresh(); scope.stop() })
  await ui.initSniffView()
  return ui
}

test('透明独占时助手退出仍显示停止入口，停止后释放订阅', async t => {
  const ui = await setup(t, { running: true, transparentMode: true }, { shimRunning: true, windivertReady: true })
  assert.equal(ui.captureWarning.value, '')
  mock.redirect = { shimRunning: true, windivertReady: false }
  await ui.refreshCaptureState()
  assert.equal(ui.transparentRunning.value, true)
  assert.match(ui.captureWarning.value, /透明/)
  mock.stopRedirect = () => {
    mock.proxy = stopped
    mock.redirect = noRedirect
  }
  await ui.stopTransparentCapture()
  assert.equal(ui.transparentRunning.value, false)
  assert.equal(ui.isRunning.value, false)
  assert.equal(ui.captureWarning.value, '')
  assert.equal(mock.events.size, 0)
})

test('停止透明模式报告失败也要反映已释放的入口和待恢复的系统代理', async t => {
  const ui = await setup(t, { running: true, transparentMode: true }, { shimRunning: true, windivertReady: false })
  mock.stopRedirect = () => {
    mock.proxy = pendingRestore
    mock.redirect = noRedirect
    throw new Error('助手已断开')
  }
  await ui.stopTransparentCapture()
  assert.equal(ui.transparentRunning.value, false)
  assert.equal(ui.isRunning.value, false)
  assert.equal(ui.canRetrySystemProxyRestore.value, true)
  assert.equal(ui.captureWarning.value, pendingRestore.systemProxyMessage)
  assert.match(mock.errors[0], /助手已断开/)
})

test('透明独占只剩代理监听时停止整个捕获，不留下无法停止的代理', async t => {
  const ui = await setup(t, { running: true, transparentMode: true })
  assert.equal(ui.transparentRunning.value, true)
  mock.stopCapture = () => { mock.proxy = stopped }
  await ui.stopTransparentCapture()
  assert.equal(ui.isRunning.value, false)
  assert.equal(ui.transparentRunning.value, false)
  assert.deepEqual(mock.errors, [])
})

test('代理叠加透明模式时仅停止重定向，保留原代理和事件订阅', async t => {
  const explicit = { running: true, transparentMode: false, systemProxyState: 'active' }
  const ui = await setup(t, { ...explicit, systemProxyState: 'inactive' }, { shimRunning: true, windivertReady: true })
  assert.equal(ui.captureWarning.value, '')
  mock.stopRedirect = () => {
    mock.proxy = explicit
    mock.redirect = noRedirect
  }
  await ui.stopTransparentCapture()
  assert.equal(ui.transparentRunning.value, false)
  assert.equal(ui.isRunning.value, true)
  assert.ok(mock.events.has('sniff-session-batch'))
  assert.equal(mock.pageReads, 1)
  assert.deepEqual(mock.errors, [])
})

test('停叠加透明模式后系统代理接管失败持续提示，状态恢复后消失', async t => {
  const inactive = { running: true, transparentMode: false, systemProxyEnabled: false, systemProxyState: 'inactive' }
  const ui = await setup(t, inactive, { shimRunning: true, windivertReady: true })
  assert.equal(ui.captureWarning.value, '')
  mock.stopRedirect = () => {
    mock.redirect = noRedirect
    throw new Error('系统代理写入后校验失败')
  }
  await ui.stopTransparentCapture()
  await ui.refreshCaptureState()
  assert.equal(ui.isRunning.value, true)
  assert.equal(ui.transparentRunning.value, false)
  assert.match(ui.captureWarning.value, /未接管系统代理/)
  assert.equal(ui.canRetrySystemProxyRestore.value, false)
  assert.ok(mock.events.has('sniff-session-batch'))
  assert.equal(mock.pageReads, 1)
  mock.redirect = { shimRunning: false, windivertReady: true }
  await ui.refreshCaptureState()
  assert.equal(ui.captureWarning.value, '')
  mock.redirect = noRedirect
  mock.proxy = { ...inactive, systemProxyState: 'active', systemProxyEnabled: true }
  await ui.refreshCaptureState()
  assert.equal(ui.captureWarning.value, '')
  mock.proxy = { running: true, transparentMode: false, systemProxyEnabled: false }
  await ui.refreshCaptureState()
  assert.equal(ui.captureWarning.value, '')
})

test('增量摘要与历史查询一致，域名仅忽略 ASCII 大小写且必须完整匹配', async t => {
  await setup(t, { running: true }, noRedirect, { applySessionBatch: applySniffBatch })
  const emit = mock.events.get('sniff-session-batch')
  await loadSniffSessionsFromBackend({ host: '  ExamPle.test  ' })
  emit({ data: [
    { id: 'match', host: 'example.TEST' },
    { id: 'subdomain', host: 'sub.example.test' },
    { id: 'other', host: 'another.test' },
    { id: 'missing' },
  ] })
  assert.deepEqual(sniffSessions.value.map(row => row.id), ['match'])
  await loadSniffSessionsFromBackend({ host: 'Ä.Test' })
  emit({ data: [{ id: 'match', host: 'Ä.test' }, { id: 'other', host: 'ä.test' }] })
  assert.deepEqual(sniffSessions.value.map(row => row.id), ['match'])
})

test('完全停止后回读迟到末批，保留混合大小写域名分页与选中 SSE 终态', async t => {
  const selectedId = ref('s501')
  let selection
  const ui = await setup(t, { running: true, transparentMode: false, systemProxyState: 'active' }, noRedirect, {
    selectedId, applySessionBatch: batch => selection.applySessionBatch(batch),
  })
  const rows = Array.from({ length: 1500 }, (_, i) => ({ id: 's' + (1500 - i), seq: 1500 - i, host: 'example.test' }))
  const stream = rows[999]
  Object.assign(stream, { protocol: 'SSE', streaming: true, responseSize: 6 })
  mock.page = (before, limit, host) => {
    assert.equal(host, 'ExamPle.test')
    if (!mock.proxy.running) assert.equal(mock.events.has('sniff-session-batch'), false)
    const older = rows.filter(row => !before || row.seq < before)
    const items = older.slice(0, limit).map(row => ({ ...row }))
    return { items, hasMore: older.length > limit, nextBefore: items.at(-1)?.seq }
  }
  await loadSniffSessionsFromBackend({ host: 'ExamPle.test' })
  await loadSniffSessionsFromBackend({ earlier: true })
  assert.equal(sniffSessions.value.length, 1000)
  const selected = ref({ ...stream, responseBody: 'first' })
  const detailParts = ref({ 'resp-body': 'first' })
  const scope = effectScope()
  t.after(() => scope.stop())
  selection = scope.run(() => useSniffSelection({
    selectedId, selected, detailParts, active: ref(true), sideTab: ref('sse'), detailVisible: ref(true),
    displaySessions: sniffSessions, containsVisible: id => sniffSessions.value.some(r => r.id === id),
    detailLoading: ref(false),
    fetchCaptureDetail: async () => ({ ...stream, responseBody: 'first + last' }),
  }))
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const last = { id: 's1501', seq: 1501, host: 'example.test' }
  mock.stopCapture = () => {
    mock.proxy = stopped
    rows.unshift(last)
    Object.assign(stream, { streaming: false, responseSize: 12 })
    setTimeout(() => mock.events.get('sniff-session-batch')?.({ data: [last, stream] }), 50)
  }
  await ui.stopCapture()
  t.mock.timers.tick(150)
  await Promise.resolve()
  assert.equal(historyHost.value, 'ExamPle.test')
  assert.equal(sniffSessions.value.at(-1).id, last.id)
  assert.deepEqual(sniffSessions.value.map(row => row.id), rows.slice(0, 1001).reverse().map(row => row.id))
  assert.equal(selected.value.streaming, false)
  assert.equal(selected.value.responseSize, 12)
  assert.equal(selected.value.responseBody, 'first + last')
  assert.deepEqual(detailParts.value, {})
  assert.equal(historyHasMore.value, true)
  await loadSniffSessionsFromBackend({ earlier: true })
  assert.equal(historyHasMore.value, false)
  assert.equal(sniffSessions.value.length, rows.length)
  assert.equal(selectedId.value, stream.id)
  assert.deepEqual(mock.errors, [])
})

test('停机快照不会被在途旧分页排队的更新覆盖', async t => {
  const ui = await setup(t, { running: true }, noRedirect, { applySessionBatch: applySniffBatch })
  const pending = Promise.withResolvers()
  const row = { id: 'stream', seq: 1, streaming: true }
  mock.page = () => pending.promise
  const previous = loadSniffSessionsFromBackend()
  mock.events.get('sniff-session-batch')({ data: [row] })
  mock.stopCapture = () => {
    mock.proxy = stopped
    mock.page = () => ({ items: [{ ...row, streaming: false }], hasMore: false })
  }
  await ui.stopCapture()
  pending.resolve({ items: [row], hasMore: false })
  await previous
  assert.equal(sniffSessions.value.length, 1)
  assert.equal(sniffSessions.value[0].streaming, false)
  assert.deepEqual(mock.errors, [])
})

test('停止等待超时后仍订阅排空中的变化，写完后才取最终快照并释放订阅', async t => {
  const ui = await setup(t, { running: true }, noRedirect, { applySessionBatch: applySniffBatch })
  const stream = { id: 'drain', seq: 1, protocol: 'WebSocket', wsMessageCount: 1 }
  applySniffBatch([stream])
  mock.page = () => ({ items: [{ ...stream, wsMessageCount: 3 }], hasMore: false })
  mock.stopCapture = () => {
    mock.proxy = { ...stopped, draining: true }
    throw new Error('等待代理连接退出超时')
  }
  await ui.stopCapture()
  assert.equal(ui.isRunning.value, false)
  assert.match(ui.captureWarning.value, /正在保存/)
  assert.equal(mock.pageReads, 1)
  mock.events.get('sniff-session-batch')({ data: [{ ...stream, wsMessageCount: 2 }] })
  assert.equal(sniffSessions.value[0].wsMessageCount, 2)
  await ui.refreshCaptureState()
  assert.equal(mock.pageReads, 1)
  // 模拟最后一次摘要尚未来得及发出。
  mock.proxy = { ...stopped, draining: false }
  await ui.refreshCaptureState()
  assert.equal(mock.pageReads, 2)
  assert.equal(sniffSessions.value[0].wsMessageCount, 3)
  assert.equal(mock.events.size, 0)
  assert.equal(ui.captureWarning.value, '')
})

test('重新打开页面时监听已停但后台仍在排空，完成后补齐一次', async t => {
  const ui = await setup(t, { ...stopped, draining: true }, noRedirect, { applySessionBatch: applySniffBatch })
  assert.ok(mock.events.has('sniff-session-batch'))
  mock.page = () => ({ items: [{ id: 'sse', seq: 1, streaming: false }], hasMore: false })
  mock.proxy = { ...stopped, draining: false }
  await ui.refreshCaptureState()
  await ui.refreshCaptureState()
  assert.equal(sniffSessions.value[0].streaming, false)
  assert.equal(mock.pageReads, 2)
  assert.equal(mock.events.size, 0)
})

test('状态读取慢于两秒心跳时不重叠轮询，也不丢弃排空完成的结果', async t => {
  t.mock.timers.enable({ apis: ['setInterval'] })
  const ui = await setup(t, { ...stopped, draining: true })
  const pending = Promise.withResolvers()
  mock.proxy = pending.promise
  t.mock.timers.tick(2000)
  // 第一轮尚未完成，后续心跳不应使本轮的结果过期。
  mock.proxy = { ...stopped, draining: true }
  t.mock.timers.tick(4000)
  pending.resolve({ ...stopped, draining: false })
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(ui.captureWarning.value, '')
  assert.equal(mock.pageReads, 2)
  assert.equal(mock.events.size, 0)
})

test('切回活动页面按已有游标补齐，静止页面版本未变不重读，迟到的激活不再订阅', async t => {
  const ui = await setup(t, { running: true }, noRedirect, { applySessionBatch: applySniffBatch })
  ui.stopAutoRefresh()
  const row = { id: 'r1', seq: 1, revision: 4 }
  mock.page = () => ({ revision: 4, items: [row], hasMore: false })
  await loadSniffSessionsFromBackend()
  const before = mock.pageReads
  const reads = []
  mock.changes = cursor => {
    reads.push(cursor)
    return { revision: 6, items: [{ ...row, revision: 6, duration: 73 }] }
  }
  mock.proxy = { running: true, revision: 6 }
  await ui.resumeSniffView()
  assert.deepEqual(reads, [4])
  assert.equal(sniffSessions.value[0].duration, 73)
  assert.equal(mock.pageReads, before)
  assert.ok(mock.events.has('sniff-session-batch'))
  ui.stopAutoRefresh()
  mock.proxy = { ...stopped, revision: 6 }
  await ui.resumeSniffView()
  assert.equal(mock.pageReads, before)
  assert.equal(mock.events.size, 0)
  mock.proxy = { running: true, revision: 7 }
  await ui.resumeSniffView(() => false)
  assert.deepEqual(reads, [4])
  assert.equal(mock.events.size, 0)
})

test('停机回读发现游标停滞时保留已有会话并结束加载', async t => {
  const ui = await setup(t, { running: true })
  const row = { id: 'first', seq: 1 }
  applySniffBatch([row])
  let reads = 0
  mock.page = () => {
    if (++reads > 2) throw new Error('不应继续请求下一页')
    return { items: [{ id: 'new', seq: 2 }], hasMore: true, nextBefore: 2 }
  }
  mock.stopCapture = () => { mock.proxy = stopped }
  await ui.stopCapture()
  assert.equal(reads, 2)
  assert.match(mock.errors[0], /分页游标没有前进/)
  assert.deepEqual(sniffSessions.value, [row])
})

test('运行中显示系统代理变更及状态未知警示，不提供覆盖其他代理的操作', async t => {
  const ui = await setup(t, { running: true, systemProxyState: 'active' })
  for (const [state, message] of [['changed', '系统代理地址已变更'], ['unknown', '无法读取系统代理']]) {
    mock.proxy = { running: true, systemProxyState: state, systemProxyMessage: message }
    await ui.refreshProxyStatus()
    assert.equal(ui.captureWarning.value, message)
    assert.equal(ui.canRetrySystemProxyRestore.value, false)
  }
  mock.proxy = { running: true, systemProxyState: 'active' }
  await ui.refreshProxyStatus()
  assert.equal(ui.captureWarning.value, '')
})

test('停止失败后立即显示恢复入口，较早轮询不能覆盖停止后的状态', async t => {
  const previous = { running: true, systemProxyState: 'active' }
  const ui = await setup(t, previous)
  const delayed = Promise.withResolvers()
  mock.proxy = delayed.promise
  const refresh = ui.refreshProxyStatus()
  mock.stopCapture = () => {
    mock.proxy = pendingRestore
    throw new Error('恢复失败')
  }
  await ui.stopCapture()
  delayed.resolve(previous)
  await refresh
  assert.equal(ui.isRunning.value, false)
  assert.equal(ui.canRetrySystemProxyRestore.value, true)
  assert.equal(ui.captureWarning.value, pendingRestore.systemProxyMessage)
  assert.equal(mock.events.size, 0)
})

test('启动时读取上次恢复失败状态，允许手动重试，成功前保留提示且不重复提交', async t => {
  const ui = await setup(t, pendingRestore)
  assert.equal(ui.canRetrySystemProxyRestore.value, true)
  assert.equal(ui.captureWarning.value, pendingRestore.systemProxyMessage)
  mock.retry = () => { throw new Error('权限不足') }
  await ui.retrySystemProxyRestore()
  assert.match(mock.errors[0], /权限不足/)
  assert.equal(ui.canRetrySystemProxyRestore.value, true)
  const done = Promise.withResolvers()
  let calls = 0
  mock.retry = () => { calls++; return done.promise }
  const first = ui.retrySystemProxyRestore()
  const second = ui.retrySystemProxyRestore()
  assert.equal(calls, 1)
  mock.proxy = stopped
  done.resolve('系统代理已恢复')
  await Promise.all([first, second])
  assert.equal(ui.captureWarning.value, '')
  assert.equal(ui.canRetrySystemProxyRestore.value, false)
})
