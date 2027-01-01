import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'
import { anonymousHar, filterRows, statistics } from '../src/utils/traffic.js'
import { sniffDiagnosticRecord, sniffSessionKey, sameSniffSession } from '../src/utils/sniffTraffic.js'

const ui = await loadModule(['composables/useSniffDiagnostics.js', 'desktop/api.js'], {
  'desktop/api.js': `
    export { effectScope } from 'vue'
    export const mock = {}
    export const GetCaptureDiagnosticPage = (...args) => mock.read(...args)
  `,
})
const session = (seq, more = {}) => ({
  id:'s'+seq, seq, timestamp:'2026-01-01T01:02:03.123456Z', method:'POST',
  url:'https://private:private@one.example.invalid/path?token=private#private', httpVersion:'HTTP2',
  headers:{ 'X-Test':'private' }, requestBody:'private', error:'private', appName:'private',
  contentType:'text/plain; private', requestSize:1200, responseSize:3, totalSize:1203,
  duration:12, statusCode:200, timings:{ blocked:0, send:1, wait:5, receive:6, firstBody:7 },
  ...more,
})
const page = (seqs, hasMore = false) => ({ items:seqs.map(n => session(n)), hasMore, nextBefore:seqs.at(-1) })
function setup(t) {
  const scope = ui.effectScope()
  t.after(() => scope.stop())
  return scope.run(ui.useSniffDiagnostics)
}

test('only session identity travels between views and the HAR uses response bytes', () => {
  const row = session(4)
  const record = sniffDiagnosticRecord(row)
  const key = sniffSessionKey(record)
  assert.deepEqual(key, { id:'s4', seq:4, timestamp:row.timestamp })
  assert.equal(sameSniffSession(key, row), true)
  assert.equal(sameSniffSession(key, session(4,{ timestamp:'2026-01-01T01:02:03.123457Z' })), false)
  assert.equal(sameSniffSession(key, session(5,{ id:'s4' })), false)
  assert.equal(sameSniffSession(key, null), false)
  assert.equal(record.bytes, 1203)
  assert.equal(record.url, 'https://one.example.invalid/path')
  assert.doesNotMatch(JSON.stringify(record), /private/)
  const report = anonymousHar([record])
  assert.doesNotMatch(JSON.stringify(report), /private|one\.example|path|s4|firstBody/)
  assert.equal(report.log.entries[0].response.content.size, 3)
  assert.equal(report.log.entries[0].timings.wait, 5)
  assert.equal(anonymousHar([{...record, responseBytes:null}]).log.entries[0].response.content.size, -1)
})

test('a pinned historical session can reappear on later pages without duplicate rows', async t => {
  const state = setup(t)
  const pages = [page([1,5,4],true),page([3,2],true),page([1])]
  const calls = []
  ui.mock.read = async (...args) => { calls.push(args); return pages.shift() }
  assert.equal(await state.load({target:sniffSessionKey(session(1))}), 's1')
  await state.load({earlier:true})
  await state.load({earlier:true})
  await state.load({earlier:true})
  assert.deepEqual(calls, [[0,500,'s1'],[4,500,''],[2,500,'']])
  assert.deepEqual(state.records.value.map(row=>row.seq), [1,5,4,3,2])
  assert.equal(state.hasMore.value, false)
  assert.equal(state.notice.value, '')
})

test('failed transfers keep the HTTP status and are counted once without exposing error text', () => {
  const rows = [
    session(1, { error:'', failed:true }),
    session(2, { error:'', failed:false }),
    session(3, { statusCode:503, error:'private' }),
    session(4, { statusCode:0, error:'private' }),
  ].map(sniffDiagnosticRecord)
  assert.deepEqual(filterRows(rows,'','0').map(r=>r.id), ['s1','s3','s4'])
  assert.deepEqual(filterRows(rows,'','2').map(r=>r.id), ['s1','s2'])
  assert.equal(rows[0].status, 200)
  assert.equal(statistics(rows).errors, 3)
  assert.doesNotMatch(JSON.stringify(rows), /private/)
})

test('replaced IDs and invalid cursors do not locate the wrong session or discard a good page', async t => {
  const state = setup(t)
  ui.mock.read = async () => page([5,4],true)
  assert.equal(await state.load({target:sniffSessionKey(session(8,{id:'s4'}))}), undefined)
  assert.match(state.notice.value, /替换/)
  await state.load({earlier:true})
  assert.match(state.notice.value, /失败/)
  assert.deepEqual(state.records.value.map(r=>r.id), ['s5','s4'])
  assert.equal(state.busy.value, false)
  ui.mock.read = async () => { throw Error('private') }
  await state.load()
  assert.doesNotMatch(state.notice.value, /private/)
  assert.equal(state.records.value.length, 2)
})

test('late reads cannot overwrite a refresh or repopulate an inactive diagnostics view', async t => {
  const state = setup(t)
  const pending = []
  ui.mock.read = () => new Promise(resolve => pending.push(resolve))
  const first = state.load({target:sniffSessionKey(session(3))})
  const latest = state.load()
  pending[1](page([7]))
  await latest
  pending[0](page([3]))
  assert.equal(await first, undefined)
  assert.equal(state.records.value[0].seq, 7)
  const last = state.load()
  state.clear()
  pending[2](page([2]))
  await last
  assert.deepEqual(state.records.value, [])
  assert.equal(state.busy.value, false)
})
