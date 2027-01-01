import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const {
  effectScope, ref, nextTick, useSseEvents,
  createSseReader, appendSseEvents, sseTimelineRows, meanSseGap,
} = await loadModule([
  'composables/sniff/useSseEvents.js', 'utils/sseTimeline.js', 'desktop/api.js',
], {
  'desktop/api.js': "export { effectScope, ref, nextTick } from 'vue'",
})

const flush = async () => { await nextTick(); await Promise.resolve() }
const chunk = (data, total, sseStats) => ({ data, total, byteOffset: total, eof: true, sseStats })

function setup(t, row, read, visible = ref(true)) {
  const scope = effectScope()
  t.after(() => scope.stop())
  const selected = ref(row)
  const view = scope.run(() => useSseEvents({
    selected, visible, running: ref(true), read,
  }))
  return { selected, ...view }
}

test('SSE 分块 CRLF、裸 CR、空 data、多行、控制字段和未完成尾部按真实事件序号对齐', () => {
  const reader = createSseReader()
  const wire = '\uFEFF: ping\r\n\r\nid: ctrl\r\rdata\r\n\r\nevent: note\nid: x\ndata:  你好\ndata: two\n\ndata: tail'
  for (const c of wire) appendSseEvents(reader, c, false)
  assert.equal(reader.count, 2)
  assert.equal(reader.rows.length, 3)
  appendSseEvents(reader, '', true)
  const stats = {
    eventCount: 2, timeline: [0, 0], firstEventMs: 0, lastEventMs: 0,
    maxGapMs: 0, maxGapEvent: 2,
  }
  const rows = sseTimelineRows(reader, stats)
  assert.deepEqual(rows.map(x => x.number), [null, 1, 2, null])
  assert.equal(rows[1].at, 0)
  assert.equal(rows[1].data, '')
  assert.equal(rows[2].gap, 0)
  assert.equal(rows[2].event, 'note')
  assert.equal(rows[2].data, ' 你好\ntwo')
  assert.equal(rows[3].partial, true)
  assert.equal(meanSseGap(stats), 0)
  assert.equal(meanSseGap({ eventCount: 1 }), null)
  assert.equal(meanSseGap({ eventCount: 3, firstEventMs: 3, lastEventMs: 10 }), 3.5)
})

test('SSE 阅读暂停不追读，恢复从旧偏移补齐，代理仍运行时会话结束也显示尾部', async t => {
  const offsets = []
  const view = setup(t, { id: 'a', streaming: true, responseSize: 9 }, async (_id, _part, _index, offset) => {
    offsets.push(offset)
    if (!offset) return chunk('data: a\n\n', 9, { eventCount: 1, timeline: [0] })
    return chunk('data: b\n\ndata: c', 25, { eventCount: 2, timeline: [0, 37], maxGapMs: 37, maxGapEvent: 2 })
  })
  await flush()
  assert.equal(view.sseCount.value, 1)
  view.ssePaused.value = true
  view.selected.value.responseSize = 25
  view.selected.value.streaming = false
  await flush()
  assert.deepEqual(offsets, [0])
  assert.equal(view.sseStats.value.eventCount, 1)
  view.ssePaused.value = false
  await flush()
  assert.deepEqual(offsets, [0, 9])
  assert.equal(view.sseCount.value, 2)
  assert.equal(view.sseEvents.value[1].gap, 37)
  assert.equal(view.sseEvents.value[2].partial, true)
})

test('SSE 首读在途时收到终态，旧快照尾部要与后续分块合并后再派发', async t => {
  let release
  const first = new Promise(resolve => { release = resolve })
  const offsets = []
  const view = setup(t, { id: 'x', streaming: true, responseSize: 8 }, (_id, _part, _index, offset) => {
    offsets.push(offset)
    return offset ? chunk('u\n\n', 11, { eventCount: 1, timeline: [51] }) : first
  })
  view.selected.value = { ...view.selected.value, streaming: false, responseSize: 11 }
  await flush()
  release(chunk('data: yo', 8, { eventCount: 0, timeline: [] }))
  await flush()
  assert.deepEqual(offsets, [0, 8])
  assert.equal(view.sseEvents.value.length, 1)
  const [row] = view.sseEvents.value
  assert.equal(row.number, 1)
  assert.equal(row.data, 'you')
  assert.equal(row.at, 51)
  assert.equal(row.partial, false)
})

test('SSE 在途暂停保留读取位置，继续时重读并保留真正未完成的尾部', async t => {
  let release
  const first = new Promise(resolve => { release = resolve })
  const offsets = []
  const view = setup(t, { id: 'paused', streaming: true, responseSize: 8 }, (_id, _part, _index, offset) => {
    offsets.push(offset)
    return offsets.length === 1 ? first : chunk('data: you\n\ndata: z', 18, { eventCount: 1, timeline: [31] })
  })
  view.ssePaused.value = true
  view.selected.value = { ...view.selected.value, streaming: false, responseSize: 18 }
  await flush()
  release(chunk('data: yo', 8, { eventCount: 0, timeline: [] }))
  await flush()
  assert.equal(view.sseEvents.value.length, 0)
  assert.deepEqual(offsets, [0])
  view.ssePaused.value = false
  await flush()
  assert.deepEqual(offsets, [0, 0])
  assert.deepEqual(view.sseEvents.value.map(row => [row.data, row.partial]), [['you', false], ['z', true]])
})

test('详情加载前暂停只作用于当前 SSE，切换同一会话的标签保留暂停，选新会话恢复读取', async t => {
  const visible = ref(false)
  const reads = []
  const view = setup(t, { id: 'A', streaming: true }, async id => {
    reads.push(id)
    return chunk('data: B\n\n', 9, { eventCount: 1, timeline: [5] })
  }, visible)
  view.ssePaused.value = true
  await flush()
  visible.value = true
  await flush()
  visible.value = false
  await flush()
  visible.value = true
  await flush()
  assert.equal(view.ssePaused.value, true)
  assert.deepEqual(reads, [])

  view.selected.value = { id: 'B', streaming: false, responseSize: 9 }
  await flush()
  assert.equal(view.ssePaused.value, false)
  assert.deepEqual(reads, ['B'])
  assert.deepEqual(view.sseEvents.value.map(row => row.data), ['B'])
})

test('迟到的分块不会污染新选择，旧记录只从预览恢复内容，不补造时间', async t => {
  let resolve
  const first = new Promise(done => { resolve = done })
  const view = setup(t, { id: 'old', streaming: true }, async id => id === 'old' ? first : chunk('', 0))
  view.ssePaused.value = true
  await flush()
  view.selected.value = { id: 'next', streaming: false, responseBody: 'data: 旧记录\n\n' }
  await flush()
  resolve(chunk('data: late\n\n', 12, { eventCount: 1, timeline: [5] }))
  await flush()
  assert.equal(view.ssePaused.value, false)
  assert.equal(view.sseStats.value, undefined)
  assert.equal(view.sseEvents.value.length, 1)
  assert.equal(view.sseEvents.value[0].data, '旧记录')
  assert.equal(view.sseEvents.value[0].at, undefined)
})

test('长流限制展示行，最久停顿滚出后仍可定位，正文缺失时不借用其他事件的时间', () => {
  const reader = createSseReader()
  appendSseEvents(reader, 'data: a\n\n'.repeat(10001), true)
  assert.equal(reader.rows.length, 2048)
  assert.equal(reader.discarded, 10001 - 2048)
  const rows = sseTimelineRows(reader, {
    eventCount: 10002, timeline: [12450, 12451], maxGapMs: 501, maxGapAtMs: 600, maxGapEvent: 2,
  })
  assert.equal(rows[0].number, 2)
  assert.equal(rows[0].at, 600)
  assert.equal(rows[0].metadataOnly, true)
  assert.equal(rows.at(-3).at, null)
  assert.equal(rows.at(-2).at, 12450)
  assert.equal(rows.at(-1).metadataOnly, true)
  assert.equal(rows.at(-1).gap, 1)
})

test('编码响应只在终态解码成功后解析，保留传输统计，不显示推算的事件时刻', async t => {
  const stats = { encoded: true, firstByteMs: 0, eventCount: 0 }
  let decoded = false
  const view = setup(t, { id: 'zip', streaming: true }, async () =>
    chunk(decoded ? 'data: hello\n\n' : 'data: embedded\n\n', 13, stats))
  await flush()
  assert.equal(view.sseEvents.value.length, 0)
  assert.equal(view.sseStats.value.firstByteMs, 0)
  decoded = true
  view.selected.value.responseBodyDecoded = true
  view.selected.value.streaming = false
  await flush()
  assert.equal(view.sseEvents.value[0].data, 'hello')
  assert.equal(view.sseEvents.value[0].at, undefined)
  assert.equal(view.sseCount.value, 1)
})
