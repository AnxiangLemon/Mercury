import test from 'node:test'
import assert from 'node:assert/strict'
import { registerDurableFlush, flushAllDurable, serialWriter } from '../src/utils/durableFlush.js'
import { loadModule } from './load-module.mjs'

test('退出时保留所有失败原因，同时等待其他写入完成', async () => {
  let finished = false
  const handlers = [
    registerDurableFlush(() => false),
    registerDurableFlush(async () => { throw new Error('保存失败') }),
    registerDurableFlush(async () => { await Promise.resolve(); finished = true }),
  ]
  const issues = await flushAllDurable()
  assert.equal(finished, true)
  assert.deepEqual(issues, ['部分更改尚未保存', '保存失败'])
  handlers.forEach(stop => stop())
  assert.deepEqual(await flushAllDurable(), [])
})
test('前一次写入失败不影响后续写入，旧快照不能在新快照之后写入', async () => {
  let finish
  const names = []
  const save = serialWriter(async name => {
    names.push(name)
    if (name === 'old') await new Promise((_,reject) => { finish = reject })
  })
  const old = save('old'), next = save('new')
  await Promise.resolve()
  assert.deepEqual(names, ['old'])
  finish(Error('fail'))
  await assert.rejects(old)
  await next
  assert.deepEqual(names, ['old','new'])
})

test('编辑时退出，等待写入期间的新更改，失败仍可重试', async () => {
  const { useDebouncedSave } = await loadModule(['composables/useDebouncedSave.js'])
  const pending = []
  const state = useDebouncedSave(() => new Promise((resolve, reject) => pending.push({resolve, reject})))
  state.markDirty()
  const first = state.flushSave()
  await Promise.resolve()
  state.markDirty()
  const closing = state.flushSave()
  assert.equal(closing, first)
  pending[0].resolve()
  await Promise.resolve()
  assert.equal(pending.length, 2)
  pending[1].reject(Error('write failed'))
  await assert.rejects(closing, /write failed/)
  assert.equal(state.isDirty.value, true)
  const retry = state.flushSave()
  await Promise.resolve()
  pending[2].resolve()
  await retry
  assert.equal(state.isDirty.value, false)
})
