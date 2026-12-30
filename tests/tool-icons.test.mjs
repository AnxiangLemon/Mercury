import test from 'node:test'
import assert from 'node:assert/strict'
import { createToolIconLoader } from '../src/utils/toolIcons.js'

const icon = 'data:image/png;base64,aWNvbg=='

test('tool icons share pending requests and cached results across buttons', async () => {
  let calls = 0
  let finish
  const load = createToolIconLoader(() => {
    calls++
    return new Promise(resolve => { finish = resolve })
  })
  const first = load(' C:\\Tools\\工具.lnk ')
  const duplicate = load('C:\\Tools\\工具.lnk')
  assert.equal(first, duplicate)
  await Promise.resolve()
  finish(icon)
  assert.deepEqual(await Promise.all([first, duplicate]), [icon, icon])
  assert.equal(await load('C:\\Tools\\工具.lnk'), icon)
  assert.equal(calls, 1)
})

test('tool icon lookups limit concurrency and continue after a failed lookup', async () => {
  const waiting = new Map()
  const calls = []
  const load = createToolIconLoader(path => {
    calls.push(path)
    return new Promise((resolve, reject) => { waiting.set(path, { resolve, reject }) })
  }, { concurrency: 2 })
  const requests = ['a.exe', 'b.lnk', 'c.exe'].map(load)
  await Promise.resolve()
  assert.deepEqual(calls, ['a.exe', 'b.lnk'])
  waiting.get('a.exe').reject(new Error('file missing'))
  assert.equal(await requests[0], '')
  await Promise.resolve()
  assert.deepEqual(calls, ['a.exe', 'b.lnk', 'c.exe'])
  waiting.get('b.lnk').resolve(icon)
  waiting.get('c.exe').resolve(icon)
  assert.deepEqual(await Promise.all(requests), ['', icon, icon])
  assert.equal(await load('a.exe'), '')
  assert.equal(calls.length, 3)
})

test('tool icon cache evicts least recently used entries', async () => {
  const calls = []
  const load = createToolIconLoader(path => { calls.push(path); return icon }, { cacheSize: 2 })
  await load('a.exe')
  await load('b.exe')
  await load('a.exe')
  await load('c.exe')
  await load('a.exe')
  await load('b.exe')
  assert.deepEqual(calls, ['a.exe', 'b.exe', 'c.exe', 'b.exe'])
})

test('empty paths and non-PNG bridge results fall back without throwing', async () => {
  let calls = 0
  const load = createToolIconLoader(() => { calls++; return 'https://example.test/icon.png' })
  assert.equal(await load(), '')
  assert.equal(await load('  '), '')
  assert.equal(calls, 0)
  assert.equal(await load('a.exe'), '')
  const broken = createToolIconLoader(() => { throw new Error('bridge unavailable') })
  assert.equal(await broken('b.exe'), '')
})
