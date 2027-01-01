import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const ui = await loadModule([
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
    export const GetCapturePage = async () => ({ items: [], hasMore: false })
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
