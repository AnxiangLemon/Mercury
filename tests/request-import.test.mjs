import test from 'node:test'
import assert from 'node:assert/strict'
import { parseCurl, parsePostmanCollection } from '../src/utils/requestImport.js'
import { buildRequestData } from '../src/composables/request/helpers.js'

function flatten(tree, out = []) {
  for (const n of tree) {
    if (n.type === 'folder') flatten(n.children, out)
    else out.push(n)
  }
  return out
}

test('postman keeps {{base_url}} prefix and full-variable URLs', () => {
  const doc = {
    info: { name: 't' },
    variable: [{ key: 'base_url', value: 'http://127.0.0.1:9725' }],
    item: [
      { name: 'a', request: { method: 'POST', url: '{{base_url}}/api/x?q=1', body: { mode: 'raw', raw: '{{prepare_body}}', options: { raw: { language: 'json' } } } } },
      { name: 'b', request: { method: 'POST', url: '{{request_url}}' } },
      { name: 'c', request: { url: { raw: 'https://h.example.com:8443/v1/users/:id', protocol: 'https', host: ['h', 'example', 'com'], port: '8443', path: ['v1', 'users', ':id'], variable: [{ key: 'id', value: '7' }], query: [{ key: 'off', value: '1', disabled: true }] } } },
    ],
  }
  const parsed = parsePostmanCollection(doc)
  const [a, b, c] = flatten(parsed.tree)
  assert.equal(a.url, '{{base_url}}/api/x')
  assert.deepEqual(a.params, [{ key: 'q', value: '1', enabled: true }])
  assert.equal(a.body, '{{prepare_body}}')
  assert.equal(b.url, '{{request_url}}')
  assert.equal(c.url, 'https://h.example.com:8443/v1/users/7')
  assert.deepEqual(c.params, [{ key: 'off', value: '1', enabled: false }])
  assert.equal(parsed.baseUrl, '')

  const { url } = buildRequestData(a, { baseUrl: 'https://other.example', variables: parsed.variables })
  assert.equal(url, 'http://127.0.0.1:9725/api/x?q=1')
})

test('postman inherits collection/folder auth and keeps scripts with a warning', () => {
  const doc = {
    auth: { type: 'bearer', bearer: [{ key: 'token', value: '{{tok}}' }] },
    event: [{ listen: 'prerequest', script: { exec: ['console.log(1)'] } }],
    item: [
      { name: 'f', auth: { type: 'basic', basic: [{ key: 'username', value: 'u' }] }, item: [{ name: 'in-folder', request: { url: 'https://x' } }] },
      { name: 'top', request: { url: 'https://x' }, event: [{ listen: 'test', script: { exec: ['pm.test("x", () => {})'] } }] },
      { name: 'none', request: { url: 'https://x', auth: { type: 'noauth' } } },
    ],
  }
  const parsed = parsePostmanCollection(doc)
  const [inFolder, top, none] = flatten(parsed.tree)
  assert.equal(inFolder.auth.type, 'basic')
  assert.equal(top.auth.type, 'bearer')
  assert.equal(top.auth.token, '{{tok}}')
  assert.equal(none.auth.type, 'none')
  assert.equal(top.postmanScripts.test, 'pm.test("x", () => {})')
  assert.match(parsed.warnings[0], /脚本/)
})

test('json bodies keep 64-bit integers on import', () => {
  const parsed = parsePostmanCollection({ item: [{ name: 'n', request: { method: 'POST', url: 'https://x', body: { mode: 'raw', raw: '{"id":12345678901234567890}', options: { raw: { language: 'json' } } } } }] })
  assert.match(flatten(parsed.tree)[0].body, /12345678901234567890/)
})

test('nested Postman collection preserves request URLs, headers and scripts', () => {
  const preRequest = { listen: 'prerequest', script: { exec: ["console.log('prepare')"] } }
  const requestTest = { listen: 'test', script: { exec: ["console.log('check response')"] } }
  const collection = {
    variable: [{ key: 'base_url', value: 'https://example.test' }],
    item: [
      {
        name: 'Submission',
        item: [
          {
            name: 'Prepare',
            request: { method: 'POST', url: '{{base_url}}/api/prepare' },
            event: [preRequest],
          },
          {
            name: 'Submit',
            request: {
              method: 'POST',
              url: '{{request_url}}',
              header: [{ key: 'User-Agent', value: '{{client_user_agent}}' }],
            },
            event: [requestTest],
          },
          {
            name: 'Finish',
            request: { method: 'POST', url: '{{base_url}}/api/finish' },
            event: [requestTest],
          },
        ],
      },
      {
        name: 'Operations',
        item: [
          { name: 'Health', request: { url: '{{base_url}}/api/health' } },
          { name: 'List', request: { url: '{{base_url}}/api/operations' } },
        ],
      },
    ],
  }

  const parsed = parsePostmanCollection(JSON.stringify(collection))
  const reqs = flatten(parsed.tree)
  assert.equal(reqs.length, 5)
  assert.equal(reqs[0].url, '{{base_url}}/api/prepare')
  assert.equal(reqs[1].url, '{{request_url}}')
  assert.equal(reqs[1].headers.find((h) => h.key === 'User-Agent').value, '{{client_user_agent}}')
  assert.equal(reqs[4].method, 'GET')
  assert.equal(reqs[4].url, '{{base_url}}/api/operations')
  assert.deepEqual(parsed.variables, collection.variable)
  assert.equal(reqs[0].postmanScripts.prerequest, preRequest.script.exec[0])
  assert.equal(reqs[1].postmanScripts.test, requestTest.script.exec[0])
  assert.equal(reqs.filter((r) => r.postmanScripts).length, 3)
  assert.equal(parsed.warnings.length, 1)
  assert.match(parsed.warnings[0], /3 个请求带有 Postman 脚本/)
})

test('curl keeps host and preserves whitespace inside quoted bodies', () => {
  const req = parseCurl(`curl 'https://api.example.com/v1/a?x=1' \\
  -H 'Content-Type: text/plain' \\
  --data-raw 'line one
  two  spaces'`)
  assert.equal(req.url, 'https://api.example.com/v1/a')
  assert.deepEqual(req.params, [{ key: 'x', value: '1', enabled: true }])
  assert.equal(req.method, 'POST')
  assert.equal(req.bodyType, 'raw')
  assert.equal(req.body, 'line one\n  two  spaces')
})

test('curl handles shell quote concatenation, cookies and value flags', () => {
  const req = parseCurl(`curl -o out.txt --max-time 5 -b 'sid=1; t=2' -A ua 'https://h/p' -d 'it'\\''s'`)
  assert.equal(req.url, 'https://h/p')
  assert.equal(req.body, "it's")
  assert.deepEqual(req.cookies.map((c) => c.key), ['sid', 't'])
  assert.equal(req.headers.find((h) => h.key === 'User-Agent').value, 'ua')
})

test('curl parses Chrome "copy as cURL (cmd)" output', () => {
  const req = parseCurl('curl ^"https://h/api^" ^\n  -H ^"content-type: application/json^" ^\n  --data-raw ^"^{^\\^"a^\\^":1^}^"')
  assert.equal(req.url, 'https://h/api')
  assert.equal(req.bodyType, 'json')
  assert.equal(JSON.parse(req.body).a, 1)
})

test('curl -d without content-type is treated as urlencoded form', () => {
  const req = parseCurl(`curl https://h/login -d 'u=a%20b&p=2'`)
  assert.equal(req.bodyType, 'form')
  assert.deepEqual(req.formRows.map((r) => [r.key, r.value]), [['u', 'a b'], ['p', '2']])
})

test('openapi export strips host and {{var}} prefixes from request URLs', async () => {
  const { openApiPathFromUrl } = await import('../src/utils/swagger.js')
  assert.equal(openApiPathFromUrl('https://h.example.com:8443/v1/a?x=1'), '/v1/a')
  assert.equal(openApiPathFromUrl('{{base_url}}/api/x'), '/api/x')
  assert.equal(openApiPathFromUrl('/plain'), '/plain')
  assert.equal(openApiPathFromUrl('{{only_var}}'), '/')
})

test('single exported request can be parsed back', async () => {
  const { serializeRequest, parseExportFile } = await import('../src/utils/requestExport.js')
  const parsed = parseExportFile(JSON.stringify(serializeRequest({ id: 'r1', type: 'request', name: 'n', method: 'GET', url: '/a' })))
  assert.equal(parsed.type, 'request')
  assert.equal(parsed.request.url, '/a')
})

test('OpenAPI 换入本地引用、操作级覆盖与 schema 示例，保留 0 和 false', async () => {
  const { parseSwagger } = await import('../src/utils/swagger.js')
  const { tree } = parseSwagger({
    openapi: '3.1.0',
    components: {
      parameters: {
        Item: { in: 'path', name: 'id', schema: { default: 0 } },
        Limit: { in: 'query', name: 'limit', schema: { default: 20 } },
        Header: { in: 'header', name: 'X-Active', schema: { examples: [false] } },
      },
      requestBodies: {
        Write: { content: { 'application/json': { schema: { $ref: '#/components/schemas/a~1b~0c' } } } },
      },
      schemas: { 'a/b~c': { example: { title: '新建' } } },
    },
    paths: {
      '/items/{id}': {
        parameters: [{ $ref: '#/components/parameters/Item' }, { in: 'query', name: 'limit', example: 1 }],
        post: {
          parameters: [{ $ref: '#/components/parameters/Limit' }, { $ref: '#/components/parameters/Header' }],
          requestBody: { $ref: '#/components/requestBodies/Write' },
        },
      },
    },
  })
  const [request] = flatten(tree)
  assert.equal(request.url, '/items/0')
  assert.deepEqual(request.params, [{ key: 'limit', value: '20', enabled: true }])
  assert.equal(request.headers[0].value, 'false')
  assert.deepEqual(JSON.parse(request.body), { title: '新建' })
})

test('Swagger 2 本地 body 引用可用，循环和外部引用仅警告并保留其余参数', async () => {
  const { parseSwagger } = await import('../src/utils/swagger.js')
  const { tree, warnings } = parseSwagger({
    swagger: '2.0',
    definitions: { Form: { example: { label: 'demo' } } },
    parameters: {
      Loop: { $ref: '#/parameters/Loop' },
      Body: { name: 'body', in: 'body', schema: { $ref: '#/definitions/Form' } },
    },
    paths: {
      '/items': {
        post: {
          parameters: [
            { $ref: '#/parameters/Body' }, { $ref: '#/parameters/Loop' },
            { $ref: 'remote.json#/parameters/none' }, { in: 'query', name: 'sort', default: 'asc' },
          ],
        },
      },
    },
  })
  const [request] = flatten(tree)
  assert.deepEqual(JSON.parse(request.body), { label: 'demo' })
  assert.deepEqual(request.params, [{ key: 'sort', value: 'asc', enabled: true }])
  assert.ok(warnings?.length)
})
