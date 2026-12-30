import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

import { gzipSync, deflateSync, unzipSync } from 'node:zlib'
import { parseHexInput, formatHexBytes, payloadBytes, payloadText } from '../src/utils/codecBytes.js'

const { useCodecBytes, useCryptEncode } = await loadModule(['composables/useCodecBytes.js','composables/useCryptEncode.js'],{
  'utils/notification.js': 'export const toastWarning = () => {}; export const toastError = () => {}',
})

test('Hex accepts common byte representations and all output forms round-trip', () => {
  for (const input of ['1234abcd', '12 34\nab cd', '0x1234ABCD', '0x12, 0x34, 0xab, 0xcd', '\\x12\\x34\\xab\\xcd', '[18,52,171,205]']) {
    assert.equal(formatHexBytes(parseHexInput(input)), '1234abcd', input)
  }
  const bytes = Uint8Array.from([0, 18, 127, 128, 255])
  for (const format of ['hex', 'spaced', 'prefixed', 'escaped', 'array']) {
    assert.deepEqual(parseHexInput(formatHexBytes(bytes, format)), bytes)
  }
})

test('Hex rejects invalid and ambiguous input without silently dropping bytes', () => {
  for (const input of ['', '123', '12 3 4', '\\x1', '\\x1234', '0x', ',12', '12,,34', '12,', '[256]', '[-1]', '[1.5]', '["12"]', '[null]', '[1,]']) {
    assert.throws(() => parseHexInput(input), undefined, input)
  }
  assert.throws(() => parseHexInput('12\n3g'), /第 4 个字符（第 2 行，第 1 列）/)
  assert.throws(() => parseHexInput('12\ngg'), /第 4 个字符（第 2 行，第 1 列）/)
})

test('transfers preserve binary bytes and reject lossy UTF-8 conversion', () => {
  const bytes = Uint8Array.from([0, 255, 128, 65])
  assert.deepEqual(payloadBytes({ text: 'AP+AQQ==', kind: 'base64' }), bytes)
  assert.deepEqual(payloadBytes({ text: '00ff8041', kind: 'hex' }), bytes)
  assert.throws(() => payloadText({ text: '00ff8041', kind: 'hex' }))
  assert.equal(payloadText({ text: 'e4b8ade69687', kind: 'hex' }), '中文')
})

test('Hex workspace reports failures without rewriting the input', async () => {
  const pane = useCodecBytes('hex')
  pane.input.value = '0x12, 0x34'
  await pane.run()
  assert.equal(pane.output.value, '1234')
  assert.equal(pane.summary.value, '2 字节')
  pane.input.value = '12 gg'
  await pane.run()
  assert.equal(pane.input.value, '12 gg')
  assert.equal(pane.output.value, '')
  assert.match(pane.error.value, /第 4 个字符/)
})

test('decompression accepts Hex/Base64 and retains binary output across display switches', async () => {
  const original = Buffer.from([0, 255, 128, 65])
  const decompress = async hex => {
    const bytes = unzipSync(Buffer.from(hex, 'hex'))
    return { hex: bytes.toString('hex'), detected: 'Gzip', original: hex.length / 2, decompressed: bytes.length }
  }
  const pane = useCodecBytes('decompress', decompress)
  pane.inputKind.value = 'base64'
  pane.input.value = gzipSync(original).toString('base64')
  await pane.run()
  assert.equal(pane.canonicalHex.value, '00ff8041')
  pane.outputFormat.value = 'text'
  assert.equal(pane.output.value, '')
  assert.match(pane.displayError.value, /UTF-8/)
  assert.equal(pane.canonicalHex.value, '00ff8041')
  pane.outputFormat.value = 'hex'
  assert.equal(pane.output.value, '00ff8041')
  for (const compress of [gzipSync, deflateSync]) {
    pane.inputKind.value = 'hex'
    pane.input.value = compress(Buffer.from('中文')).toString('hex')
    await pane.run()
    pane.outputFormat.value = 'text'
    assert.equal(pane.output.value, '中文')
  }
})

test('stale async decompression cannot overwrite changed input or a newer result', async () => {
  const pending = []
  const pane = useCodecBytes('decompress', () => new Promise((resolve, reject) => pending.push({ resolve, reject })))
  pane.input.value = '1234'
  const first = pane.run()
  pane.input.value = '5678'
  const second = pane.run()
  pending[1].resolve({ hex: 'abcd', detected: 'Zlib', original: 2, decompressed: 2 })
  await second
  pending[0].reject(new Error('old request failed'))
  await first
  assert.equal(pane.output.value, 'abcd')
  assert.equal(pane.error.value, '')
  assert.equal(pane.loading.value, false)
})

test('Base64 decode → decompress preserves actual compressed bytes', async () => {
  const plain = Buffer.from('{"message":"中文"}')
  const compressed = gzipSync(plain)
  const encode = useCryptEncode()
  encode.encodeType.value = 'base64'
  encode.base64InputMode.value = 'text'
  encode.encodeInput.value = compressed.toString('base64')
  encode.decodeBase64()
  const pane = useCodecBytes('decompress', async hex => {
    assert.equal(hex, compressed.toString('hex'))
    const output = unzipSync(Buffer.from(hex, 'hex'))
    return { hex: output.toString('hex'), detected: 'Gzip', original: compressed.length, decompressed: output.length }
  })
  pane.acceptResult({ text: formatHexBytes(encode.base64OutputBytes.value), kind: 'hex' })
  await pane.run()
  assert.equal(payloadText({ text: pane.canonicalHex.value, kind: 'hex' }), plain.toString())
})
