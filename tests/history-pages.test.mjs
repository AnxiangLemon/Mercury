import test from 'node:test'
import assert from 'node:assert/strict'
import { record, filterRows, anonymousHar } from '../src/utils/traffic.js'

const item = record({ id: 1, at: 1700000000000, method: 'GET', statusCode: 200, durationMs: 5.31, url: 'https://user:password@private.example/api/data?id=42#hash' })

test('本机记录只显示协议、站点与路径，过滤器支持多个词', () => {
  assert.equal(item.url, 'https://private.example/api/data')
  assert.deepEqual(filterRows([item], 'GET  data', '2'), [item])
  assert.deepEqual(filterRows([item], 'data', '4'), [])
  assert.equal(record({ url: 'file:///local' }).url, '')
  assert.equal(record({ at: 'unknown' }).at, '')
})
test('HAR 摘要为每个站点分配临时编号，移除来源的全部私有字段', () => {
  const another = record({ url: 'https://example.org/a', method: 'sensitive', protocol: 'sensitive' })
  const result = anonymousHar([item, { ...item, body: 'sensitive' }, another])
  const data = JSON.stringify(result)
  assert.doesNotMatch(data, /private|example|password|data|sensitive|hash|id=42/)
  assert.equal(result.log.entries[0].request.url, result.log.entries[1].request.url)
  assert.notEqual(result.log.entries[0].request.url, result.log.entries[2].request.url)
  assert.equal(result.log.entries[0].response.status, 200)
  assert.equal(result.log.entries[0].time, 5.3)
  assert.deepEqual(result.log.entries[0].timings, {
    blocked: -1, dns: -1, connect: -1, ssl: -1,
    send: 0, wait: 0, receive: 0, _mercuryUnattributed: 5.3,
  })
  assert.equal(result.log.entries[2].request.method, 'OTHER')
})
test('HAR 摘要保留数值大小和各阶段实际耗时，不补造缺失的测量', () => {
  const row = record({url:'https://example.org/a', method:'GET', durationMs:50, bytes:1024, phases:{send:2,wait:8,receive:40,ssl:'private',unknown:9}})
  const e = anonymousHar([row]).log.entries[0]
  assert.equal(e.response.content.size, 1024)
  assert.deepEqual(e.timings, {blocked:-1,dns:-1,connect:-1,ssl:-1,send:2,wait:8,receive:40})
})
