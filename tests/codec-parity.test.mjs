import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import { setTimeout as wait } from 'node:timers/promises'
import { runInNewContext } from 'node:vm'
import { loadModule } from './load-module.mjs'

const ui = await loadModule([
  'composables/useCryptRegex.js', 'composables/useCryptHash.js', 'composables/useCryptHmac.js',
  'composables/useCryptEncode.js', 'desktop/api.js', 'desktop/runtime.js',
], {
  'composables/appStatus.js': 'export const STATUS_TYPE = { SUCCESS: "success" }',
  'composables/useAppFileDrop.js': 'export const registerFileDropHandler = () => () => {}',
  'utils/notification.js': 'export function toastError() {} export { toastError as toastWarning, toastError as toastInfo, toastError as reportOperationError, toastError as showNotification }',
  'desktop/runtime.js': [
    'export { createRenderer, nextTick } from "vue"',
    'const events = new Map()',
    'export const Events = { On(name, handler) { events.set(name, handler); return () => events.delete(name) } }',
    'export function emit(name, data) { events.get(name)?.({ data }) }',
  ].join('\n'),
  'desktop/api.js': [
    'export const requests = [], hooks = {}',
    ...['SelectHashFile', 'SelectTextFile', 'StartFileHash', 'CancelFileHash', 'ComputeHashes', 'ComputeHmac',
      'StartRegexFileScan', 'CancelRegexFileScan', 'SelectRegexExportFile', 'ExportRegexFileMatchesToPath',
    ].map(name => "export async function " + name + "(...args) { requests.push(['" + name + "', ...args]); return hooks." + name + "?.(...args) }"),
  ].join('\n'),
})

function openPane(t, setup) {
  ui.requests.length = 0
  let pane
  const renderer = ui.createRenderer({ createComment: () => ({}), insert() {}, remove() {}, parentNode() {} })
  const app = renderer.createApp({ setup() { pane = setup(); return () => null } })
  app.mount({})
  t.after(() => {
    app.unmount()
    for (const key of Object.keys(ui.hooks)) delete ui.hooks[key]
  })
  return pane
}

test('Regex replacement uses the same global option as preview', t => {
  const pane = openPane(t, ui.useCryptRegex)
  pane.testText.value = 'a a'
  pane.pattern.value = 'a'
  pane.replaceTo.value = 'x'
  pane.flags.value.g = false
  pane.runMatch()
  assert.equal(pane.matchCount.value, 1)
  assert.equal(pane.replacePreview.value, 'x a')
  pane.flags.value.g = true
  pane.runMatch()
  assert.equal(pane.replacePreview.value, 'x x')
})

test('Regex inline and worker paths advance empty Unicode matches by code point', async t => {
  const pane = openPane(t, ui.useCryptRegex)
  pane.pattern.value = '(?:)'
  pane.flags.value.u = true
  pane.testText.value = '🌗'
  pane.runMatch()
  assert.deepEqual(pane.matches.value.map(m => m.index), [0, 2])
  let response
  const self = { postMessage: value => { response = value } }
  const source = await readFile(new URL('../src/workers/regexMatchWorker.js', import.meta.url), 'utf8')
  runInNewContext(source, { self, performance })
  self.onmessage({ data: { pattern: '(?:)', flags: 'gu', text: '🌗' } })
  assert.deepEqual(Array.from(response.matches, m => m.index), [0, 2])
})

test('File regex ignores stale scans of the same file and respects byte mode in CSV', async t => {
  const pane = openPane(t, ui.useCryptRegex)
  const path = 'fixture.txt'
  ui.hooks.SelectTextFile = () => path
  ui.hooks.SelectRegexExportFile = () => 'out.csv'
  pane.pattern.value = '.'
  await pane.pickFile()
  const first = ui.requests.find(row => row[0] === 'StartRegexFileScan')
  assert.ok(first[4])
  assert.match(first[3], /u/)
  pane.fileUnicode.value = false
  await pane.pickFile()
  const second = ui.requests.findLast(row => row[0] === 'StartRegexFileScan')
  assert.notEqual(first[4], second[4])
  assert.match(second[3], /b/)
  const finish = jobId => ui.emit('regex-file-done', { path, jobId, matches: [{ match: 'x' }], matchCount: 1 })
  finish(first[4])
  assert.equal(pane.matching.value, true)
  finish(second[4])
  assert.equal(pane.matching.value, false)
  assert.equal(pane.matchCount.value, 1)
  await pane.exportAllFileMatches()
  assert.equal(ui.requests.find(row => row[0] === 'ExportRegexFileMatchesToPath')[3], second[3])
  pane.clearAll()
  finish(second[4])
  assert.equal(pane.matchCount.value, 0)
})

test('Clearing or typing after file hash cannot restore an obsolete digest', async t => {
  const pane = openPane(t, ui.useCryptHash)
  ui.hooks.SelectHashFile = () => 'fixture.bin'
  ui.hooks.ComputeHashes = () => ({ md5: 'new' })
  await pane.pickAndHashFile()
  const first = ui.requests.find(row => row[0] === 'StartFileHash')[2]
  assert.ok(first)
  pane.clearHashInput()
  assert.ok(ui.requests.some(([method, id]) => method === 'CancelFileHash' && id === first))
  ui.emit('file-hash-done', { jobId: first, md5: 'stale' })
  assert.equal(pane.hashResults.value[0].value, '')
  await pane.pickAndHashFile()
  const next = ui.requests.findLast(row => row[0] === 'StartFileHash')[2]
  ui.emit('file-hash-done', { jobId: first, md5: 'wrong' })
  assert.equal(pane.fileHashing.value, true)
  ui.emit('file-hash-done', { jobId: next, md5: 'expected', size: 3 })
  assert.equal(pane.hashResults.value[0].value, 'expected')
  pane.hashInput.value = '616263'
  await wait(260)
  assert.equal(pane.fileHashName.value, '')
  assert.equal(pane.hashResults.value[0].value, 'new')
})

test('Changing a pending HMAC key invalidates the previous result immediately', async t => {
  const pane = openPane(t, ui.useCryptHmac)
  let resolve
  ui.hooks.ComputeHmac = () => new Promise(done => { resolve = done })
  pane.hmacKey.value = '41'
  pane.hmacData.value = '42'
  await wait(260)
  pane.hmacKey.value = ''
  resolve({ md5: 'old' })
  await wait(0)
  assert.equal(pane.hmacResults.value[0].value, '')
})

test('Swapping Base64 data swaps input/output formats and preserves bytes', async t => {
  const pane = openPane(t, ui.useCryptEncode)
  pane.encodeType.value = 'base64'
  pane.base64InputMode.value = 'hex'
  pane.base64OutputMode.value = 'text'
  pane.encodeInput.value = '00ff80'
  pane.encodeBase64()
  assert.equal(pane.encodeOutput.value, 'AP+A')
  pane.swapEncode()
  assert.equal(pane.base64InputMode.value, 'text')
  assert.equal(pane.base64OutputMode.value, 'hex')
  pane.decodeBase64()
  assert.equal(pane.encodeOutput.value, '00ff80')
  pane.encodeInput.value = '-_8'
  pane.base64OutputMode.value = 'text'
  pane.decodeBase64()
  assert.equal(pane.base64OutputMode.value, 'hex')
  assert.equal(pane.encodeOutput.value, 'fbff')
  pane.encodeInput.value = '!'
  pane.decodeBase64()
  assert.equal(pane.encodeOutput.value, '')
})

test('JSON formatting and minification preserve large identifiers and long decimals', t => {
  const pane = openPane(t, ui.useCryptEncode)
  pane.encodeInput.value = '{"id":99999999999999999999999,"x":1.2345678901234567890}'
  pane.doJsonFormat()
  assert.equal(pane.encodeOutput.value, '{\n  "id": 99999999999999999999999,\n  "x": 1.2345678901234567890\n}')
  pane.doJsonMinify()
  assert.equal(pane.encodeOutput.value, pane.encodeInput.value)
})
