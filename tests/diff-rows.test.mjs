import assert from 'node:assert/strict'
import test from 'node:test'
import {
  FULL_RENDER_ROWS,
  buildCollapsedRows,
  collectDiffIndexes,
  maxColumns,
  visibleRange,
} from '../src/utils/diffRows.js'
import { bytesToHex, responseBytes } from '../src/utils/responseFormat.js'

const eq = (n) => Array.from({ length: n }, (_, i) => ({ kind: 'eq', leftNo: i + 1, rightNo: i + 1, left: `${i}` }))

test('long equal runs fold around changes and expand individually', () => {
  const rows = [...eq(20), { kind: 'chg', left: 'a', right: 'b' }, ...eq(20)]
  const folded = buildCollapsedRows(rows)
  assert.deepEqual(folded.map((row) => row.kind), ['fold', 'eq', 'eq', 'chg', 'eq', 'eq', 'fold'])
  assert.deepEqual([folded[0].count, folded[6].count], [18, 18])
  assert.deepEqual(collectDiffIndexes(folded), [3])

  const expanded = buildCollapsedRows(rows, new Set([1]))
  assert.equal(expanded[0].kind, 'fold')
  assert.equal(expanded.length, 1 + 2 + 1 + 20)
})

test('identical input is not folded', () => {
  const rows = eq(50)
  assert.equal(buildCollapsedRows(rows).length, 50)
  assert.deepEqual(collectDiffIndexes(rows), [])
})

test('only large diffs are windowed and the window stays in bounds', () => {
  assert.deepEqual(visibleRange(FULL_RENDER_ROWS, 9999, 400, 20), { start: 0, end: FULL_RENDER_ROWS })
  assert.deepEqual(visibleRange(100000, 20000, 400, 20), { start: 980, end: 1040 })
  assert.deepEqual(visibleRange(1000, 19600, 400, 20), { start: 960, end: 1000 })
  const stale = visibleRange(1000, 1e7, 400, 20)
  assert.ok(stale.start <= stale.end)
})

test('column estimate counts wide characters and tabs', () => {
  assert.equal(maxColumns([{ left: 'abcd' }, { right: '中文中' }, { left: '\t' }]), 8)
})

test('response bytes come from base64 when present, otherwise from text', () => {
  assert.equal(bytesToHex(responseBytes({ body: '中' })), 'e4b8ad')
  assert.equal(bytesToHex(responseBytes({ body: '', bodyBase64: 'AP/+gA==' })), '00fffe80')
  assert.equal(bytesToHex(responseBytes({})), '')
})
