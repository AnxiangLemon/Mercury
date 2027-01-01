import test from 'node:test'
import assert from 'node:assert/strict'
import { sniffTrafficRecord, compareSniffDetails } from '../src/utils/sniffTraffic.js'
import { compareMetrics } from '../src/utils/traffic.js'
import { loadModule } from './load-module.mjs'

const row = (seq, extra) => ({
  id: 's' + seq, seq, timestamp: '2026-01-01T01:02:03Z', host: 'example.test', method: 'GET',
  url: 'https://private:private@example.test/path/' + seq + '?q=private#private',
  statusCode: 200, httpVersion: 'HTTP2', duration: 10, requestSize: 2, responseSize: 5,
  contentType: 'application/json; boundary=private', ...extra,
})

test('Sniff 转诊断仅携带标准耗时，收发合计不冒充响应大小，未测量保留为空', () => {
  const phases = { blocked: 1, dns: 0, connect: 5, ssl: 4, send: 1, wait: 2, receive: 1 }
  const a = sniffTrafficRecord(row(1, { timings: { ...phases, firstBody: 7, reused: true } }))
  const b = sniffTrafficRecord(row(2, { duration: -1, timings: { wait: -1, connect: null }, responseSize: undefined }))
  assert.deepEqual(a.phases, phases)
  assert.equal(a.bytes, 7)
  assert.equal(a.protocol, 'HTTP/2.0')
  assert.equal(a.url, 'https://example.test/path/1')
  assert.equal(a.contentType, 'application/json')
  assert.doesNotMatch(JSON.stringify(a), /private/)
  assert.deepEqual(b.phases, {})
  assert.equal(b.ms, null)
  assert.equal(b.bytes, null)
  assert.equal(sniffTrafficRecord({ totalSize: 0 }).bytes, 0)
  assert.equal(compareMetrics(a, b).at(-1).name, '响应大小')
  assert.equal(compareMetrics(a, b, false, { totalBytes: true }).at(-1).name, '收发合计')
  assert.equal(compareMetrics(a, b).find(item => item.key === 'connect').delta, null)
})

test('直接对比显示两端大小、首个不同字节和头字段增删，不保留任何原值', () => {
  const a = row(1, {
    headers: { Cookie: 'private1', Authorization: 'private2', Accept: 'private3' },
    requestBodyHex: '000f', responseBody: 'private\nA', responseBodyLazy: true,
  })
  const b = row(2, {
    headers: { cookie: 'private4', 'X-New': 'private5', ACCEPT: 'private3' },
    requestBodyHex: '000e', responseBody: 'private\nB', responseBodyLazy: true,
    method: 'POST', statusCode: 404, requestSize: 3, responseSize: 1, duration: 0,
  })
  const result = compareSniffDetails(a, b)
  assert.deepEqual(result.sections[0].headers.changes, [
    { name: 'cookie', kind: 'changed' }, { name: 'authorization', kind: 'removed' }, { name: 'x-new', kind: 'added' },
  ])
  assert.equal(result.sections[0].body, '第 2 个字节不同')
  assert.equal(result.sections[1].body, '文本预览第 2 行不同')
  assert.doesNotMatch(JSON.stringify(result), /private|000f|000e/)
  assert.equal(result.rows[1].method, 'POST')
  assert.equal(result.rows[1].status, 404)
  const metrics = compareMetrics(...result.rows, false, { capture: true })
  assert.deepEqual(metrics.map(m => [m.key, m.delta]), [['ms', -10], ['requestBytes', 1], ['responseBytes', -4], ['bytes', -3]])
})

test('大正文和流式会话只说明预览范围，二进制缺失不误判，头变化列表有界', () => {
  const large = 'x'.repeat(65536)
  const headers = Object.fromEntries(Array.from({ length: 20 }, (_, i) => ['X-' + i, 'private']))
  const a = row(1, { headers, responseBody: large + 'A', requestBodyHex: '01', requestBodyTruncated: true })
  const b = row(2, { responseBody: large + 'B', requestBodyHex: '01' })
  const [request, response] = compareSniffDetails(a, b).sections
  assert.equal(request.headers.changes.length, 16)
  assert.equal(request.headers.omitted, 4)
  assert.equal(request.body, '仅预览范围一致')
  assert.equal(compareSniffDetails(a, { ...b, requestBodyHex: '01ff' }).sections[0].body, '仅预览范围一致')
  assert.equal(response.body, '仅预览范围一致')
  assert.equal(compareSniffDetails(a, { ...b, responseBodyBinary: true }).sections[1].body, '无可比预览')
  const stream = row(3, { streaming: true, responseBodyHex: '01' })
  assert.equal(compareSniffDetails(stream, stream).sections[1].body, '仅预览范围一致')
})

const ui = await loadModule(['composables/sniff/useSniffCompare.js', 'composables/useSniffSessions.js', 'desktop/api.js'], {
  'desktop/api.js': `
    export { effectScope } from 'vue'
    export const mock = {}
    export const GetCapturePage = (...args) => mock.page(...args)
    export const GetCaptureSummary = id => ({ id })
    export const GetCaptureDetail = (...args) => mock.detail(...args)
  `,
  'utils/notification.js': 'export const toastError = () => {}, toastWarning = () => {}',
})

function start(t) {
  ui.clearSniffSessions()
  ui.applySniffBatch([row(1), row(2), row(3)])
  const scope = ui.effectScope()
  t.after(() => { scope.stop(); ui.clearSniffSessions() })
  const state = scope.run(() => ui.useSniffCompare())
  state.toggleComparison()
  return state
}

test('跨页基准不依赖可见位置，交换后保留新基准，删除及清空立即取消对比', async t => {
  const state = start(t)
  const reads = []
  ui.mock.detail = (id, frames) => { reads.push([id, frames]); return row(Number(id[1])) }
  await state.pickComparison(row(1), 1)
  assert.deepEqual(reads, [])
  ui.mock.page = () => ({ items: [row(2), row(3)], hasMore: false })
  await ui.loadSniffSessionsFromBackend({ host: 'other.test' })
  await state.pickComparison(row(2), 2)
  assert.deepEqual(reads, [['s1', false], ['s2', false]])
  assert.deepEqual(state.comparison.value.rows.map(r => r.id), ['s1', 's2'])
  state.swapBaseline()
  state.closeComparison()
  assert.equal(state.baseline.value.id, 's2')
  await state.pickComparison(row(3), 3)
  ui.removePrunedSessions(['s3'])
  assert.equal(state.comparison.value, null)
  assert.equal(state.baseline.value.id, 's2')
  ui.removeSniffSession('s2')
  assert.equal(state.baseline.value, null)
  await state.pickComparison(row(1), 1)
  ui.clearSniffSessions()
  assert.equal(state.baseline.value, null)
})

test('取消、清空或退出后旧读取不复活，已过期和复用 ID 的记录不能参与对比', async t => {
  const state = start(t)
  for (const cancel of [state.closeComparison, ui.clearSniffSessions, state.toggleComparison]) {
    let resolve
    ui.mock.detail = id => id === 's1' ? row(1) : new Promise(done => { resolve = done })
    state.resetBaseline()
    await state.pickComparison(row(1), 1)
    const reading = state.pickComparison(row(2), 2)
    cancel()
    resolve(row(2))
    await reading
    assert.equal(state.compareTarget.value, null)
    assert.equal(state.comparison.value, null)
  }
  assert.equal(state.compareMode.value, false)
  state.toggleComparison()
  await state.pickComparison(row(1), 1)
  ui.mock.detail = id => id === 's1' ? row(1) : Promise.reject(new Error('expired'))
  await state.pickComparison(row(2), 2)
  assert.equal(state.baseline.value.id, 's1')
  assert.equal(state.comparison.value, null)
  ui.mock.detail = id => id === 's1' ? row(1, { seq: 99 }) : row(2)
  await state.pickComparison(row(2), 2)
  assert.equal(state.baseline.value, null)
  assert.equal(state.comparison.value, null)
})
