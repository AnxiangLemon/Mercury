import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const ui = await loadModule([
  'composables/useSniffSessions.js', 'composables/sniff/useSniffList.js', 'composables/sniff/useSniffSync.js',
  'desktop/api.js', 'utils/sniff.js',
], {
  'utils/notification.js': 'export const toastError = message => { throw Error(message) }',
  'desktop/api.js': `
    export { ref, nextTick, effectScope, watchEffect } from 'vue'
    export const backend = {}
    export const GetCapturePage = (...args) => backend.page(...args)
    export const GetCaptureChanges = (...args) => backend.changes(...args)
    export const GetCaptureSummary = async id => ({ id, seq: 42 })
  `,
})

function row(n, patch = {}) {
  return {
    id: 's' + n, seq: n, method: n % 2 ? 'POST' : 'GET', protocol: 'HTTPS', httpVersion: 'HTTP2',
    host: 'api.example.test', url: 'https://api.example.test/path/' + n, contentCategory: 'JSON',
    statusClass: '2xx', statusCode: 200, duration: 1, revision: 1, ...patch,
  }
}

function pane(t, rows = [], filter = 'all', search = '') {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  ui.clearSniffSessions()
  ui.applySniffBatch(rows)
  const scope = ui.effectScope()
  const activeFilter = ui.ref(filter)
  const searchText = ui.ref(search)
  const scrolls = []
  const tableRef = ui.ref({ scrollToRow: index => scrolls.push(index) })
  const list = scope.run(() => ui.useSniffList({ searchText, activeFilter, tableRef }))
  t.after(() => {
    scope.stop()
    ui.clearSniffSessions()
    delete ui.backend.page
    delete ui.backend.changes
  })
  async function flush(ms = 130) {
    await ui.nextTick()
    t.mock.timers.tick(ms)
    await ui.nextTick()
  }
  return { ...list, activeFilter, searchText, scrolls, flush, scope }
}

test('只替换变化的行，重复事件不刷新并仍可用于同步详情，迟到的旧版本不会倒退', async t => {
  const view = pane(t, [row(1), row(2)])
  const all = view.sessions.value
  const shown = view.displaySessions.value
  const untouched = shown[1]
  const counts = view.filterCounts.value
  const rendered = []
  view.scope.run(() => ui.watchEffect(() => {
    rendered.push([view.sessions.value.length, view.displaySessions.value[0].duration])
  }))
  const update = row(1, { revision: 2, duration: 75 })
  ui.applySniffBatch([update])
  await view.flush()
  assert.equal(view.sessions.value, all)
  assert.equal(view.displaySessions.value, shown)
  assert.equal(shown[1], untouched)
  assert.equal(shown[0].duration, 75)
  assert.equal(view.filterCounts.value, counts)
  const current = shown[0]
  const scrollCount = view.scrolls.length
  assert.equal(ui.applySniffBatch([{ ...update }]), true)
  assert.equal(ui.applySniffBatch([row(1)]), false)
  await view.flush()
  assert.equal(shown[0], current)
  assert.equal(view.scrolls.length, scrollCount)
  ui.applySniffBatch([row(3)])
  await view.flush()
  assert.equal(shown.length, 3)
  assert.deepEqual(rendered.at(-1), [3, 75])
  assert.ok(view.containsVisible('s3'))
  assert.equal(view.filterCounts.value.all, 3)
})

test('一万条记录的单行更新只检查目标行，统计和筛选同步变化', async t => {
  let reads = 0
  const rows = Array.from({ length: 10000 }, (_, n) => row(n))
  Object.defineProperties(rows[5], {
    id: { enumerable: true, get() { reads++; return 's5' } },
    statusClass: { enumerable: true, get() { reads++; return '2xx' } },
  })
  const view = pane(t, rows, 'error', 'host:example.test')
  reads = 0
  ui.applySniffBatch([row(123, { revision: 2, statusClass: '4xx', statusCode: 409 })])
  await view.flush()
  assert.equal(reads, 0)
  assert.deepEqual(view.displaySessions.value.map(row => row.id), ['s123'])
  assert.deepEqual(view.filterCounts.value, {
    all: 10000, HTTPS: 10000, HTTP2: 10000, JSON: 10000, '2xx': 9999, '4xx': 1, error: 1,
  })
  ui.applySniffBatch([row(789, { revision: 2, error: 'offline' }), row(3, { revision: 2, error: 'offline' })])
  await view.flush()
  assert.deepEqual(view.displaySessions.value.map(row => row.seq), [3, 123, 789])
  assert.equal(view.sessionNo({ id: 's123' }), 2)
  assert.equal(view.containsVisible('s123'), true)
  ui.applySniffBatch([row(123, { revision: 3 }), row(789, { revision: 3, error: 'gone' }), row(789, { revision: 4 })])
  await view.flush()
  assert.deepEqual(view.displaySessions.value.map(row => row.id), ['s3'])
  assert.equal(view.containsVisible('s123'), false)
  assert.equal(view.sessionNo({ id: 's123' }), '-')
  assert.equal(view.filterCounts.value.error, 1)
  assert.equal(view.filterCounts.value['2xx'], 10000)
  assert.equal(view.filterCounts.value['4xx'], undefined)
  assert.equal(reads, 0)
})

test('暂停冻结旧行与计数，删除仍生效，恢复后按最新状态显示，局部解析仅修改已加载行', async t => {
  const view = pane(t, [row(1), row(2), row(3)])
  view.setSessionMark('s1', 'blue')
  view.togglePause()
  ui.applySniffBatch([row(1, { revision: 2, error: 'late' }), row(2, { revision: 2, protocol: 'SSE' }), row(4)])
  ui.removePrunedSessions(['s1', 'missing'])
  await view.flush()
  assert.deepEqual(view.displaySessions.value.map(r => [r.seq, r.protocol]), [[2, 'HTTPS'], [3, 'HTTPS']])
  assert.equal(view.sessionMarks.value.s1, undefined)
  assert.deepEqual(view.filterCounts.value, { all: 2, HTTPS: 2, HTTP2: 2, JSON: 2, '2xx': 2 })
  view.activeFilter.value = 'SSE'
  await view.flush()
  assert.equal(view.displaySessions.value.length, 0)
  view.togglePause()
  assert.deepEqual(view.displaySessions.value.map(r => r.id), ['s2'])
  assert.equal(view.filterCounts.value.all, 3)
  assert.equal(view.filterCounts.value.SSE, 1)
  view.activeFilter.value = 'all'
  view.searchText.value = 'parsed-tag'
  await view.flush(160)
  ui.patchLoadedSniffSession('s1', { dissectLabel: 'parsed-tag' })
  ui.patchLoadedSniffSession('s3', { dissectLabel: 'parsed-tag' })
  await view.flush()
  assert.deepEqual(view.displaySessions.value.map(r => r.id), ['s3'])
  assert.equal(ui.loadedSniffSession('s1'), undefined)
  assert.equal(view.filterCounts.value.all, 3)
  ui.removeSniffSession('s3')
  await view.flush()
  assert.equal(view.displaySessions.value.length, 0)
  assert.equal(ui.loadedSniffSession('s4').seq, 4)
})

test('刷新间隔内切换暂停时仍处理已删除的会话，不提前展示未刷新的新增行', async t => {
  const view = pane(t, [row(1), row(2), row(3)])
  ui.applySniffBatch([row(2, { error: 'late', revision: 2 }), row(4)])
  ui.removePrunedSessions(['s1'])
  view.togglePause()
  await view.flush()
  assert.deepEqual(view.displaySessions.value.map(r => r.seq), [2, 3])
  assert.equal(view.filterCounts.value.error, undefined)
  assert.equal(view.filterCounts.value.all, 2)
  view.togglePause()
  assert.deepEqual(view.displaySessions.value.map(r => r.seq), [2, 3, 4])
  assert.equal(view.filterCounts.value.error, 1)
})

test('同一刷新间隔中删除又加入该 ID 时，按最新位置编号且不恢复原标记', async t => {
  const view = pane(t, [row(1), row(2), row(3)])
  view.setSessionMark('s1', 'blue')
  ui.removePrunedSessions(['s1'])
  ui.applySniffBatch([row(4), row(1, { seq: 5, revision: 5, error: 'new' })])
  await view.flush()
  assert.deepEqual(view.displaySessions.value.map(r => r.seq), [2, 3, 4, 5])
  assert.equal(view.sessionNo({ id: 's1' }), 4)
  assert.equal(view.sessionMarks.value.s1, undefined)
  assert.equal(view.filterCounts.value.error, 1)
  ui.removePrunedSessions(['s1'])
  ui.applySniffBatch([row(1, { seq: 6, revision: 6 })])
  view.togglePause()
  assert.equal(view.containsVisible('s1'), false)
  assert.equal(view.filterCounts.value.error, undefined)
  view.togglePause()
  assert.equal(view.displaySessions.value.at(-1).seq, 6)
})

test('暂停期间超出增量窗口时只移除已删除行，保留其余行的暂停值和计数', async t => {
  const original = row(1, { responseSize: 10 })
  const view = pane(t, [original, row(2)])
  view.setSessionMark('s1', 'blue')
  view.setSessionMark('s2', 'red')
  view.togglePause()
  ui.captureRevision.value = 1
  const sync = view.scope.run(() => ui.useSniffSync({ applySessionBatch: ui.applySniffBatch }))
  t.after(() => sync.stop())
  ui.backend.changes = () => ({ revision: 9001, reset: true })
  ui.backend.page = () => ({
    revision: 9001, hasMore: false,
    items: [row(1, { revision: 9000, responseSize: 9000, protocol: 'SSE', error: 'failed' }), row(3, { revision: 9001 })],
  })
  sync.start(1)
  sync.observe(9001)
  await new Promise(resolve => setImmediate(resolve))
  await view.flush()
  assert.equal(ui.captureRevision.value, 9001)
  assert.equal(ui.loadedSniffSession('s1').responseSize, 9000)
  assert.equal(ui.loadedSniffSession('s2'), undefined)
  assert.equal(view.paused.value, true)
  assert.deepEqual(view.displaySessions.value, [original])
  assert.deepEqual(view.filterCounts.value, { all: 1, HTTPS: 1, HTTP2: 1, JSON: 1, '2xx': 1 })
  assert.deepEqual(view.sessionMarks.value, { s1: 'blue' })
  assert.equal(view.containsVisible('s2'), false)
  assert.equal(view.containsVisible('s3'), false)
  view.activeFilter.value = 'SSE'
  await view.flush()
  assert.equal(view.displaySessions.value.length, 0)
  view.togglePause()
  assert.equal(view.displaySessions.value[0].responseSize, 9000)
  assert.equal(view.filterCounts.value.all, 2)
  assert.equal(view.filterCounts.value.error, 1)
  ui.removePrunedSessions(['s1'])
  sync.receive([row(3, { revision: 9002, protocol: 'SSE' })])
  await view.flush()
  assert.deepEqual(view.displaySessions.value.map(r => r.id), ['s3'])
  assert.equal(view.sessionNo({ id: 's3' }), 1)
  assert.equal(view.filterCounts.value.error, undefined)
})

test('自动补齐无需删除时仍更新活动列表，暂停时主动翻页仍能加载更早会话', async t => {
  const view = pane(t)
  const recent = Array.from({ length: 500 }, (_, i) => row(501 - i))
  ui.backend.page = before => before
    ? { items: [row(1)], revision: 4, hasMore: false }
    : { items: recent, revision: recent[0].revision, hasMore: true, nextBefore: 2 }
  await ui.loadSniffSessionsFromBackend()
  recent[0] = row(501, { revision: 2, duration: 2 })
  await ui.loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true })
  assert.equal(view.displaySessions.value.at(-1).duration, 2)
  view.togglePause()
  recent[0] = row(501, { revision: 3, duration: 3 })
  await ui.loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true })
  assert.equal(view.displaySessions.value.at(-1).duration, 2)
  await ui.loadSniffSessionsFromBackend({ earlier: true })
  assert.equal(view.paused.value, true)
  assert.equal(view.displaySessions.value[0].id, 's1')
  assert.equal(view.filterCounts.value.all, 501)
  assert.equal(ui.captureRevision.value, 3)
})

test('长时间暂停后一次性补齐多批变更，工作台重建时继续使用已加载内容', async t => {
  const view = pane(t, Array.from({ length: 1000 }, (_, i) => row(i)))
  view.togglePause()
  for (let n = 0; n < 100; n++) {
    ui.applySniffBatch([
      ...Array.from({ length: 10 }, (_, j) => row(n * 10 + j, { revision: 2, protocol: 'SSE' })),
      row(1000 + n, { error: 'offline' }),
    ])
    ui.removePrunedSessions(['s' + n])
  }
  await view.flush(60000)
  assert.equal(view.displaySessions.value.length, 900)
  assert.equal(view.filterCounts.value.HTTPS, 900)
  assert.equal(view.filterCounts.value.error, undefined)
  view.togglePause()
  assert.equal(view.displaySessions.value.length, 1000)
  assert.equal(view.filterCounts.value.SSE, 900)
  assert.equal(view.filterCounts.value.error, 100)
  ui.applySniffBatch([row(1100)])
  view.scope.stop()
  const scope = ui.effectScope()
  t.after(() => scope.stop())
  const next = scope.run(() => ui.useSniffList({
    searchText: ui.ref(''), activeFilter: ui.ref('HTTPS'), tableRef: ui.ref(null),
  }))
  await view.flush()
  assert.equal(view.displaySessions.value.length, 1000)
  assert.equal(next.displaySessions.value.length, 101)
  assert.equal(next.filterCounts.value.all, 1001)
  assert.equal(next.filterCounts.value.error, 100)
})

test('快照起点按首个分页的 revision 校准，翻旧页不吞增量，切换和清空丢弃旧结果', async t => {
  const view = pane(t)
  const initial = ui.snapshotGeneration()
  const rows = Array.from({ length: 1050 }, (_, i) => row(1050 - i))
  const page = (before, limit) => {
    const older = rows.filter(r => !before || r.seq < before)
    const items = older.slice(0, limit)
    return { items, hasMore: older.length > limit, nextBefore: items.at(-1)?.seq, revision: before ? 40 : 15 }
  }
  ui.backend.page = page
  await ui.loadSniffSessionsFromBackend()
  assert.ok(ui.snapshotGeneration() > initial)
  assert.equal(ui.captureRevision.value, 15)
  ui.captureRevision.value = 18
  await ui.loadSniffSessionsFromBackend({ earlier: true })
  assert.equal(ui.captureRevision.value, 18)
  await ui.loadSniffSessionsFromBackend({ all: true })
  assert.equal(ui.captureRevision.value, 15)
  assert.equal(view.filterCounts.value.all, 1050)
  const pending = Promise.withResolvers()
  ui.backend.page = () => pending.promise
  const refreshing = ui.loadSniffSessionsFromBackend()
  for (let i = 20; i < 100; i++) ui.applySniffBatch([row(1, { revision: i, duration: i })])
  ui.applySniffBatch([row(1, { revision: 24, duration: 24 })])
  ui.patchLoadedSniffSession('s1', { dissectStatus: 'parsed' })
  ui.removeSniffSession('s2')
  pending.resolve({ items: [row(1), row(2)], revision: 19 })
  await refreshing
  await view.flush()
  assert.equal(ui.captureRevision.value, 19)
  assert.equal(view.filterCounts.value.all, 1)
  assert.equal(ui.loadedSniffSession('s1').duration, 99)
  assert.equal(ui.loadedSniffSession('s1').dissectStatus, 'parsed')
  const stale = Promise.withResolvers()
  ui.backend.page = () => stale.promise
  const loading = ui.loadSniffSessionsFromBackend()
  ui.clearSniffSessions()
  stale.resolve({ items: [row(1)], revision: 123 })
  await loading
  assert.equal(ui.captureRevision.value, null)
  assert.equal(ui.historyDelta.value, null)
  assert.deepEqual(view.filterCounts.value, { all: 0 })
})

test('连续多批更新、队首淘汰与中途删除的筛选和计数等同于全量计算', async t => {
  const view = pane(t, Array.from({ length: 120 }, (_, i) => row(i)))
  const filters = ['all', 'error', 'HTTP', 'SSE', 'HTTP2', 'JSON', '5xx', 'WebSocket']
  for (let n = 1; n <= 32; n++) {
    if (n % 4 === 1) view.activeFilter.value = filters[Math.floor(n / 4)]
    if (n % 8 === 0) view.searchText.value = n % 16 === 0 ? '' : 'method:post'
    const rows = view.sessions.value
    const changes = Array.from({ length: 12 }, (_, i) => ({
      ...rows[(i * 17 + n * 5) % rows.length],
      protocol: ['MMTLS', 'HTTPS', 'WebSocket', 'SSE'][(n + i) % 4],
      httpVersion: i % 2 ? 'HTTP1' : 'HTTP2',
      contentCategory: i % 3 ? 'JSON' : 'XML',
      statusCode: i % 5 ? 202 : 502,
      statusClass: i % 5 ? '2xx' : '5xx',
      revision: n + 1,
    }))
    ui.applySniffBatch([row(120 + n), ...changes])
    ui.removePrunedSessions([rows[n % 3 === 0 ? 45 : 0].id])
    await view.flush(160)
    const expected = view.sessions.value.filter(r => ui.matchSession(r, view.activeFilter.value, view.searchText.value))
    assert.deepEqual(view.displaySessions.value, expected)
    const counts = { all: 0 }
    for (const r of view.sessions.value) {
      assert.equal(ui.loadedSniffSession(r.id), r)
      const groups = ['all', ui.sessionProtocol(r), r.httpVersion, r.contentCategory, r.statusClass]
      if (r.error || r.statusCode >= 400) groups.push('error')
      for (const key of groups) counts[key] = (counts[key] || 0) + 1
    }
    assert.deepEqual(view.filterCounts.value, counts)
  }
})

// 报告组合函数耗时，模拟定时器跳过节流等待，不含 DOM、IPC，不对机器速度设门槛。
for (const size of [10000, 50000]) {
  test(`增量基准 ${size} 条，协议和组合搜索生效时更新末行`, async t => {
    const rows = Array.from({ length: size }, (_, i) => row(i))
    const view = pane(t, rows, 'HTTPS', 'method:post host:example.test')
    const times = []
    assert.equal(view.displaySessions.value.length, size / 2)
    for (let i = 0; i < 8; i++) {
      const start = performance.now()
      ui.applySniffBatch([row(size - 1, { revision: i + 2, duration: i + 10 })])
      await view.flush()
      times.push(performance.now() - start)
      assert.equal(view.displaySessions.value.at(-1).duration, i + 10)
      assert.equal(view.filterCounts.value.all, size)
    }
    const median = times.slice(1).sort((a, b) => a - b)[3]
    t.diagnostic(`预热一次，随后七次更新中位数 ${median.toFixed(3)} ms`)
  })
}
