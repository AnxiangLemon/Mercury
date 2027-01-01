import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const ui = await loadModule([
  'composables/useSniffSessions.js', 'composables/sniff/useSniffSync.js',
  'composables/sniff/useSniffSelection.js', 'composables/sniff/useSniffDetailParts.js',
  'composables/sniff/useSniffDetailView.js',
  'composables/sniff/wsPages.js', 'desktop/api.js',
], {
  'utils/notification.js': 'export const toastError = message => { throw Error(message) }',
  'desktop/api.js': `
    export { ref, computed, effectScope } from 'vue'
    export const mock = {}
    export const GetCapturePage = (...args) => mock.page(...args)
    export const GetCaptureChanges = (...args) => mock.changes(...args)
    export const GetCaptureSummary = id => ({ id })
    export const GetCaptureDetail = (...args) => mock.detail(...args)
    export const GetCaptureWsPage = (...args) => mock.ws(...args)
    export const GetCapturePartChunk = async () => {}
    export const StartHTTPDissect = async () => {}
  `,
})
const { ref, mock, captureRevision, sniffSessions, loadedSniffSession } = ui
const settle = () => new Promise(resolve => setImmediate(resolve))
const row = (seq, revision, extra) => ({ id: 'r' + seq, seq, revision, host: 'a.test', ...extra })

async function live(t, items = [row(1, 1)]) {
  ui.clearSniffSessions()
  mock.page = () => ({ items, revision: 1, hasMore: false })
  await ui.loadSniffSessionsFromBackend({ host: 'a.test' })
  const scope = ui.effectScope()
  const reads = []
  mock.changes = (...args) => { reads.push(args) }
  const sync = scope.run(() => ui.useSniffSync({ applySessionBatch: ui.applySniffBatch }))
  sync.start(1)
  t.after(() => { sync.stop(); scope.stop(); ui.clearSniffSessions() })
  return { sync, reads }
}

test('连续的乱序通知可直接应用，重复通知和空闲心跳不做 IPC', async t => {
  const { sync, reads } = await live(t)
  sync.receive([row(1, 3), row(2, 2)])
  sync.receive([row(1, 1), row(2, 2)])
  sync.observe(3)
  await settle()
  assert.equal(captureRevision.value, 3)
  assert.deepEqual(sniffSessions.value.map(item => item.revision), [3, 2])
  assert.deepEqual(reads, [])
})

test('重复更新产生的跳号合并补齐，分页请求在途时新心跳不并发读取', async t => {
  const { sync, reads } = await live(t)
  const first = Promise.withResolvers()
  mock.changes = (since, size) => {
    reads.push([since, size])
    return since === 1 ? first.promise : {
      revision: 7, removedIds: ['r1'], items: [row(3, 7), row(4, 6, { host: 'b.test' })],
    }
  }
  sync.receive([row(2, 4)])
  sync.observe(5)
  sync.receive([row(3, 7)])
  assert.equal(captureRevision.value, 1)
  assert.deepEqual(reads, [[1, 512]])
  first.resolve({ revision: 4, items: [row(1, 3), row(2, 4)], hasMore: true })
  await settle()
  assert.deepEqual(reads, [[1, 512], [4, 512]])
  assert.equal(captureRevision.value, 7)
  assert.deepEqual(sniffSessions.value.map(item => item.id), ['r2', 'r3'])
})

test('最后一批删除通知丢失可由心跳找回，失败不前移下次读取位置', async t => {
  const { sync, reads } = await live(t)
  const warn = t.mock.method(console, 'warn', () => {})
  mock.changes = since => {
    reads.push(since)
    if (reads.length === 1) throw Error('temporarily unavailable')
    return { revision: 2, removedIds: ['r1'], items: [] }
  }
  sync.observe(2)
  await settle()
  assert.equal(warn.mock.callCount(), 1)
  assert.equal(captureRevision.value, 1)
  assert.ok(loadedSniffSession('r1'))
  sync.observe(2)
  await settle()
  assert.deepEqual(reads, [1, 1])
  assert.equal(captureRevision.value, 2)
  assert.equal(sniffSessions.value.length, 0)
})

test('超出日志窗口时保留域名重新读快照，补齐读快照期间发生的下一条变更', async t => {
  const { sync, reads } = await live(t)
  const reload = Promise.withResolvers()
  mock.changes = since => {
    reads.push(since)
    return since === 1 ? { revision: 9000, reset: true } : { revision: 9001, items: [row(3, 9001)] }
  }
  mock.page = (_before, _size, host) => {
    assert.equal(host, 'a.test')
    return reload.promise
  }
  sync.observe(9000)
  await settle()
  sync.receive([row(3, 9001)])
  reload.resolve({ revision: 9000, items: [row(2, 8999)] })
  await settle()
  assert.deepEqual(reads, [1, 9000])
  assert.deepEqual(sniffSessions.value.map(item => item.id), ['r2', 'r3'])
  assert.equal(captureRevision.value, 9001)
})

test('迟到的增量不能覆盖切换域名后的快照，也不能越过停止边界', async t => {
  const { sync } = await live(t)
  const previous = Promise.withResolvers()
  mock.changes = () => previous.promise
  sync.observe(3)
  mock.page = () => ({ revision: 4, items: [row(9, 4, { host: 'b.test' })] })
  await ui.loadSniffSessionsFromBackend({ host: 'b.test' })
  previous.resolve({ revision: 3, removedIds: ['r9'], items: [row(2, 3)] })
  await settle()
  assert.equal(captureRevision.value, 4)
  const late = Promise.withResolvers()
  mock.changes = () => late.promise
  sync.observe(5)
  sync.stop()
  late.resolve({ revision: 5, removedIds: ['r9'], items: [] })
  await settle()
  assert.equal(captureRevision.value, 4)
  assert.equal(loadedSniffSession('r9').revision, 4)
})

const frame = index => ({ index, text: String(index) })
const socket = (version, extra) => row(1, version, {
  protocol: 'WebSocket', wsMessageCount: version, wsRevision: version, ...extra,
})
function wsPage(start, end, frames, extra) {
  return {
    firstIndex: start, lastIndex: end, frames: frames.map(frame), summary: socket(end),
    hasMore: false, reset: false, ...extra,
  }
}

test('帧号 0 可作为游标，快速增长的窗口按本轮尾帧结束，保留缺号、不重复', async () => {
  const reads = []
  mock.ws = (id, after, size) => {
    reads.push([id, after, size])
    return after == null
      ? wsPage(0, 3, [0], { hasMore: true })
      : wsPage(0, 6, [2, 3], { hasMore: true })
  }
  const page = await ui.readWsUpdates('r1', [], () => true)
  assert.deepEqual(reads, [['r1', null, 128], ['r1', 0, 128]])
  assert.deepEqual(page.frames.map(f => f.index), [0, 2, 3])
  assert.equal(page.pending, true)
  mock.ws = () => wsPage(0, 6, [3], { hasMore: true })
  await assert.rejects(ui.readWsUpdates('r1', page.frames, () => true), /游标/)
})

async function selectSocket(t) {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  ui.clearSniffSessions()
  const initial = socket(3, { error: 'old' })
  ui.applySniffBatch([initial])
  const scope = ui.effectScope()
  const selected = ref(null), selectedId = ref(null), active = ref(true)
  const selectedWsIndex = ref(-1), wsViewMode = ref('text')
  const sideTab = ref('req')
  const detailLoading = ref(false), resTab = ref('raw')
  const parts = ui.useSniffDetailParts({ selectedId })
  const calls = []
  mock.detail = (id, includeFrames) => {
    calls.push([id, includeFrames])
    return { ...initial, headers: { Connection: 'Upgrade' } }
  }
  mock.ws = () => wsPage(1, 3, [1, 2, 3])
  const selection = scope.run(() => ui.useSniffSelection({
    ...parts, selectedId, selected, active, selectedWsIndex, wsViewMode,
    selectedWsFrame: ui.computed(() => selected.value?.wsMessages?.[selectedWsIndex.value]),
    detailVisible: ref(true), sideTab, showDissectTab: ref(false),
    detailLoading, resTab, showResRawTab: ref(true),
    reqBodyExpanded: ref(false), resBodyExpanded: ref(false), syncBodyViewModes() {},
    displaySessions: sniffSessions, containsVisible: id => !!loadedSniffSession(id),
  }))
  t.after(() => { selection.closeDetail(); scope.stop(); ui.clearSniffSessions() })
  await selection.onRowClick(initial)
  assert.equal(selectedWsIndex.value, 2)
  function watchDetailTabs(read) {
    scope.run(() => ui.useSniffDetailView({
      ...parts, selected, selectedId, active, selectedWsIndex, wsViewMode, sideTab, detailLoading, resTab,
      reqTab: ref('raw'), reqViewMode: ref('text'), resViewMode: ref('text'), running: ref(false),
      ensureDetailPart: read,
    }))
  }
  return { ...selection, ...parts, calls, selected, active, selectedWsIndex, wsViewMode, sideTab, watchDetailTabs }
}

test('详情视图不会在加载完成后覆盖耗时或规则页，也不触发请求报文读取', async t => {
  const v = await selectSocket(t)
  const reads = []
  v.watchDetailTabs(part => reads.push(part))
  for (const tab of ['timing', 'rules']) {
    const detail = Promise.withResolvers()
    mock.detail = () => detail.promise
    const first = row(2, 2, { protocol:'HTTP' })
    const pending = v.onRowClick(first)
    v.sideTab.value = tab
    await settle()
    detail.resolve(first)
    await pending
    await settle()
    assert.equal(v.sideTab.value, tab)
    const next = row(3, 3, { protocol:'HTTPS' })
    mock.detail = () => next
    await v.onRowClick(next)
    await settle()
    assert.equal(v.sideTab.value, tab)
  }
  assert.deepEqual(reads, [])
})

test('规则页保留用户在详情加载期间的选择，切换到 WS 和 SSE 仍默认进入消息与事件', async t => {
  const v = await selectSocket(t)
  assert.equal(v.sideTab.value, 'messages')
  const detail = Promise.withResolvers()
  mock.detail = () => detail.promise
  const pending = v.onRowClick(row(2, 2, { protocol: 'HTTP' }))
  v.sideTab.value = 'rules'
  detail.resolve(row(2, 2, { protocol: 'HTTP', ruleTrace: { enabled: false } }))
  await pending
  assert.equal(v.sideTab.value, 'rules')
  assert.equal(v.selected.value.ruleTrace.enabled, false)
  for (const [seq, protocol, expected] of [[3, 'HTTP', 'rules'], [4, 'SSE', 'sse'], [5, 'WebSocket', 'messages']]) {
    const next = row(seq, seq, { protocol })
    mock.detail = () => next
    v.sideTab.value = 'rules'
    await v.onRowClick(next)
    assert.equal(v.sideTab.value, expected)
  }
})

test('长响应的耗时页按需补读一次首段时间，零毫秒不算缺失', async t => {
  const v = await selectSocket(t)
  let calls = 0
  for (const [seq, protocol] of [[2,'HTTP'],[3,'SSE']]) {
    const session = (rev, n) => row(seq, rev, { protocol, streaming:true, responseSize:n, duration:n })
    const initial = session(10, 0)
    ui.applySniffBatch([initial])
    mock.detail = () => ({ ...initial, timings: { wait:0 } })
    await v.onRowClick(initial)
    if (protocol === 'HTTP') v.sideTab.value = 'timing'
    await settle()
    const before = calls
    mock.detail = () => { calls++; return { ...session(11, 1), timings: { wait:0, firstBody:0 } } }
    v.applySessionBatch([session(11, 1)])
    await settle()
    if (protocol === 'SSE') {
      t.mock.timers.tick(200)
      assert.equal(calls, before)
      v.sideTab.value = 'timing'
      await settle()
    }
    t.mock.timers.tick(200)
    await settle()
    assert.equal(calls, before + 1)
    assert.equal(v.selected.value.timings.firstBody, 0)
    v.applySessionBatch([session(12, 2)])
    await settle()
    t.mock.timers.tick(250)
    await settle()
    assert.equal(calls, before + 1)
  }
})

test('帧增量只取上次游标之后的内容，读取期间改变选区和查看模式仍有效', async t => {
  const v = await selectSocket(t)
  const reads = []
  const next = Promise.withResolvers()
  mock.ws = (...args) => { reads.push(args); return next.promise }
  v.detailParts.value = { 'r1|ws-hex|1': '01', 'r1|ws-hex|2': '02' }
  v.applySessionBatch([socket(4)])
  t.mock.timers.tick(210)
  v.selectedWsIndex.value = 1
  v.wsViewMode.value = 'hex'
  v.applySessionBatch([socket(5)])
  next.resolve(wsPage(2, 4, [4]))
  await settle()
  assert.equal(v.selected.value.revision, 5)
  assert.equal(v.selected.value.headers.Connection, 'Upgrade')
  assert.equal(v.selected.value.error, '')
  assert.equal(v.selectedWsIndex.value, 0)
  assert.equal(v.selected.value.wsMessages[0].index, 2)
  assert.equal(v.wsViewMode.value, 'hex')
  assert.deepEqual(v.detailParts.value, { 'r1|ws-hex|2': '02' })
  mock.ws = (...args) => { reads.push(args); return wsPage(3, 5, [5]) }
  t.mock.timers.tick(210)
  await settle()
  assert.deepEqual(v.calls, [['r1', false]])
  assert.deepEqual(reads, [['r1', 3, 128], ['r1', 4, 128]])
  assert.deepEqual(v.selected.value.wsMessages.map(f => f.index), [3, 4, 5])
  assert.equal(v.selectedWsIndex.value, 2)
  assert.equal(v.wsViewMode.value, 'text')
})

test('页面恢复后重取已淘汰的消息窗口，关闭后迟到页不能复活详情', async t => {
  const v = await selectSocket(t)
  const reads = []
  v.active.value = false
  await settle()
  mock.ws = (...args) => { reads.push(args); return wsPage(8, 9, [8, 9], { reset: true }) }
  v.applySessionBatch([socket(9)])
  t.mock.timers.tick(300)
  assert.equal(reads.length, 0)
  v.active.value = true
  await settle()
  t.mock.timers.tick(210)
  await settle()
  assert.deepEqual(v.selected.value.wsMessages.map(f => f.index), [8, 9])
  const next = Promise.withResolvers()
  mock.ws = () => next.promise
  v.applySessionBatch([socket(10)])
  t.mock.timers.tick(210)
  v.closeDetail()
  next.resolve(wsPage(8, 10, [10]))
  await settle()
  assert.equal(v.selected.value, null)
})

test('尾帧分页临时失败时从原游标退避重试，持续失败有界且可手动恢复', async t => {
  const v = await selectSocket(t)
  const errors = t.mock.method(console, 'error', () => {})
  const reads = []
  mock.ws = (_id, after) => {
    reads.push(after)
    if (reads.length === 2) return wsPage(1, 4, [4])
    throw Error('temporary page error')
  }
  const advance = async ms => { t.mock.timers.tick(ms); await settle() }
  v.applySessionBatch([socket(4)])
  await advance(200)
  assert.equal(v.selected.value.wsMessages.length, 3)
  await advance(400)
  assert.deepEqual(reads, [3, 3])
  assert.equal(v.selected.value.wsMessages.length, 4)
  v.applySessionBatch([socket(5)])
  for (const ms of [200, 400, 800, 1600, 10000]) await advance(ms)
  assert.deepEqual(reads, [3, 3, 4, 4, 4, 4])
  assert.equal(v.wsReadFailed.value, true)
  // Node can also print its first MockTimers experimental warning here.
  assert.equal(errors.mock.calls.filter(call => call.arguments[0] === 'refresh WS detail').length, 1)
  mock.ws = () => wsPage(1, 5, [5])
  v.retryWsDetail()
  await settle()
  assert.equal(v.wsReadFailed.value, false)
  assert.equal(v.selected.value.wsMessages.length, 5)
})

test('关闭详情时取消待执行的 WebSocket 分页重试', async t => {
  const v = await selectSocket(t)
  let reads = 0
  mock.ws = () => { reads++; throw Error('temporary page error') }
  v.applySessionBatch([socket(4)])
  t.mock.timers.tick(200)
  await settle()
  v.closeDetail()
  t.mock.timers.tick(3000)
  await settle()
  assert.equal(reads, 1)
  assert.equal(v.wsReadFailed.value, false)
})
