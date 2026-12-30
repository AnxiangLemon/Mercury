import test from 'node:test'
import assert from 'node:assert/strict'
import { buildRequestData } from '../src/composables/request/helpers.js'
import { redactRequest, redactRequestData } from '../src/utils/shareRedaction.js'
import { parseExportFile, serializeRequest } from '../src/utils/requestExport.js'

const kv = (key, value, enabled = true) => ({ key, value, enabled })

test('request sharing omits private metadata, disabled secrets and inactive bodies without editing the source', () => {
  const req = {
    id: 'private-id', type: 'request', name: 'POST ?token=private', method: 'POST',
    url: 'https://private:private@example.org/items?%74oken=private&q=ok#private',
    params: [kv('page', '3'), kv('X-Auth-Token', 'private', false)],
    headers: [kv('Accept', 'application/json'), kv('Proxy-Authorization', 'private'), kv('X-Project', 'private')],
    cookies: [kv('language', 'private')], auth: { type: 'apiKey', key: 'X-Project', value: 'private' },
    settings: { bodyOnGet: true, proxyMode: 'custom', proxyUrl: 'https://private@localhost' },
    postmanScripts: ['private'], description: 'private', response: { body: 'private' }, history: ['private'],
    bodyType: 'form', body: 'private', bodyBase64: 'private', bodyFileName: 'private.txt',
    formRows: [kv('user[password]', 'private'), kv('accountRef', 'private'), kv('page', '1')],
  }
  const before = structuredClone(req)
  const shared = redactRequest(req, ['account_ref'])
  assert.doesNotMatch(JSON.stringify(shared), /private/)
  assert.equal(shared.url, 'https://example.org/items?%74oken=***&q=ok')
  assert.equal(shared.auth.type, 'none')
  assert.equal(shared.settings.bodyOnGet, true)
  assert.deepEqual(shared.params, [kv('page', '3'), kv('X-Auth-Token', '***', false)])
  assert.equal(shared.headers[0].value, 'application/json')
  assert.equal(shared.formRows[2].value, '1')
  assert.deepEqual(parseExportFile(serializeRequest(shared)).request, shared)
  shared.formRows[2].value = 'changed'
  shared.headers[0].value = 'changed'
  assert.deepEqual(req, before)
})

test('expanded request masks credentials in merged headers, encoded/repeated queries and forms', () => {
  const data = buildRequestData({
    method: 'POST', url: '/v1?api_key=private&API-KEY=private&public=1',
    params: [kv('refresh_token', '{{token}}'), kv('q', '示例')],
    auth: { type: 'apiKey', key: 'CustomField', keyIn: 'query', value: '{{token}}' },
    headers: [kv('aUtHoRiZaTiOn', 'Bearer {{token}}'), kv('Set-Cookie', 'private'), kv('X-Csrf-Token', 'private')],
    cookies: [kv('test', 'private')], bodyType: 'form',
    formRows: [kv('user.password', 'private'), kv('custom_field', 'private'), kv('color', 'blue')],
  }, { baseUrl: 'https://private@api.example', variables: [{ key: 'token', value: 'private' }] })
  const before = structuredClone(data)
  const shared = redactRequestData(data, ['custom-field'])
  assert.doesNotMatch(JSON.stringify(shared), /private/)
  assert.equal(shared.headers.Cookie, '***')
  assert.equal(shared.headers['Content-Type'], 'application/x-www-form-urlencoded')
  assert.equal(shared.body, 'user.password=***&custom_field=***&color=blue')
  assert.equal(new URL(shared.url).searchParams.get('q'), '示例')
  assert.ok(shared.url.includes('api_key=***&API-KEY=***&public=1'))
  assert.deepEqual(before, data)
})

test('JSON masking handles escaped keys and nested sensitive objects while preserving large integers and duplicate fields', () => {
  const body = '{"n":9007199254740993123,"n":1,"pass\\u0077ord":{"details":[true,"private",{"x":"private"}]},"rows":[{"e-mail":"private","tenantId":42,"label":"{{label}}"}]}'
  const shared = redactRequest({ url: '{{baseUrl}}/v1?sid=private', bodyType: 'json', body }, ['Tenant-ID'])
  assert.equal(shared.url, '{{baseUrl}}/v1?sid=***')
  assert.equal(shared.bodyType, 'json')
  assert.ok(shared.body.includes('"n":9007199254740993123,"n":1'))
  assert.deepEqual(JSON.parse(shared.body).rows, [{ 'e-mail': '***', tenantId: '***', label: '{{label}}' }])
  assert.equal(JSON.parse(shared.body).password, '***')
  assert.doesNotMatch(JSON.stringify(shared), /private/)
})

test('opaque, malformed, scalar and binary body content is omitted', () => {
  for (const body of ['private', '{"token":"private"', '"private"', '<xml>private</xml>']) {
    const shared = redactRequestData({ body, bodyBase64: 'private' })
    assert.equal(shared.body, '')
    assert.equal(shared.bodyBase64, '')
  }
  const binary = redactRequest({ bodyType: 'binary', bodyBase64: 'private', body: '{"data":"private"}' })
  assert.equal(binary.bodyType, 'none')
  assert.doesNotMatch(JSON.stringify(binary), /private/)
  const form = redactRequestData({ headers: { 'Content-Type': 'application/x-www-form-urlencoded' }, body: 'private' })
  assert.equal(form.body, '')
})

test('sharing hides nested redirects and credentials in URL-valued headers', () => {
  const shared = redactRequestData({
    url: '//u:private@example.org/path?return=https%3A%2F%2Fb.org%2F%3Ftoken%3Dprivate',
    headers: { Referer: 'https://example.org/private', Custom: 'https://u:private@a.org', Accept: 'text/plain' },
  })
  assert.equal(shared.url, '//example.org/path?return=***')
  assert.equal(shared.headers.Accept, 'text/plain')
  assert.doesNotMatch(JSON.stringify(shared), /private/)
})

test('URL templates and custom schemes retain safe placeholders but remove userinfo and array credentials', () => {
  for (const scheme of ['{{scheme}}://', 'custom+https://', '//', '']) {
    const shared = redactRequestData({
      url: scheme + 'private:private@host/route?token%5B%5D=private&q={{query}}&page=1&page=2',
      headers: { 'X-Secret-Token': 'private', 'Set-Cookie': 'private', 'Secret-Key': 'private', 'X-Token-Value': 'private' },
    })
    assert.equal(shared.url, scheme + 'host/route?token%5B%5D=***&q={{query}}&page=1&page=2')
    assert.doesNotMatch(JSON.stringify(shared), /private/)
  }
})
