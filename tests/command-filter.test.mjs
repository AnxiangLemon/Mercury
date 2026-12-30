import assert from 'node:assert/strict'
import test from 'node:test'
import { filterCommands } from '../src/utils/commandFilter.js'
import { APP_MODULES, COMPONENTS } from '../src/constants.js'

const items = [
  { title: '请求历史', hint: 'Client' },
  { title: 'Client', hint: 'HTTP 请求' },
  { title: 'gRPC 客户端', hint: 'Client' },
]

test('标题命中排在说明命中之前', () => {
  assert.deepEqual(filterCommands(items, 'client').map((i) => i.title), ['Client', '请求历史', 'gRPC 客户端'])
})

test('多个词需要全部命中', () => {
  assert.deepEqual(filterCommands(items, 'GRPC client').map((i) => i.title), ['gRPC 客户端'])
  assert.deepEqual(filterCommands(items, 'client 不存在'), [])
})

test('空查询按原顺序返回并受数量限制', () => {
  assert.deepEqual(filterCommands(items, ' ', 2), items.slice(0, 2))
})

test('中英文检索都先打开 Diagnostics，精确操作名仍然优先', () => {
  const commands = [...APP_MODULES, { title: '打开诊断文件' }, { title: '抓包与诊断清单' }]
  const diagnostics = APP_MODULES.find(item => item.id === COMPONENTS.DIAGNOSTICS)
  assert.equal(diagnostics.title, 'Diagnostics')
  for (const query of ['diagnostics', 'DIAG', '  诊断  ', '诊断 Client', '诊断 PCAP']) {
    assert.equal(filterCommands(commands, query)[0], diagnostics)
  }
  assert.equal(filterCommands(commands, '打开诊断文件')[0].title, '打开诊断文件')
  assert.deepEqual(new Set(APP_MODULES.map(item => item.id)), new Set(Object.values(COMPONENTS)))
})
