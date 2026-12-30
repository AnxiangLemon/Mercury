import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

let moduleId = 0
async function workspace(bridge) {
  const key = `__analysisDiffTest${++moduleId}`
  globalThis[key] = bridge
  const module = await loadModule(['composables/useDiffSessions.js'], {
    'desktop/api.js': 'const bridge = globalThis[' + JSON.stringify(key) + ']; export const LoadDiffSessions = () => bridge.load(); export const SaveDiffSessions = value => bridge.save(value)',
    'utils/preferencesStore.js': 'export const getPrefSection = () => ({}); export const patchPrefSection = () => {}',
  })
  delete globalThis[key]
  return module
}

test('analysis comparison waits for one shared load and retains existing groups', async () => {
  let resolveLoad
  let reads = 0
  let saved
  const module = await workspace({
    load: () => { reads++; return new Promise(resolve => { resolveLoad = resolve }) },
    save: value => { saved = JSON.parse(value) },
  })
  const initialization = module.initDiffSessions()
  const comparison = module.createDiffComparison('报文解析', '基准\n00ff', '当前\n00fe')
  assert.equal(reads, 1)
  resolveLoad(JSON.stringify({ version: 1, activeId: '4', slots: [{ id: '4', label: '已有', text1: 'keep left', text2: 'keep right' }] }))
  const [, slot] = await Promise.all([initialization, comparison])
  assert.equal(slot.id, '5')
  assert.equal(slot.label, '报文解析')
  assert.equal(slot.text1, '基准\n00ff')
  assert.equal(slot.text2, '当前\n00fe')
  const state = module.useDiffSessions().state
  assert.equal(state.activeId, '5')
  assert.equal(state.slots['4'].text1, 'keep left')
  assert.equal(state.slots['4'].text2, 'keep right')
  await module.flushDiffSessions()
  assert.equal(saved.slots.length, 2)
  assert.equal(saved.activeId, '5')
})

test('analysis comparisons created concurrently have independent groups and both sides', async () => {
  const module = await workspace({ load: async () => '', save: () => {} })
  const [first, second] = await Promise.all([
    module.createDiffComparison('A', 'a-left', 'a-right'),
    module.createDiffComparison('B', '', 'b-right\u0000中文'),
  ])
  assert.notEqual(first.id, second.id)
  assert.deepEqual([first.text1, first.text2], ['a-left', 'a-right'])
  assert.deepEqual([second.text1, second.text2], ['', 'b-right\u0000中文'])
  assert.equal(module.useDiffSessions().slotList.value.length, 3)
  await module.flushDiffSessions()
})

test('a full Diff workspace rejects an analysis comparison without changing any group', async () => {
  const slots = Array.from({ length: 20 }, (_, i) => ({ id: String(i + 1), label: String(i), text1: `left-${i}`, text2: `right-${i}`, updatedAt: 123 }))
  let writes = 0
  const module = await workspace({ load: async () => JSON.stringify({ version: 1, activeId: '7', slots }), save: () => { writes++ } })
  await assert.rejects(module.createDiffComparison('new', 'bad-left', 'bad-right'), /最多 20 组比较/)
  const state = module.useDiffSessions().state
  assert.equal(state.activeId, '7')
  assert.deepEqual(JSON.parse(JSON.stringify(Object.values(state.slots))), slots)
  assert.equal(writes, 0)
})

test('load failures propagate, cannot overwrite the cache, and allow a later retry', async () => {
  let reads = 0
  let writes = 0
  const failure = new Error('disk read failed')
  const module = await workspace({
    load: async () => { if (++reads === 1) throw failure; return JSON.stringify({ version: 1, slots: [{ id: '9', text1: 'preserved', text2: 'original' }] }) },
    save: () => { writes++ },
  })
  await assert.rejects(module.createDiffComparison('new', 'left', 'right'), error => error === failure)
  assert.equal(module.useDiffSessions().ready.value, false)
  assert.equal(module.useDiffSessions().canAdd.value, false)
  await module.flushDiffSessions()
  assert.equal(writes, 0)
  const slot = await module.createDiffComparison('retried', 'left', 'right')
  assert.equal(slot.id, '10')
  assert.equal(module.useDiffSessions().state.slots['9'].text1, 'preserved')
  await module.flushDiffSessions()
  assert.equal(writes, 1)
})

test('malformed cached data is not replaced by an empty workspace', async () => {
  let writes = 0
  const module = await workspace({ load: async () => '{"slots":{}}', save: () => { writes++ } })
  await assert.rejects(module.createDiffComparison('new', 'left', 'right'), /缓存格式无效/)
  await module.flushDiffSessions()
  assert.equal(writes, 0)
})
