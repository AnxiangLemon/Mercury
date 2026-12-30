import test from 'node:test'
import assert from 'node:assert/strict'
import { byteRangeToText, gridSource, interpretBytes, replaceGrpcFrame } from '../src/utils/hexGrid.js'
import { changedSettings, normalizeSettings, settingsPayload } from '../src/utils/requestSettings.js'
import { responseFilename } from '../src/utils/responseFormat.js'
import { analysisStep, extensionActions, normalizeAnalysisStep } from '../src/utils/analysisScheme.js'

test('hex grid reads Hex when possible and falls back to UTF-8 bytes', () => {
  assert.deepEqual([...gridSource('08 96\n01').bytes], [8, 150, 1])
  assert.equal(gridSource('08 96 0').kind, 'text')
  assert.deepEqual([...gridSource('中').bytes], [0xe4, 0xb8, 0xad])
  assert.equal(gridSource(' ').kind, 'empty')
})

test('hex grid selection maps back to the source text', () => {
  const text = '08 96\n01 ff'
  const [start, end] = byteRangeToText(text, 'hex', 1, 3)
  assert.equal(text.slice(start, end), '96\n01')
  const words = 'a中b'
  assert.equal(words.slice(...byteRangeToText(words, 'text', 1, 4)), '中')
  assert.equal(byteRangeToText('0x08,0x96', 'hex', 0, 1), null)
})

test('byte interpretation follows endianness and stays inside the buffer', () => {
  const bytes = Uint8Array.from([0, 0x96, 0x01, 0, 0, 0xff]).subarray(1)
  const find = (rows, name) => rows.find((row) => row.name.startsWith(name))?.value
  assert.equal(find(interpretBytes(bytes, 0, 1, true), 'UInt32'), '406')
  assert.equal(find(interpretBytes(bytes, 0, 1, false), 'UInt16'), '38401 / -27135')
  assert.equal(find(interpretBytes(bytes, 0, 1), 'Varint'), '150')
  assert.equal(find(interpretBytes(bytes, 0, 1), 'ZigZag'), '75')
  assert.equal(find(interpretBytes(bytes, 0, 1), 'UInt64'), undefined)
  assert.equal(find(interpretBytes(bytes, 4, 1), 'Varint'), undefined)
  assert.deepEqual(interpretBytes(bytes, 9, 1), [])
})

test('replacing one gRPC frame keeps the others', () => {
  const body = Uint8Array.from([0, 0, 0, 0, 1, 7, 0, 0, 0, 0, 2, 8, 9])
  assert.deepEqual([...replaceGrpcFrame(body, 0, Uint8Array.from([0, 0, 0, 0, 0]))], [0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 8, 9])
  assert.deepEqual([...replaceGrpcFrame(body, 1, Uint8Array.from([1]))], [0, 0, 0, 0, 1, 7, 1])
})

test('request settings keep defaults, drop junk and hide an unused proxy', () => {
  const settings = normalizeSettings({ insecure: true, timeout: '9', extra: 1, proxyUrl: 'http://x' })
  assert.equal(settings.timeout, 60)
  assert.equal('extra' in settings, false)
  assert.equal(changedSettings(settings), 1)
  assert.equal(settings.insecure, true)
  assert.equal(normalizeSettings({proxyMode:'mercury'}).proxyMode, 'mercury')
  assert.equal(normalizeSettings({proxyMode:'unknown'}).proxyMode, 'none')
  assert.equal(settingsPayload(settings).proxyUrl, '')
  assert.equal('bodyOnGet' in settingsPayload(settings), false)
})

test('downloads use the server filename without path separators', () => {
  const name = (headers, extra) => responseFilename({ headers, ...extra }, 'api')
  assert.equal(name({ 'Content-Disposition': 'attachment; filename="../a b.zip"' }), 'a b.zip')
  assert.equal(name({ 'content-disposition': "attachment; filename=x; filename*=UTF-8''%E4%B8%AD.pdf" }), '中.pdf')
  assert.equal(name({ 'Content-Type': 'image/png' }), 'api-response.png')
  assert.equal(name({}, { bodyBase64: 'AA==' }), 'api-response.bin')
  assert.equal(name({}, { bodyIsJson: true }), 'api-response.json')
})

test('analysis steps keep filled parameters in a stable order', () => {
  const spec = { params: [{ key: 'key' }, { key: 'keyKind', default: 'hex' }] }
  assert.deepEqual(analysisStep('xor', spec), { op: 'xor', params: { keyKind: 'hex' } })
  assert.equal(
    JSON.stringify(normalizeAnalysisStep({ op: 'xor', params: { keyKind: 'hex', key: '01', note: '' } })),
    '{"op":"xor","params":{"key":"01","keyKind":"hex"}}',
  )
  const [data, codec] = extensionActions([{
    id: 'demo', label: 'Demo',
    dataActions: [{ id: 'd', label: 'D', action: 'run', options: { mode: 'a' } }],
    codecTools: [{ id: 't', label: 'T', choices: [{ id: 'mode', label: '模式', values: [{ value: 'x' }] }], actions: [{ id: 'enc', label: 'Enc' }] }],
  }])
  assert.deepEqual([data.action, data.options], ['run', { mode: 'a' }])
  assert.deepEqual([codec.action, codec.params[0].default], ['enc', 'x'])
})

