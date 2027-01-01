import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const ui = await loadModule(['composables/sniff/useCaptureTasks.js', 'desktop/api.js'], {
  'desktop/api.js': `
    export { effectScope } from 'vue'
    export const mock = {}
    export const ListCaptureTasks = () => mock.list()
    export const StartCaptureTask = options => mock.start(options)
    export const StopCaptureTask = id => mock.stop(id)
    export const DeleteCaptureTask = id => mock.remove(id)
    export const GetCaptureTaskPage = (...args) => mock.page(...args)
    export const GetCaptureTaskPreview = (...args) => mock.preview(...args)
  `,
})

const defaults = { durationSeconds: 300, maxSessions: 1000, cleanupSeconds: 1800 }
const running = { ...defaults, id: 'one', phase: 'running', name: '调试', revision: 1, count: 2 }
const finished = { ...running, id: 'two', phase: 'finished', reason: 'manual' }
const page = (seq, hasMore = false) => ({
  items: [{
    seq, id: 's' + seq, method: 'GET', url: 'https://private:private@example.test/path?private#private',
    statusCode: 200, protocol: 'WebSocket', wsMessageCount: 5, error: 'private', responseBody: 'private',
  }],
  hasMore, nextBefore: seq,
})
const settle = () => new Promise(resolve => setImmediate(resolve))

async function setup(t, list = []) {
  const scope = ui.effectScope()
  t.after(() => scope.stop())
  const state = scope.run(ui.useCaptureTasks)
  Object.assign(ui.mock, {
    list: async () => [...list],
    start: async options => {
      list.unshift({ ...running, ...options })
      return list[0]
    },
    stop: async id => {
      list.splice(0, 1, { ...finished, id })
      return true
    },
    remove: async id => { list.splice(list.findIndex(task => task.id === id), 1); return true },
    page: async () => page(2),
    preview: async () => ({ request: 'input', response: 'output', responseTruncated: true }),
  })
  await state.setVisible(true)
  await state.setOpen(true)
  return state
}

test('opening never starts capture, validates an explicit opt-in and sends only task options', async t => {
  const state = await setup(t)
  assert.deepEqual(state.draft.value, { ...defaults, name: '', port: 8890, hostFilter: '', enableMitm: false })
  const starts = t.mock.method(ui.mock, 'start')
  for (const invalid of [
    { name: ' ' }, { name: '试'.repeat(61) }, { enableMitm: true },
    ...['0', '65536', '1.2', '3e2', ''].map(port => ({ port })),
    ...['example.test:88', 'https://host', '*', 'a/b', 'user@host', 'a b', '[::1]:80'].map(hostFilter => ({ hostFilter })),
  ]) {
    Object.assign(state.draft.value, ui.newCaptureTask(), { name: '测试' }, invalid)
    await state.start(false)
    assert.ok(state.notice.value)
  }
  assert.equal(starts.mock.callCount(), 0)
  Object.assign(state.draft.value, { name: ' 调试 ', port: '65535', hostFilter: ' 测试.local. ', enableMitm: true, extra: 123 })
  await Promise.all([state.start(true), state.start(true)])
  assert.equal(starts.mock.callCount(), 1)
  assert.deepEqual(starts.mock.calls[0].arguments[0], { ...defaults, name: '调试', port: 65535, hostFilter: '测试.local.', enableMitm: true })
  assert.equal(state.selected.value.id, 'one')
  await state.setOpen(false)
  assert.deepEqual(state.rows.value, [])
  assert.equal(state.active.value.id, 'one')
  await state.stop()
  await state.setOpen(true)
  assert.equal(state.selected.value.reason, 'manual')
  await state.remove('one')
  assert.deepEqual(state.tasks.value, [])
  assert.equal(state.draft.value.enableMitm, false)
})

test('pages are task-local, sanitized and revision-aware, and never fetch a preview implicitly', async t => {
  const list = [running, finished]
  const state = await setup(t, list)
  const previews = t.mock.method(ui.mock, 'preview')
  const pages = t.mock.method(ui.mock, 'page', async (id, before) => before ? page(1) : page(2, true))
  await state.refresh()
  assert.equal(pages.mock.callCount(), 0)
  list[0] = { ...running, revision: 2 }
  await state.refresh()
  assert.equal(state.rows.value[0].transport, 'WebSocket')
  assert.equal(state.rows.value[0].wsMessageCount, 5)
  assert.doesNotMatch(JSON.stringify(state.rows.value), /private/)
  await state.loadPage([0, state.nextBefore.value])
  assert.equal(state.rows.value[0].seq, 1)
  await state.select('two')
  assert.deepEqual(state.cursors.value, [0])
  assert.deepEqual(pages.mock.calls.map(call => call.arguments), [['one', 0, 100], ['one', 2, 100], ['two', 0, 100]])
  await state.showPreview(state.rows.value[0])
  assert.equal(previews.mock.callCount(), 0)
  await state.select('one')
  await state.showPreview(state.rows.value[0])
  assert.deepEqual(previews.mock.calls[0].arguments, ['one', 's2'])
  assert.equal(state.preview.value.response, 'output')
  await state.stop()
  assert.equal(state.preview.value, null)
  assert.equal(state.selected.value.phase, 'finished')
})

test('late previews and pages cannot cross a selection, stop, dialog close or page deactivation', async t => {
  const state = await setup(t, [running, finished])
  const pending = Promise.withResolvers()
  ui.mock.page = (id, before) => before ? pending.promise : page(1)
  const latePage = state.loadPage([0, 2])
  await state.select('two')
  pending.resolve(page(99))
  await latePage
  assert.equal(state.rows.value[0].seq, 1)
  for (const abandon of [() => state.select('two'), () => state.setOpen(false), () => state.setVisible(false), () => state.stop()]) {
    await state.setVisible(true)
    await state.setOpen(true)
    const delayed = Promise.withResolvers()
    ui.mock.preview = () => delayed.promise
    const read = state.showPreview(state.rows.value[0])
    assert.equal(state.previewBusy.value, true)
    await abandon()
    delayed.resolve({ request: 'private' })
    await read
    assert.equal(state.preview.value, null)
    assert.equal(state.previewBusy.value, false)
  }
})

test('status refreshes serialize, and stale lists cannot undo a stop or restart polling when hidden', async t => {
  const state = await setup(t, [running])
  const delayed = Promise.withResolvers()
  const list = t.mock.method(ui.mock, 'list', async () => [{ ...finished, id: 'one' }])
  list.mock.mockImplementationOnce(() => delayed.promise)
  const first = state.refresh()
  state.refresh()
  const stopped = state.stop()
  assert.equal(list.mock.callCount(), 1)
  delayed.resolve([running])
  await Promise.all([first, stopped])
  assert.equal(list.mock.callCount(), 2)
  assert.equal(state.active.value, undefined)
  assert.equal(state.selected.value.phase, 'finished')
  state.setVisible(false)
  await state.refresh()
  assert.equal(list.mock.callCount(), 2)
  assert.deepEqual(state.rows.value, [])
})

test('on status or cursor failure the panel discards temporary text and does not expose backend errors', async t => {
  const state = await setup(t, [running])
  await state.showPreview(state.rows.value[0])
  ui.mock.list = async () => { throw Error('private') }
  await state.refresh()
  assert.equal(state.preview.value, null)
  assert.doesNotMatch(state.listError.value, /private/)
  ui.mock.list = async () => [running]
  await state.refresh()
  ui.mock.page = async () => page(2, true)
  await state.loadPage([0, 2])
  await settle()
  assert.deepEqual(state.rows.value, [])
  assert.match(state.notice.value, /无法读取/)
})

test('task limits accept whole seconds, including zero retention, and enforce both bounds', async t => {
  const state = await setup(t)
  const starts = t.mock.method(ui.mock, 'start')
  for (const invalid of [
    ...[0, 86401, 1.5, ''].map(durationSeconds => ({ durationSeconds })),
    ...[0, 5001, '2e2', '1.5'].map(maxSessions => ({ maxSessions })),
    ...[-1, 86401, '0.5', ' '].map(cleanupSeconds => ({ cleanupSeconds })),
  ]) {
    Object.assign(state.draft.value, defaults, { name: '测试' }, invalid)
    await state.start(false)
    assert.match(state.notice.value, /整数/)
  }
  assert.equal(starts.mock.callCount(), 0)
  Object.assign(state.draft.value, { durationSeconds: '86400', maxSessions: '5000', cleanupSeconds: '0' })
  await state.start(false)
  assert.deepEqual(starts.mock.calls[0].arguments[0], {
    ...ui.newCaptureTask(), name: '测试', durationSeconds: 86400, maxSessions: 5000, cleanupSeconds: 0,
  })
})

const after = ms => new Date(Date.now() + ms).toISOString()
function clock(t) {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: Date.UTC(2026, 0, 1) })
  return async ms => {
    t.mock.timers.tick(ms)
    await settle()
  }
}

test('the expiry hides previews even while status is delayed and rejects late text without stopping twice', async t => {
  const advance = clock(t)
  const expiresAt = after(1500)
  assert.equal(ui.taskCountdown(expiresAt, Date.now()), '00:02')
  assert.equal(ui.taskCountdown(after(86400000), Date.now()), '24:00:00')
  const state = await setup(t, [{ ...running, expiresAt }])
  const delayed = Promise.withResolvers()
  const list = t.mock.method(ui.mock, 'list', () => delayed.promise)
  const stop = t.mock.method(ui.mock, 'stop')
  const previews = t.mock.method(ui.mock, 'preview')
  await state.showPreview(state.rows.value[0])
  assert.equal(state.preview.value.response, 'output')
  await advance(1000)
  assert.equal(list.mock.callCount(), 1)
  assert.equal(ui.taskCountdown(expiresAt, state.now.value), '00:01')
  await advance(500)
  assert.equal(state.preview.value, null)
  assert.equal(state.canPreview.value, false)
  await state.showPreview(state.rows.value[0])
  assert.equal(previews.mock.callCount(), 1)
  delayed.resolve([{ ...finished, id: 'one', reason: 'timeout', cleanupAt: after(5000) }])
  await settle()
  assert.equal(state.selected.value.reason, 'timeout')
  await advance(2000)
  assert.equal(list.mock.callCount(), 1)
  assert.equal(stop.mock.callCount(), 0)
})

test('completed summaries expire locally without polling, invalidating a pending page but preserving other tasks', async t => {
  const advance = clock(t)
  const state = await setup(t, [
    { ...finished, cleanupAt: after(900) },
    { ...finished, id: 'other', cleanupAt: after(9000) },
  ])
  const delayed = Promise.withResolvers()
  const lists = t.mock.method(ui.mock, 'list')
  ui.mock.page = () => delayed.promise
  const latePage = state.loadPage([0, 2])
  await advance(900)
  assert.equal(state.selected.value, undefined)
  assert.deepEqual(state.tasks.value.map(task => task.id), ['other'])
  delayed.resolve(page(99))
  await latePage
  assert.deepEqual(state.rows.value, [])
  assert.equal(lists.mock.callCount(), 0)
  await state.refresh()
  assert.deepEqual(state.tasks.value.map(task => task.id), ['other'])
  assert.equal(state.selected.value, undefined)
})

test('a full quota and zero retention clear the panel, including a late preview, without deleting other summaries', async t => {
  const list = [{ ...running, cleanupSeconds: 0, maxSessions: 3 }, finished]
  const state = await setup(t, list)
  const pending = Promise.withResolvers()
  ui.mock.preview = () => pending.promise
  const read = state.showPreview(state.rows.value[0])
  list[0] = { ...list[0], count: 3 }
  await state.refresh()
  assert.equal(state.canPreview.value, false)
  assert.deepEqual(state.rows.value, [])
  pending.resolve({ request: 'private' })
  await read
  assert.equal(state.preview.value, null)
  list.shift()
  await state.refresh()
  assert.equal(state.selected.value, undefined)
  assert.deepEqual(state.tasks.value, [finished])
  await state.select('two')
  assert.equal(state.rows.value[0].seq, 2)
})

test('a closed dialog polls only active status and reactivation reconciles server-side cleanup', async t => {
  const advance = clock(t)
  const list = [{ ...running, expiresAt: after(1000) }]
  const state = await setup(t, list)
  const lists = t.mock.method(ui.mock, 'list')
  const pages = t.mock.method(ui.mock, 'page')
  await state.setOpen(false)
  list[0] = { ...finished, id: 'one', reason: 'limit', cleanupAt: after(2000) }
  await advance(1000)
  assert.equal(state.active.value, undefined)
  assert.deepEqual(state.tasks.value, [])
  assert.equal(lists.mock.callCount(), 1)
  assert.equal(pages.mock.callCount(), 0)
  await state.setVisible(false)
  list.length = 0
  await advance(9000)
  assert.equal(lists.mock.callCount(), 1)
  await state.setVisible(true)
  assert.deepEqual(state.tasks.value, [])
  assert.equal(pages.mock.callCount(), 0)
})

test('a failed read of an already removed task refreshes only the list and clears stale rows', async t => {
  const list = [finished, { ...finished, id: 'other' }]
  const state = await setup(t, list)
  list.shift()
  ui.mock.page = async () => { throw Error('private') }
  await state.loadPage()
  await settle()
  assert.equal(state.selected.value, undefined)
  assert.equal(state.cleared.value, true)
  assert.deepEqual(state.tasks.value, list)
  assert.deepEqual(state.rows.value, [])
})

for (const end of ['manual', 'timeout', 'stopping']) {
  test(end + ' cannot keep a URL or restore a pending page if status stays unavailable', async t => {
    const advance = clock(t)
    const list = [{ ...running, expiresAt: after(end === 'timeout' ? 1500 : 300000), cleanupSeconds: 1 }, finished]
    const state = await setup(t, list)
    assert.equal(state.rows.value[0].url, 'https://example.test/path')
    const stop = t.mock.method(ui.mock, 'stop')
    const delayed = Promise.withResolvers()
    const pages = t.mock.method(ui.mock, 'page', () => delayed.promise)
    const pending = state.loadPage([0, 2])
    if (end === 'stopping') {
      list[0] = { ...list[0], phase: 'stopping' }
      await state.refresh()
    }
    ui.mock.list = async () => { throw Error('unavailable') }
    if (end === 'manual') await state.stop()
    await advance(8000)
    assert.deepEqual(state.rows.value, [])
    assert.equal(state.pageBusy.value, false)
    delayed.resolve(page(99))
    await pending
    await state.loadPage()
    assert.equal(pages.mock.callCount(), 1)
    assert.deepEqual(state.rows.value, [])
    assert.equal(stop.mock.callCount(), end === 'manual' ? 1 : 0)
    assert.ok(state.tasks.value.some(task => task.id === 'two'))
    if (end === 'manual') {
      assert.equal(state.active.value, undefined)
      assert.equal(state.selected.value, undefined)
    }
  })
}

test('manual stop drops the running page, then uses the actual cleanup deadline when status recovers', async t => {
  const advance = clock(t)
  const state = await setup(t, [{ ...running, cleanupSeconds: 20 }])
  const pages = t.mock.method(ui.mock, 'page', async () => page(3))
  ui.mock.list = async () => { throw Error('unavailable') }
  await state.stop()
  assert.deepEqual(state.rows.value, [])
  assert.equal(state.canReadPage.value, false)
  await state.select('one')
  assert.equal(pages.mock.callCount(), 0)
  const cleanupAt = after(2500)
  ui.mock.list = async () => [{ ...finished, id: 'one', cleanupAt }]
  await advance(1000)
  assert.equal(state.selected.value.cleanupAt, cleanupAt)
  assert.equal(state.canReadPage.value, true)
  assert.equal(state.rows.value[0].seq, 3)
  assert.equal(pages.mock.callCount(), 1)
  await advance(1500)
  assert.equal(state.selected.value, undefined)
  assert.deepEqual(state.rows.value, [])
})

test('the local clock can hide stale rows without releasing a running listener or issuing start/stop calls', async t => {
  const advance = clock(t)
  const before = Date.now()
  const task = { ...running, expiresAt: after(3000), cleanupSeconds: 1 }
  const state = await setup(t, [task])
  const pages = t.mock.method(ui.mock, 'page', async () => page(3))
  const starts = t.mock.method(ui.mock, 'start')
  const stops = t.mock.method(ui.mock, 'stop')
  await advance(8000)
  assert.deepEqual(state.rows.value, [])
  assert.equal(state.active.value.id, task.id)
  Object.assign(state.draft.value, { name: '新任务' })
  await state.start(false)
  assert.equal(starts.mock.callCount(), 0)
  assert.equal(stops.mock.callCount(), 0)
  assert.equal(pages.mock.callCount(), 0)
  t.mock.timers.setTime(before + 1000)
  await state.refresh()
  assert.equal(state.canPreview.value, true)
  assert.equal(state.rows.value[0].seq, 3)
  assert.equal(pages.mock.callCount(), 1)
})

test('a task removed between polls loses cached and pending reads when the list becomes unavailable', async t => {
  const advance = clock(t)
  const task = { ...running, count: 1, maxSessions: 2, cleanupSeconds: 0, expiresAt: after(300000) }
  const state = await setup(t, [task])
  const row = state.rows.value[0]
  assert.equal(row.url, 'https://example.test/path')
  const pendingPage = Promise.withResolvers()
  const pendingPreview = Promise.withResolvers()
  const pages = t.mock.method(ui.mock, 'page', () => pendingPage.promise)
  const previews = t.mock.method(ui.mock, 'preview', () => pendingPreview.promise)
  const starts = t.mock.method(ui.mock, 'start')
  const reading = state.loadPage()
  const previewing = state.showPreview(row)
  ui.mock.list = async () => { throw Error('unavailable') }
  await advance(8000)
  assert.equal(state.canReadPage.value, false)
  assert.equal(state.canPreview.value, false)
  assert.deepEqual(state.rows.value, [])
  assert.equal(state.pageBusy.value, false)
  assert.equal(state.previewBusy.value, false)
  pendingPage.resolve(page(99))
  pendingPreview.resolve({ response: 'private' })
  await Promise.all([reading, previewing])
  await state.select(task.id)
  await state.loadPage()
  await state.showPreview(row)
  assert.deepEqual(state.rows.value, [])
  assert.equal(state.preview.value, null)
  assert.equal(pages.mock.callCount(), 1)
  assert.equal(previews.mock.callCount(), 1)
  assert.equal(state.active.value.id, task.id)
  state.draft.value.name = '新任务'
  await state.start(false)
  assert.equal(starts.mock.callCount(), 0)
  ui.mock.list = async () => []
  await advance(1000)
  assert.equal(state.active.value, undefined)
  assert.equal(state.selected.value, undefined)
  assert.deepEqual(state.rows.value, [])
})

test('a failed emergency stop preserves the listener and a recovered poll rereads even the same revision', async t => {
  const advance = clock(t)
  const state = await setup(t, [running])
  const pages = t.mock.method(ui.mock, 'page', async () => page(5))
  const stops = t.mock.method(ui.mock, 'stop', async () => { throw Error('unavailable') })
  ui.mock.list = async () => { throw Error('unavailable') }
  await advance(1000)
  await state.stop()
  assert.deepEqual(stops.mock.calls[0].arguments, [running.id])
  assert.equal(state.active.value.id, running.id)
  assert.equal(state.canReadPage.value, false)
  assert.deepEqual(state.rows.value, [])
  ui.mock.list = async () => [{ ...running }]
  await advance(1000)
  assert.equal(state.canPreview.value, true)
  assert.equal(state.canReadPage.value, true)
  assert.equal(state.rows.value[0].seq, 5)
  await advance(1000)
  assert.equal(pages.mock.callCount(), 1)
  assert.equal(stops.mock.callCount(), 1)
})

test('a list failure leaves confirmed summaries readable only until their known cleanup time', async t => {
  const advance = clock(t)
  const state = await setup(t, [running, { ...finished, cleanupAt: after(3000) }])
  await state.select(finished.id)
  const rows = state.rows.value
  ui.mock.list = async () => { throw Error('unavailable') }
  await advance(1000)
  assert.equal(state.canReadPage.value, true)
  assert.equal(state.rows.value, rows)
  await state.select(running.id)
  assert.deepEqual(state.rows.value, [])
  await state.select(finished.id)
  assert.equal(state.rows.value[0].seq, 2)
  await advance(2000)
  assert.equal(state.selected.value, undefined)
  assert.deepEqual(state.rows.value, [])
  assert.equal(state.active.value.id, running.id)
})
