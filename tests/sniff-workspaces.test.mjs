import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const ui = await loadModule([
  'composables/sniff/useSniffSync.js',
  'composables/sniff/useSniffWorkspaces.js', 'composables/useSniffSessions.js', 'utils/preferencesStore.js', 'desktop/api.js',
], {
  'desktop/api.js': `
    export { effectScope, nextTick } from 'vue'
    export const mock = {}
    export const LoadPreferences = async () => ''
    export const SavePreferences = async payload => {
      if (mock.failSave) throw new Error('unavailable')
      mock.saved = JSON.parse(payload)
    }
    export const GetCaptureWorkspaceSummaries = keys => mock.read(keys)
    export const GetCaptureSummary = () => { throw new Error('unexpected individual query') }
    export const GetCapturePage = (...args) => mock.page(...args)
    export const GetCaptureChanges = (...args) => mock.changes(...args)
  `,
  'desktop/runtime.js': `
    import { mock } from './api.js'
    export const Events = { On(name, cb) {
      mock[name] = cb
      return () => { delete mock[name] }
    } }
  `,
  'utils/notification.js': 'export const toastError = () => {}',
})

await ui.initPreferences()
const key = seq => ({ id: 'id' + seq, seq, timestamp: '2026-01-01T12:00:00.234567890Z' })
const row = seq => ({
  ...key(seq), url: 'https://example.test/private/' + seq, method: seq % 2 ? 'GET' : 'POST',
  statusCode: seq % 2 ? 200 : 404, contentType: 'application/json', streaming: seq === 1,
})
const group = (name, ...numbers) => ({ name, keys: numbers.map(key) })
const settle = () => new Promise(resolve => setImmediate(resolve))

function start(t, groups = []) {
  ui.clearSniffSessions()
  ui.patchPrefSection('sniffWorkspaces', { groups })
  ui.mock.read = keys => keys.map(item => row(item.seq))
  ui.mock.page = () => ({ items: [], hasMore: false })
  ui.mock.changes = () => ({ reset: true })
  ui.mock.failSave = false
  const scope = ui.effectScope()
  t.after(async () => {
    scope.stop()
    ui.clearSniffSessions()
    ui.mock.failSave = false
    await ui.flushPrefSave()
  })
  return scope.run(() => ui.useSniffWorkspaces())
}

function syncHistory(t) {
  const scope = ui.effectScope()
  const sync = scope.run(() => ui.useSniffSync({ applySessionBatch: ui.applySniffBatch }))
  sync.start(ui.captureRevision.value)
  t.after(() => { sync.stop(); scope.stop() })
  return sync
}

for (const mode of ['跨域通知', '重置校准']) {
  test(mode + '后，工作区只核对受影响的成员，并将 HTTP 200 中途断流从传输中移入异常', async t => {
    t.mock.timers.enable({ apis: ['setTimeout'] })
    const state = start(t, [group('历史', 1, 3)])
    const initial = { ...row(1), host: 'example.test', revision: 1 }
    const other = { ...row(3), host: 'other.test', revision: 1 }
    const terminal = { ...initial, streaming: false, error: 'secret', url: initial.url + '?secret', revision: 2 }
    const cross = mode === '跨域通知'
    ui.mock.page = () => ({ items: cross ? [other] : [initial, other], revision: 1 })
    await ui.loadSniffSessionsFromBackend({ host: cross ? 'other.test' : '' })
    const sync = syncHistory(t)
    await state.open([])
    state.active.value.filter = 'streaming'
    assert.deepEqual(state.exportKeys.value, [key(1)])
    const calls = []
    ui.mock.read = keys => {
      calls.push(keys)
      return [{ ...row(1), streaming: false, failed: true }]
    }
    ui.mock.page = () => ({ items: [terminal, other], revision: 2 })
    if (cross) sync.receive([terminal])
    else sync.observe(2)
    await settle()
    assert.equal(ui.captureRevision.value, 2)
    assert.equal(ui.loadedSniffSession('id1'), cross ? undefined : terminal)
    t.mock.timers.tick(280)
    await settle()
    assert.deepEqual(calls, [[key(1)]])
    assert.equal(state.exportCount.value, 0)
    state.active.value.filter = 'error'
    assert.deepEqual(state.exportKeys.value, [key(1)])
    assert.doesNotMatch(JSON.stringify(state.pageRows.value), /secret/)
  })
}

test('域名外补齐、实时消息和缺席校准复用工作区队列，过期与清空不被旧读取覆盖', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const state = start(t, [group('其他域名', 1, 2)])
  ui.mock.page = () => ({ items: [], revision: 1 })
  await ui.loadSniffSessionsFromBackend({ host: 'other.test' })
  const sync = syncHistory(t)
  await state.open([])
  const reads = []
  const tick = async () => { t.mock.timers.tick(150); await settle() }
  ui.mock.read = keys => {
    reads.push(keys)
    return keys.map(item => row(item.seq))
  }
  ui.mock.changes = () => ({ revision: 2, items: [{ ...row(1), host: 'example.test', revision: 2 }] })
  sync.observe(2)
  await settle()
  sync.receive([{ ...row(1), host: 'example.test', revision: 3 }])
  await tick()
  assert.deepEqual(reads, [[key(1)]])
  assert.deepEqual(ui.sniffSessions.value, [])
  ui.mock.changes = () => ({ revision: 4, removedIds: ['id1'] })
  sync.observe(4)
  await settle()
  await tick()
  assert.deepEqual(state.expired.value, [key(1)])
  assert.equal(reads.length, 1)
  const pending = Promise.withResolvers()
  ui.mock.read = keys => { reads.push(keys); return pending.promise }
  ui.mock.changes = () => ({ reset: true })
  ui.mock.page = () => ({ items: [], revision: 5 })
  sync.observe(5)
  await settle()
  await tick()
  assert.deepEqual(reads.at(-1), [key(1), key(2)])
  assert.deepEqual(state.exportKeys.value, [])
  ui.mock.read = () => []
  sync.stop()
  ui.clearSniffSessions()
  pending.resolve([row(1), row(2)])
  await tick()
  assert.deepEqual(state.expired.value, [key(1), key(2)])
  assert.deepEqual(state.exportKeys.value, [])
  assert.equal(ui.outsideHistoryDelta.value, null)
})

test('名称校验、批量去重、同一会话可分入多组，偏好只写引用和名称', async t => {
  const state = start(t)
  const detail = { ...row(1), requestBody: 'private', headers: { token: 'private' } }
  const source = [detail, row(2)]
  await state.open(source, detail)
  source.push(row(3))
  assert.deepEqual(state.source.value, [key(1), key(2)])
  assert.deepEqual(state.picked.value, key(1))
  assert.ok(state.nameError('  '))
  assert.ok(state.nameError('a'.repeat(49)))
  assert.equal(state.nameError('😀'.repeat(48)), '')
  state.create('  API  ')
  assert.ok(state.nameError(' api '))
  assert.equal(state.add(state.source.value), 2)
  assert.equal(state.add([detail, detail, null, { id: 'bad' }]), 0)
  const api = state.active.value
  api.query = 'private'
  state.create('测试')
  state.rename('api')
  assert.equal(state.active.value.name, '测试')
  state.rename('回归')
  assert.equal(state.add([detail]), 1)
  await settle()
  const saved = ui.mock.saved.sniffWorkspaces
  assert.deepEqual(saved, { groups: [group('API', 1, 2), group('回归', 1)] })
  assert.doesNotMatch(JSON.stringify(saved), /private|headers|statusCode|query|url|method|Body/)
  state.removeGroup()
  assert.equal(state.active.value, api)
  assert.equal(api.query, 'private')
  state.removeGroup()
  assert.equal(state.active.value, null)
  assert.deepEqual(state.exportKeys.value, [])
  assert.equal(source.length, 3)
})

test('工作区跨页批量读摘要，搜索、页码和筛选相互独立，主会话不受移出或删除影响', async t => {
  const keys = Array.from({ length: 1003 }, (_, i) => key(i + 1))
  const state = start(t, [{ name: '大组', keys }, group('小组', 2)])
  ui.applySniffBatch([row(7)])
  const calls = []
  ui.mock.read = refs => {
    calls.push(refs.length)
    return refs.map(item => row(item.seq))
  }
  await state.open([])
  assert.deepEqual(calls, [500, 500, 3])
  assert.equal(state.pageRows.value.length, ui.workspacePageSize)
  const [first, second] = state.groups.value
  first.query = 'eXamPle'
  first.filter = 'error'
  first.page = 2
  first.scroll = 40
  assert.equal(state.filtered.value.length, 501)
  assert.equal(state.exportKeys.value.length, 501)
  assert.deepEqual(state.pageRows.value[0].key, key(102))
  await state.select(second)
  assert.equal(second.query, '')
  assert.equal(second.page, 1)
  assert.deepEqual(state.exportKeys.value, [key(2)])
  state.remove([state.pageRows.value[0].key])
  assert.deepEqual(state.exportKeys.value, [])
  await state.select(first)
  assert.equal(first.page, 2)
  assert.equal(first.scroll, 40)
  assert.equal(first.query, 'eXamPle')
  assert.equal(first.filter, 'error')
  first.query = ''
  first.filter = 'streaming'
  await ui.nextTick()
  assert.equal(first.page, 1)
  assert.deepEqual(state.exportKeys.value, [key(1)])
  state.removeGroup()
  assert.deepEqual(ui.sniffSessions.value, [row(7)])
})

test('同 ID 替换或历史清理仅使旧引用失效，显式加入新会话后可单独清理旧引用', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const state = start(t, [group('保留', 1, 2, 3)])
  const replacement = { ...row(1), timestamp: '2026-02-02T09:00:00Z' }
  ui.mock.read = () => [replacement, { ...row(2), seq: 20 }, row(3)]
  await state.open([], replacement)
  assert.deepEqual(state.expired.value, [key(1), key(2)])
  assert.deepEqual(state.exportKeys.value, [key(3)])
  state.active.value.filter = 'expired'
  assert.deepEqual(state.exportKeys.value, [])
  assert.equal(state.add([replacement]), 1)
  await settle()
  assert.equal(state.expired.value.length, 2)
  state.remove(state.expired.value)
  state.active.value.filter = 'all'
  assert.deepEqual(state.exportKeys.value, [state.picked.value, key(3)])
  ui.mock['sniff-history-pruned']({ data: ['id3'] })
  assert.equal(state.exportCount.value, 0)
  t.mock.timers.tick(250)
  assert.deepEqual(state.expired.value, [key(3)])
  ui.mock.read = () => []
  ui.clearSniffSessions()
  await settle()
  assert.equal(state.expired.value.length, 2)
  assert.deepEqual(state.exportKeys.value, [])
  assert.equal(state.active.value.keys.length, 2)
  state.close()
  assert.equal(ui.mock['sniff-history-pruned'], undefined)
})

test('加载期间切换、取消和失败均不发布部分结果，移除事件不会让已清理引用复活', async t => {
  const keys = Array.from({ length: 501 }, (_, i) => key(i + 1))
  const state = start(t, [{ name: '甲', keys }, group('乙', 9)])
  let resolve
  ui.mock.read = refs => refs.length === 500 ? new Promise(done => { resolve = done }) : [row(9)]
  const reading = state.open([])
  const [first, second] = state.groups.value
  await state.select(second)
  resolve([row(1)])
  await reading
  assert.deepEqual(state.exportKeys.value, [key(9)])
  ui.mock.read = async refs => {
    if (refs.length === 1) throw new Error('unavailable')
    return [row(10)]
  }
  await state.select(first)
  assert.ok(state.error.value)
  assert.deepEqual(state.exportKeys.value, [])
  assert.deepEqual(state.expired.value, [])
  assert.equal(first.keys.length, keys.length)
  ui.mock.read = () => new Promise(done => { resolve = done })
  const pending = state.select(second)
  ui.mock['sniff-history-pruned']({ data: ['id9'] })
  resolve([row(9)])
  await pending
  assert.deepEqual(state.expired.value, [key(9)])
  const replaced = state.refresh()
  ui.applySniffBatch([{ ...row(9), seq: 109 }])
  resolve([row(9)])
  await replaced
  assert.deepEqual(state.exportKeys.value, [])
  assert.deepEqual(state.expired.value, [key(9)])
  const cancelled = state.refresh()
  state.close()
  resolve([row(9)])
  await cancelled
  assert.deepEqual(state.exportKeys.value, [])
  assert.equal(state.loading.value, false)
})

test('偏好恢复时忽略残缺、重名与重复条目，写入失败可重试', async t => {
  const state = start(t, [null, group(' ', 1), { name: 'one', keys: [null, row(2), key(2), { id: 'a' }] }, group('One', 4)])
  await state.open([])
  assert.equal(state.groups.value.length, 1)
  assert.deepEqual(state.active.value.keys, [key(2)])
  ui.mock.failSave = true
  state.rename('two')
  await settle()
  assert.equal(state.saveError.value, true)
  ui.mock.failSave = false
  await state.save()
  assert.equal(state.saveError.value, false)
  assert.deepEqual(ui.mock.saved.sniffWorkspaces.groups, [group('two', 2)])
})

test('传输完成时仅合并更新工作区成员，异常与传输筛选按核实后的新摘要导出', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const state = start(t, [{ name: '大组', keys: Array.from({ length: 1003 }, (_, i) => key(i + 1)) }])
  ui.applySniffBatch([{ ...row(1), revision: 1 }])
  await state.open([])
  state.active.value.filter = 'streaming'
  assert.deepEqual(state.exportKeys.value, [key(1)])
  const calls = []
  const done = { ...row(1), streaming: false, statusCode: 503 }
  ui.mock.read = keys => {
    calls.push(keys)
    return keys.map(item => item.seq === 1 ? done : row(item.seq))
  }
  ui.applySniffBatch([row(2000)])
  t.mock.timers.tick(250)
  assert.deepEqual(calls, [])
  ui.applySniffBatch([{ ...done, revision: 2, url: done.url + '?secret', error: 'secret' }])
  assert.equal(ui.loadedSniffSession('id1').statusCode, 503)
  assert.deepEqual(state.exportKeys.value, [])
  ui.applySniffBatch([{ ...done, revision: 3, url: done.url + '?secret' }, row(3)])
  assert.deepEqual(calls, [])
  t.mock.timers.tick(250)
  await settle()
  assert.deepEqual(calls, [[key(1), key(3)]])
  assert.deepEqual(state.exportKeys.value, [])
  state.active.value.filter = 'error'
  state.active.value.query = '503'
  assert.deepEqual(state.exportKeys.value, [key(1)])
  assert.deepEqual(state.pageRows.value[0].row, done)
})

test('主列表重新校准时缺少的会话先核对原引用，未核实期间不可导出或清理', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const state = start(t, [group('校准', 1, 2)])
  ui.applySniffBatch([row(1), row(2)])
  await state.open([])
  const calls = []
  ui.mock.read = keys => {
    calls.push(keys)
    return [row(1)]
  }
  await ui.loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true })
  assert.equal(ui.historyDelta.value.reconcile, true)
  assert.equal(ui.loadedSniffSession('id1'), undefined)
  assert.deepEqual(state.exportKeys.value, [])
  assert.deepEqual(state.expired.value, [])
  t.mock.timers.tick(250)
  await settle()
  assert.deepEqual(calls, [[key(1), key(2)]])
  assert.deepEqual(state.expired.value, [key(2)])
  assert.deepEqual(state.exportKeys.value, [key(1)])
  ui.historyDelta.value = { ids: new Set(['id2']), removed: true, reconcile: true }
  assert.deepEqual(state.expired.value, [])
  state.remove(state.expired.value)
  assert.equal(state.active.value.keys.length, 2)
  t.mock.timers.tick(250)
  await settle()
  assert.deepEqual(state.expired.value, [key(2)])
})

test('5 万条工作区连续淘汰 30 次只合并投影一次，不向后端逐条补读', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const keys = Array.from({ length: 50_000 }, (_, i) => key(i + 1))
  const state = start(t, [{ name: '大组', keys }])
  await state.open([])
  state.active.value.query = 'example'
  const displayed = state.filtered.value
  assert.equal(state.exportCount.value, 50_000)
  let reads = 0
  ui.mock.read = () => { reads++; return [] }
  for (let i = 1; i <= 30; i++) {
    ui.mock['sniff-history-pruned']({ data: ['id' + i] })
    assert.equal(state.exportCount.value, 0)
    assert.equal(state.filtered.value, displayed)
    assert.deepEqual(state.expired.value, [])
    t.mock.timers.tick(3)
  }
  t.mock.timers.tick(100)
  await settle()
  assert.equal(reads, 0)
  assert.equal(state.expired.value.length, 30)
  assert.equal(state.exportCount.value, 49_970)
  assert.equal(state.filtered.value.length, 49_970)
  ui.historyHost.value = 'other.test'
  const calls = []
  ui.mock.read = refs => { calls.push(refs); return [row(40)] }
  for (let i = 1; i <= 30; i++) {
    ui.applySniffBatch([{ ...row(40), host: 'example.test', revision: i }, row(50_000 + i)])
    t.mock.timers.tick(3)
  }
  assert.deepEqual(calls, [])
  t.mock.timers.tick(100)
  await settle()
  assert.deepEqual(calls, [[key(40)]])
  assert.equal(state.exportCount.value, 49_970)
})

test('在途实时核对遇到新版本、切组、关闭、失败时不会发布旧摘要', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const state = start(t, [group('甲', 1), group('乙', 2)])
  await state.open([])
  let resolve
  const tick = async () => { t.mock.timers.tick(150); await settle() }
  ui.mock.read = () => new Promise(done => { resolve = done })
  ui.applySniffBatch([{ ...row(1), revision: 2 }])
  await tick()
  ui.applySniffBatch([{ ...row(1), revision: 3 }])
  resolve([{ ...row(1), statusCode: 502 }])
  await settle()
  assert.deepEqual(state.exportKeys.value, [])
  assert.deepEqual(state.expired.value, [])
  await tick()
  resolve([{ ...row(1), statusCode: 503, streaming: false }])
  await settle()
  assert.equal(state.pageRows.value[0].row.statusCode, 503)
  ui.applySniffBatch([{ ...row(1), revision: 4 }])
  await tick()
  ui.mock.read = () => [row(2)]
  await state.select(state.groups.value[1])
  resolve([row(1)])
  await settle()
  assert.deepEqual(state.exportKeys.value, [key(2)])
  ui.mock.read = async () => { throw new Error('unavailable') }
  ui.applySniffBatch([{ ...row(2), revision: 5 }])
  await tick()
  assert.ok(state.error.value)
  assert.deepEqual(state.exportKeys.value, [])
  assert.deepEqual(state.expired.value, [])
  ui.mock.read = () => [row(2)]
  await state.refresh()
  ui.mock.read = () => new Promise(done => { resolve = done })
  ui.applySniffBatch([{ ...row(2), revision: 6 }])
  await tick()
  state.close()
  resolve([row(2)])
  await tick()
  assert.deepEqual(state.exportKeys.value, [])
  assert.equal(state.updating.value, false)
})

test('活跃会话连续变化时可导出已确认的静态筛选，切换到未核实范围则立即禁用', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const state = start(t, [group('动态', 1, 2)])
  await state.open([])
  state.active.value.query = '/private/2'
  const reads = []
  ui.mock.read = refs => new Promise(resolve => {
    reads.push(refs)
    setTimeout(() => resolve(refs.map(item => row(item.seq))), 60)
  })
  for (let revision = 1; revision <= 12; revision++) {
    ui.applySniffBatch([{ ...row(1), revision }])
    t.mock.timers.tick(50)
    await settle()
    assert.equal(state.updating.value, true)
    assert.deepEqual(state.exportKeys.value, [key(2)])
    state.active.value.query = ''
    assert.deepEqual(state.exportKeys.value, [])
    state.active.value.filter = 'error'
    assert.deepEqual(state.exportKeys.value, [key(2)])
    state.active.value.filter = 'all'
    state.active.value.query = '/private/2'
  }
  assert.ok(reads.length >= 2)
  assert.ok(reads.every(refs => refs.length === 1 && refs[0].id === 'id1'))
  ui.applySniffBatch([{ ...row(2), revision: 13 }])
  assert.deepEqual(state.exportKeys.value, [])
  ui.mock['sniff-history-pruned']({ data: ['id2'] })
  assert.deepEqual(state.exportKeys.value, [])
  assert.deepEqual(state.expired.value, [])
  state.close()
  t.mock.timers.tick(1000)
  await settle()
  assert.deepEqual(state.exportKeys.value, [])
})

test('静态选区冻结后，迟到的命中不能扩大已交付的导出范围', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const state = start(t, [group('断流', 1, 2, 4)])
  await state.open([])
  state.active.value.filter = 'error'
  const read = Promise.withResolvers()
  ui.mock.read = () => read.promise
  ui.applySniffBatch([{ ...row(1), revision: 2, streaming: false, error: 'unverified' }])
  t.mock.timers.tick(250)
  const frozen = state.exportKeys.value
  assert.deepEqual(frozen, [key(2), key(4)])
  state.active.value.query = '/private/4'
  assert.deepEqual(state.exportKeys.value, [key(4)])
  read.resolve([{ ...row(1), streaming: false, failed: true }])
  await settle()
  state.active.value.query = ''
  assert.deepEqual(state.exportKeys.value, [key(1), key(2), key(4)])
  assert.deepEqual(frozen, [key(2), key(4)])
})
