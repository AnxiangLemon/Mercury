import test from 'node:test'
import assert from 'node:assert/strict'
import { requestSharePreview } from '../src/utils/requestShare.js'
import { buildCurlCommand } from '../src/utils/requestCurl.js'
import { parseExportFile } from '../src/utils/requestExport.js'

const row = (key, value) => ({ key, value, enabled: true })

function example() {
  return {
    name: 'private-name',
    method: 'POST',
    url: '/items/{{region}}?token=private-token&sort=desc',
    params: [row('employee', 'private-id')],
    cookies: [row('session', 'private-cookie')],
    headers: [row('X-Badge', 'private-badge'), row('X-Trace', '{{trace}}')],
    auth: { type: 'apiKey', key: 'Custom', value: 'private-auth', keyIn: 'query' },
    settings: { proxyMode: 'custom', proxyUrl: 'http://private-username:{{secret}}@localhost', insecure: true },
    bodyType: 'json',
    body: '{"title":"保留","department":"private-dept","password":"private-password"}',
  }
}

test('cURL preview omits environment and proxy credentials, masks custom names and preserves the original', () => {
  const request = example()
  const before = structuredClone(request)
  const { text, filename, bytes } = requestSharePreview(request, 'curl', ' Employee, x-badge，Department ')
  assert.match(text, /^curl -X POST '\{\{baseUrl\}\}\/items\/\{\{region\}\}/)
  assert.doesNotMatch(text, /private-|localhost| -x | -k\b/)
  assert.match(text, /sort=desc/)
  assert.match(text, /X-Trace: \{\{trace\}\}/)
  assert.match(text, /保留/)
  assert.equal(bytes, Buffer.byteLength(text))
  assert.equal(filename, 'redacted-curl.txt')
  assert.deepEqual(request, before)

  const raw = buildCurlCommand(request, { variables: [row('secret', 'private-proxy')] })
  assert.match(raw, /private-auth/)
  assert.doesNotMatch(raw, / -k\b/)
  assert.match(raw, / -x 'http:\/\/private-username:private-proxy@localhost'/)
  request.settings.proxyUrl = '{{proxy}}'
  assert.match(buildCurlCommand(request, { variables: [row('proxy', '')] }), / -x ''/)
})

test('cURL preview handles API key headers, protocol-relative URLs and templates', () => {
  const req = example()
  req.auth.keyIn = 'header'
  for (const base of ['https://user:secret@server', '//user:secret@server', '{{host}}']) {
    req.url = base + '/orders'
    const { text } = requestSharePreview(req, 'curl')
    assert.doesNotMatch(text, /user:secret|private-auth|\{\{baseUrl\}\}/)
    assert.match(text, /\/orders/)
  }
})

test('JSON preview can be imported without private names, credentials or environment data', () => {
  const request = example()
  const { text, filename } = requestSharePreview(request, 'json', 'x-badge, employee, department')
  assert.doesNotMatch(text, /private-/)
  assert.equal(filename, 'redacted-mercury-request.json')
  const parsed = parseExportFile(text)
  assert.equal(parsed.type, 'request')
  assert.equal(JSON.parse(parsed.request.body).title, '保留')
  assert.equal(parsed.request.method, 'POST')
  assert.equal(request.auth.value, 'private-auth')
})

test('common X-prefixed private headers and extra fields are hidden in both formats', () => {
  const request = example()
  request.headers = ['X-CSRF', 'x-otp', 'X-JWT', 'X-SID', 'X-Email', 'X-Employee'].map(key => row(key, 'sample'))
  request.headers.push(row('X-Trace', 'keep-me'))
  for (const format of ['curl', 'json']) {
    const { text } = requestSharePreview(request, format, 'employee')
    assert.doesNotMatch(text, /sample/)
    assert.match(text, /keep-me/)
  }
})

test('failed previews never offer raw data or a truncated preview for sharing', () => {
  const req = example()
  for (const changes of [
    { url: '' },
    { method: 'GET\nprivate-data' },
    { url: '/private-data\0' },
    { body: '{"title":"' + '文'.repeat(180000) + '"}' },
  ]) {
    const result = requestSharePreview({ ...req, ...changes }, 'curl')
    assert.ok(result.error)
    assert.doesNotMatch(result.error, /private-/)
    assert.equal(result.text, undefined)
  }
})
