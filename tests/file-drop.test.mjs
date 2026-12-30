import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

test('file drop registers a single desktop listener and unregisters on last removal', async () => {
  const listeners = new Set()
  globalThis.__dropListeners = listeners
  const { registerFileDropHandler } = await loadModule(['composables/useAppFileDrop.js'], {
    'desktop/runtime.js': "const listeners = globalThis.__dropListeners; export const Events = { On(name, cb) {if (name !== 'mercury:file-drop') throw Error(name); listeners.add(cb);return () => listeners.delete(cb)} }" ,
  })
  delete globalThis.__dropListeners

  const calls = []
  const stopGlobal = registerFileDropHandler((...args) => { calls.push(args) })
  const stopPage = registerFileDropHandler(() => { calls.push('page'); return true })
  assert.equal(listeners.size, 1)

  const [dispatch] = listeners
  dispatch({ data: null })
  assert.deepEqual(calls, [])
  const event = { data: { x: 10, y: 20, paths: ['sample.txt'] } }
  dispatch(event)
  assert.deepEqual(calls, ['page'])

  stopPage()
  dispatch(event)
  assert.deepEqual(calls, ['page', [10, 20, ['sample.txt']]])
  stopGlobal()
  assert.equal(listeners.size, 0)

  const stopRemounted = registerFileDropHandler(() => {})
  assert.equal(listeners.size, 1)
  stopRemounted()
  assert.equal(listeners.size, 0)
})
