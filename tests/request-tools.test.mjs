import test from 'node:test'
import assert from 'node:assert/strict'
import { buildQueryString, buildRequestData } from '../src/composables/request/helpers.js'
import { buildCurlCommand } from '../src/utils/requestCurl.js'
import { formatResponseBody } from '../src/utils/responseFormat.js'
import { applyAuth } from '../src/utils/requestAuth.js'

const env = {
  baseUrl: 'https://api.example.com/',
  variables: [
    { key: 'ver', value: 'v1' },
    { key: 'token', value: 'abc 123' },
    { key: 'uid', value: '42' },
    { key: 'sid', value: 's-1' },
  ],
}

function sampleRequest() {
  return {
    method: 'POST',
    url: '/api/{{ver}}/sign?raw=1',
    params: [{ key: 'token', value: '{{token}}', enabled: true }],
    headers: [
      { key: 'X-Trace', value: '{{uid}}', enabled: true },
      { key: 'content-type', value: 'text/plain', enabled: true },
    ],
    cookies: [{ key: 'sid', value: '{{sid}}', enabled: true }],
    auth: { type: 'bearer', token: '{{token}}' },
    bodyType: 'json',
    body: '{"uid":"{{uid}}"}',
  }
}

test('query params expand environment variables before URL encoding', () => {
  const qs = buildQueryString(
    [
      { key: 'token', value: '{{token}}', enabled: true },
      { key: 'skip', value: '{{token}}', enabled: false },
    ],
    env.variables,
  )
  assert.equal(qs, 'token=abc%20123')
  assert.ok(!qs.includes('%7B%7B'))
})

test('buildRequestData resolves params, auth, cookies, headers and body consistently', () => {
  const data = buildRequestData(sampleRequest(), env)
  assert.equal(data.url, 'https://api.example.com/api/v1/sign?raw=1&token=abc%20123')
  assert.equal(data.headers.Authorization, 'Bearer abc 123')
  assert.equal(data.headers['X-Trace'], '42')
  assert.equal(data.headers['content-type'], 'text/plain')
  assert.equal(data.headers.Cookie, 'sid=s-1')
  assert.equal(data.body, '{"uid":"42"}')
})

test('buildRequestData falls back to JSON content type only when absent (case-insensitive)', () => {
  const req = sampleRequest()
  req.headers = [{ key: 'Content-Type', value: 'application/vnd.api+json', enabled: true }]
  const data = buildRequestData(req, env)
  assert.equal(data.headers['Content-Type'], 'application/vnd.api+json')
  assert.equal(Object.keys(data.headers).filter((k) => k.toLowerCase() === 'content-type').length, 1)
})

test('curl export uses the same resolved URL, headers and body', () => {
  const curl = buildCurlCommand(sampleRequest(), env)
  assert.ok(curl.startsWith("curl -X POST 'https://api.example.com/api/v1/sign?raw=1&token=abc%20123'"))
  assert.ok(curl.includes("-H 'Authorization: Bearer abc 123'"))
  assert.ok(curl.includes("-H 'Cookie: sid=s-1'"))
  assert.ok(curl.includes("--data-raw '{\"uid\":\"42\"}'"))
})

test('curl export escapes single quotes for POSIX shells', () => {
  const req = sampleRequest()
  req.bodyType = 'raw'
  req.body = "it's"
  const curl = buildCurlCommand(req, env)
  assert.ok(curl.includes("--data-raw 'it'\\''s'"))
})

test('response formatting preserves big integers and duplicate keys', () => {
  const { text, isJson } = formatResponseBody('{"id":9007199254740993123,"a":1,"a":2}')
  assert.equal(isJson, true)
  assert.ok(text.includes('9007199254740993123'))
  assert.equal((text.match(/"a":/g) || []).length, 2)
  assert.ok(text.includes('\n'))
})

test('response formatting leaves non-JSON and invalid JSON untouched', () => {
  assert.deepEqual(formatResponseBody('<html>ok</html>'), {
    text: '<html>ok</html>',
    isJson: false,
  })
  assert.deepEqual(formatResponseBody('{"x":}'), { text: '{"x":}', isJson: false })
  assert.deepEqual(formatResponseBody('[]'), { text: '[]', isJson: true })
})

test('basic auth encodes UTF-8 credentials instead of throwing', () => {
  const { headers } = applyAuth({ type: 'basic', username: '用户', password: '密码' })
  const expected = Buffer.from('用户:密码', 'utf8').toString('base64')
  assert.equal(headers.Authorization, `Basic ${expected}`)
})
