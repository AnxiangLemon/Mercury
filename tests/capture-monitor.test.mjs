import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'
import { monitorSample, monitorView } from '../src/utils/captureMonitor.js'

const sample = (overrides = {}) => monitorSample({
  running: true, epoch: 1, sampleMs: 0, requestCount: 4,
  uploadBytes: 2048, downloadBytes: 512, activeConnections: 2, activeRequests: 3,
  bodyBufferBytes: 0, bodyBufferLimit: 1024, wsQueueBytes: 512, wsQueueLimit: 1024,
  historyLimit: 100, historyCount: 100, sessionLimit: 50000, storeBytes: 1024,
  storeLimit: 2048, databaseBytes: 20480, diskAvailable: 1024 ** 3, persistBodies: false,
  ...overrides,
})

test('按单调采样间隔计算真实吞吐，跨停止、重启或计数回退时不显示伪速率', () => {
  const previous = sample()
  const next = sample({ sampleMs: 2500, requestCount: 7, uploadBytes: 4608, downloadBytes: 1024 })
  const rates = (current, old) => monitorView(current, old).rates.map(([, value]) => value)
  assert.deepEqual(rates(next, previous), ['1 KB/s', '205 B/s', '1.2 条/s'])
  assert.deepEqual(rates(sample({ sampleMs: 2000 }), previous), ['0 B/s', '0 B/s', '0 条/s'])
  for (const old of [undefined, next, sample({ epoch: 2 }), sample({ running: false })]) {
    assert.deepEqual(rates(next, old), Array(3).fill('采样中'))
  }
  assert.equal(rates(next, sample({ requestCount: 8 }))[2], '采样中')
  assert.deepEqual(rates(sample({ running: false, draining: true }), previous), Array(3).fill('—'))
})

test('额度、落盘、数据库和数据盘分开显示，保留上限不代表拒绝写入', () => {
  const normal = monitorView(sample())
  assert.deepEqual(normal.storage.map(g => g.text), ['100 / 50000', '1 KB / 2 KB'])
  assert.deepEqual(normal.pressure.map(g => g.text), ['0 B / 1 KB', '512 B / 1 KB'])
  assert.equal(normal.database, '20 KB')
  assert.equal(normal.available, '1.0 GB')
  assert.match(normal.retention, /最近 100 条.*正文不落盘/)
  assert.deepEqual(normal.warnings, [])
  const warning = monitorView(sample({
    historyLimit: 0, storeFull: true, historyError: true, rejectedCount: 1,
    wsQueueDropped: 2, diskAvailable: 0,
  }))
  assert.match(warning.retention, /未开启自动清理/)
  assert.equal(warning.warnings.length, 5)
  assert.equal(warning.available, '0 B')
})

test('区分历史禁写、正文清理失败与旧版后端的未知状态', () => {
  const view = overrides => monitorView(sample({ historyError: true, persistBodies: true, ...overrides }))
  const memory = view({ historyWritable: false })
  assert.match(memory.warnings.join(''), /仅保留在内存.*退出前请导出/)
  assert.doesNotMatch(memory.retention, /正文落盘/)
  assert.match(memory.retention, /内存/)
  const cleanup = view({ historyWritable: true, persistBodies: false })
  assert.match(cleanup.warnings.join(''), /清理/)
  assert.doesNotMatch(cleanup.warnings.join(''), /仅保留在内存|恢复失败/)
  assert.match(cleanup.retention, /正文不落盘/)
  const legacy = view({})
  assert.match(legacy.retention, /未知/)
  assert.doesNotMatch(legacy.warnings.join(''), /仅保留在内存/)
  assert.match(view({ historyWritable: true, historyError: false }).retention, /正文落盘$/)
})

test('未知、缺失和错误数据不误报为零，不携带后端任意文本', () => {
  const current = sample({
    diskAvailable: null, databaseBytes: -1, historyLimit: 'private', host: 'private',
    activeConnections: 'private', wsQueueBytes: Number.MAX_SAFE_INTEGER + 1, persistBodies: 'private',
  })
  const report = monitorView(current)
  assert.equal(report.database, '未知')
  assert.equal(report.available, '未知')
  assert.equal(report.pressure[1].valid, false)
  assert.match(report.retention, /未知/)
  assert.doesNotMatch(JSON.stringify({ current, report }), /private/)
  assert.deepEqual(monitorView(monitorSample({ running: false })), { unavailable: true })
})

const ui = await loadModule(['composables/useCaptureMonitor.js', 'desktop/api.js'], {
  'desktop/api.js': "export { effectScope, ref } from 'vue'",
})

test('仅可见时轮询，跨关闭重开不并发，失败重置基线，停用释放定时器和监听', async t => {
  const page = new EventTarget()
  page.hidden = false
  const timers = new Map()
  const oldDocument = Object.getOwnPropertyDescriptor(globalThis, 'document')
  Object.defineProperty(globalThis, 'document', { configurable: true, value: page })
  t.after(() => {
    if (oldDocument) Object.defineProperty(globalThis, 'document', oldDocument)
    else delete globalThis.document
  })
  t.mock.method(globalThis, 'setTimeout', (fn, delay) => {
    assert.equal(delay, 2000)
    const id = Symbol()
    timers.set(id, fn)
    return id
  })
  t.mock.method(globalThis, 'clearTimeout', id => timers.delete(id))
  const tick = () => new Promise(resolve => setImmediate(resolve))
  const read = t.mock.fn(() => new Promise((resolve, reject) => pending.push({ resolve, reject })))
  const pending = [], scope = ui.effectScope(), visible = ui.ref(false)
  t.after(() => scope.stop())
  const state = scope.run(() => ui.useCaptureMonitor(visible, { GetCaptureMonitor: read }))
  assert.equal(read.mock.callCount(), 0)
  visible.value = true
  assert.equal(read.mock.callCount(), 1)
  assert.equal(timers.size, 0)
  await state.refresh()
  visible.value = false
  visible.value = true
  assert.equal(read.mock.callCount(), 1)
  pending.shift().resolve(sample())
  await tick()
  assert.equal(state.report.value, null)
  assert.equal(read.mock.callCount(), 2)
  pending.shift().resolve(sample())
  await tick()
  assert.equal(timers.size, 1)
  const poll = timers.values().next().value()
  assert.equal(timers.size, 0)
  pending.shift().reject(Error('private IPC error'))
  await poll
  assert.deepEqual(state.report.value, { unavailable: true })
  assert.equal(state.stamp.value, '')
  const refresh = state.refresh()
  pending.shift().resolve(sample({ sampleMs: 4000 }))
  await refresh
  assert.equal(state.report.value.rates[0][1], '采样中')
  assert.equal(timers.size, 1)
  page.hidden = true
  page.dispatchEvent(new Event('visibilitychange'))
  assert.equal(timers.size, 0)
  assert.equal(state.report.value, null)
  page.hidden = false
  page.dispatchEvent(new Event('visibilitychange'))
  assert.equal(read.mock.callCount(), 5)
  scope.stop()
  pending.shift().resolve(sample())
  await tick()
  page.dispatchEvent(new Event('visibilitychange'))
  assert.equal(read.mock.callCount(), 5)
  assert.equal(state.report.value, null)
  assert.equal(timers.size, 0)
})
