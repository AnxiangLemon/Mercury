import test from 'node:test'
import assert from 'node:assert/strict'
import { gzipSync, deflateSync } from 'node:zlib'
import { detectAnalysisMagic as detect, MAGIC_MAX_BYTES } from '../src/utils/analysisMagic.js'
import { analysisDefinition, ANALYSIS_EXAMPLE_INPUT } from '../src/utils/analysisScheme.js'

test('Magic skips blank and oversized input, measuring UTF-8 bytes before parsing', () => {
  assert.equal(detect(''), null)
  assert.equal(detect(' \n\t'), null)
  assert.deepEqual(detect('测'.repeat(Math.ceil(MAGIC_MAX_BYTES / 3))), { skipped: true })
  assert.deepEqual(detect('a'.repeat(MAGIC_MAX_BYTES + 1)), { skipped: true })
  const edge = detect('x'.repeat(MAGIC_MAX_BYTES))
  assert.ok(edge.steps.length)
  assert.ok(edge.preview.length <= 101)
})

test('Hex recommendations use the exact whitespace syntax of the analysis runner', () => {
  const hex = detect('E4 bd\nA0  E5 A5  BD')
  assert.equal(hex.inputKind, 'hex')
  assert.deepEqual(hex.steps, [{ op: 'utf8_decode' }])
  assert.equal(hex.preview, '你好')
  const binary = detect('00 ff 80 41')
  assert.equal(binary.inputKind, 'text')
  assert.deepEqual(binary.steps, [{ op: 'hex_decode' }])
  assert.equal(binary.preview, '00 ff 80 41')
  for (const input of ['0x4142', '41:42', '12345', '41 4z', 'face']) {
    assert.doesNotMatch(detect(input).label, /^Hex/)
  }
})

test('Base64 honors both alphabets, strict padding and unpadded input', () => {
  for (const input of ['SGVsbG8=', 'SGVsbG8', ' SGVs\nbG8=\t']) {
    const result = detect(input)
    assert.equal(result.preview, 'Hello')
    assert.equal(analysisDefinition(result), analysisDefinition({
      inputKind: 'text', steps: [{ op: 'base64_decode' }, { op: 'utf8_decode' }],
    }))
  }
  assert.deepEqual(detect('-_8').steps, [{ op: 'base64_decode', params: { alphabet: 'url' } }])
  assert.equal(detect('+/8=').preview, 'fb ff')
  for (const invalid of ['Zh==', 'Zg=', 'QQ===', '+_8=', 'SGVsbG8\u00a0=', 'test', 'hello world']) {
    assert.doesNotMatch(detect(invalid).label, /^Base64/)
  }
})

test('percent escapes preserve plus, non-ASCII and arbitrary bytes', () => {
  const result = detect('你%E5%A5%BD+a%20b')
  assert.equal(result.preview, '你好+a b')
  assert.deepEqual(result.steps, [{ op: 'url_decode', params: { plus: 'keep' } }, { op: 'utf8_decode' }])
  assert.equal(detect('%00%FF%2B').preview, '00 ff 2b')
  assert.doesNotMatch(detect('100% or %41').label, /^URL/)
})

test('JSON is checked before URL decoding and its preview preserves integer precision', () => {
  const text = '{"id":9007199254740993,"url":"%3F"}'
  const root = { op: 'json_get', params: { path: '$' } }
  for (const input of [text, Buffer.from(text).toString('hex'), encodeURIComponent(text), btoa(text)]) {
    const result = detect(input)
    assert.equal(result.preview, text)
    assert.deepEqual(result.steps.at(-1), root)
  }
  assert.deepEqual(detect('[1,2]').steps, [root])
  assert.doesNotMatch(detect('[1,2,]').label, /JSON/)
  assert.equal(detect('你好').preview, 'e4 bd a0 e5 a5 bd')
})

test('compressed inputs suggest only header-based decompression and never expand the payload', () => {
  assert.deepEqual(detect(ANALYSIS_EXAMPLE_INPUT).steps, [
    { op: 'base64_decode', params: { alphabet: 'standard' } }, { op: 'decompress' },
  ])
  for (const [header, format] of [
    [gzipSync('private').toString('hex'), 'Gzip'],
    [deflateSync('private').toString('hex'), 'Zlib'],
    ['50 4b 03 04', 'ZIP'], ['28 b5 2f fd', 'Zstandard'], ['04 22 4d 18', 'LZ4'],
  ]) {
    const result = detect(header)
    assert.ok(result.label.includes(format))
    assert.equal(result.inputKind, 'hex')
    assert.deepEqual(result.steps, [{ op: 'decompress' }])
    assert.doesNotMatch(result.preview, /private/)
  }
})
