import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const { sniffWaterfall } = await loadModule(['utils/sniffTiming.js'])
const timings = {
  blocked: 2, dns: 1, connect: 9, tcp: 1, proxy: 3, ssl: 4,
  send: 4, wait: 20, receive: 15, firstBody: 42, reused: false,
}
const session = { duration: 51, timings }
const values = chart => chart.rows.map(({ key, start, ms }) => [key, start, ms])

test('waterfall places each connection subphase exactly once on a shared axis', () => {
  const chart = sniffWaterfall(session)
  assert.equal(chart.headers, 36)
  assert.equal(chart.firstBody, 42)
  assert.deepEqual(values(chart), [
    ['blocked', 0, 2], ['dns', 2, 1], ['tcp', 3, 1], ['proxy', 4, 3],
    ['ssl', 7, 4], ['ready', 11, 1], ['send', 12, 4], ['wait', 16, 20],
    ['receive', 36, 15],
  ])
})

test('legacy timing data uses one connection bar and leaves unknown phases blank', () => {
  const legacy = { blocked: 1, connect: 3, send: 0, wait: 5, receive: 0 }
  const chart = sniffWaterfall({ duration: 9, timings: legacy })
  assert.equal(chart.firstBody, null)
  assert.deepEqual(values(chart), [
    ['blocked', 0, 1], ['dns', 1, null], ['connect', 1, 3],
    ['send', 4, 0], ['wait', 4, 5], ['receive', 9, 0],
  ])
  const reused = { ...legacy, blocked: 0, connect: null, wait: 0, reused: true, firstBody: 0 }
  const instant = sniffWaterfall({ duration: 0, timings: reused })
  assert.equal(instant.firstBody, 0)
  assert.equal(instant.rows.find(row => row.key === 'connect').ms, null)
})

test('progress extends only the open receive stage and leaves completed records unchanged', () => {
  const longer = { ...session, duration: 217 }
  const chart = sniffWaterfall({ ...longer, streaming: true })
  assert.equal(chart.headers, 36)
  assert.equal(chart.rows.at(-1).ms, 181)
  assert.deepEqual(sniffWaterfall(longer).rows, [])
  assert.equal(timings.receive, 15)
})

test('partial or inconsistent records never manufacture stage times', () => {
  for (const row of [
    null, {}, { duration: 51 }, { ...session, duration: -1 },
    { ...session, duration: 50, streaming: true },
    ...[{ wait: -1 }, { send: '4' }, { blocked: 1.5 }, { dns: 2 ** 54 }, { receive: null }]
      .map(fields => ({ ...session, timings: { ...timings, ...fields } })),
  ]) assert.deepEqual(sniffWaterfall(row).rows, [])
  const fallback = sniffWaterfall({ ...session, timings: { ...timings, tcp: 40, firstBody: 27 } })
  assert.equal(fallback.firstBody, null)
  assert.equal(fallback.rows.find(row => row.key === 'connect').ms, 9)
  assert.equal(fallback.rows.find(row => row.key === 'tcp'), undefined)
})
