import test from 'node:test'
import assert from 'node:assert/strict'
import { analysisDropSlot, placeAnalysisStep } from '../src/utils/analysisDrag.js'

test('pointer position uses actual step heights, including gaps and an empty list', () => {
  const rows = [[10, 80], [100, 200]].map(([top, height]) => ({ getBoundingClientRect: () => ({ top, height }) }))
  assert.equal(analysisDropSlot([], 123), 0)
  assert.deepEqual([0, 49, 50, 95, 199, 200, 315].map(y => analysisDropSlot(rows, y)), [0, 0, 1, 1, 1, 2, 2])
})

test('dragging from the library inserts a step without changing existing steps', () => {
  const step = { op: 'hex_decode' }
  const steps = [{ op: 'base64_decode' }, { op: 'utf8_decode' }]
  assert.deepEqual(placeAnalysisStep([], 0, { step }), [step])
  assert.deepEqual(placeAnalysisStep(steps, 1, { step }), [steps[0], step, steps[1]])
  assert.deepEqual(placeAnalysisStep(steps, 2, { step }), [...steps, step])
  assert.equal(steps.length, 2)
})

test('dragging in either direction preserves duplicate operations and their parameters', () => {
  const a = { op: 'base64_decode', params: { alphabet: 'url' } }
  const b = { op: 'base64_decode', params: { alphabet: 'standard' } }
  const c = { op: 'utf8_decode' }
  const steps = [a, b, c]
  assert.deepEqual(placeAnalysisStep(steps, 2, { from: 0 }), [b, a, c])
  assert.deepEqual(placeAnalysisStep(steps, 0, { from: 2 }), [c, a, b])
  assert.deepEqual(placeAnalysisStep(steps, 3, { from: 0 }), [b, c, a])
  for (const slot of [1, 2]) assert.equal(placeAnalysisStep(steps, slot, { from: 1 }), steps)
  assert.deepEqual(steps, [a, b, c])
})

test('invalid drops are ignored and a full scheme can still be reordered', () => {
  const steps = Array.from({ length: 20 }, (_, i) => ({ op: String(i) }))
  assert.equal(placeAnalysisStep(steps, 4, { step: { op: 'decompress' } }), steps)
  assert.equal(placeAnalysisStep(steps, 0, { from: 20 }), steps)
  assert.equal(placeAnalysisStep(steps, 21, { from: 1 }), steps)
  assert.equal(placeAnalysisStep(steps, 0, { from: 19 })[0], steps[19])
})
