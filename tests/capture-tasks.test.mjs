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

const running = { id: 'one', phase: 'running', name: '调试', revision: 1, count: 2 }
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
  assert.deepEqual(state.draft.value, { name: '', port: 8890, hostFilter: '', enableMitm: false })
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
  assert.deepEqual(starts.mock.calls[0].arguments[0], { name: '调试', port: 65535, hostFilter: '测试.local.', enableMitm: true })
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
  ui.mock.page = async () => page(2, true)
  await state.loadPage([0, 2])
  await settle()
  assert.deepEqual(state.rows.value, [])
  assert.match(state.notice.value, /无法读取/)
})
