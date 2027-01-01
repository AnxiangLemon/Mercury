import test from 'node:test'
import assert from 'node:assert/strict'
import { describeRuleTrace } from '../src/utils/sniffRuleTrace.js'

const trace = {
  enabled: true, ruleCount: 3,
  request: {
    elapsedUs: 25, visited: 3, matched: 1,
    rows: [
      { line: 1, action: 'rewrite', result: 'matched' },
      { line: 2, action: 'block', result: 'missed' },
      { line: 3, action: 'mapLocal', result: 'disabled' },
    ],
  },
  response: {
    elapsedUs: 11, visited: 3, matched: 0, body: 'skipped',
    rows: [{ line: 1, action: 'rewrite', result: 'notApplicable' }],
  },
}

test('规则详情区分阶段、已命中、未匹配、停用、跳过和省略的记录', () => {
  const view = describeRuleTrace(trace)
  assert.equal(view.elapsed, '36 μs')
  const [req, res] = view.stages
  assert.equal(req.label, '请求')
  assert.equal(res.label, '响应')
  assert.deepEqual(req.rows.map(r => [r.line, r.action, r.label]), [
    [1, '改写', '命中'], [2, '拦截', '未匹配'], [3, '映射本地', '已停用'],
  ])
  assert.equal(res.rows[0].label, '本阶段不适用')
  assert.equal(res.body, '已跳过正文改写')
  assert.equal(res.omitted, 2)
  assert.equal(res.remaining, 0)
})

test('未测阶段不显示为零，短路后续未执行的规则与未展示记录区分', () => {
  const request = {
    elapsedUs: 0, visited: 1, matched: 1,
    rows: [{ line: 1, action: 'block', result: 'matched' }],
  }
  const view = describeRuleTrace({ ...trace, request, response: null })
  assert.equal(view.elapsed, '0 μs')
  assert.equal(view.stages[0].remaining, 2)
  assert.equal(view.stages[0].omitted, 0)
  assert.equal(view.stages[1].skipped, '未执行')
  assert.equal(describeRuleTrace({ ...trace, request: { ...request, elapsedUs: null } }).elapsed, '—')
  assert.equal(describeRuleTrace({ ...trace, request: { ...request, elapsedUs: 999 } }).elapsed, '1.01 ms')
  const upgrade = describeRuleTrace({ enabled: true, ruleCount: 1, upgrade: true })
  assert.equal(upgrade.elapsed, '—')
  assert.ok(upgrade.stages.every(item => item.skipped.includes('WebSocket')))
})

test('旧历史、总开关关闭、空规则与未知动作使用不同的安全文案', () => {
  assert.match(describeRuleTrace().notice, /没有规则执行记录/)
  assert.match(describeRuleTrace({ enabled: false }).notice, /已关闭/)
  assert.match(describeRuleTrace({ enabled: true, ruleCount: 0 }).notice, /未配置/)
  const request = { ...trace.request, rows: [{ line: 1, action: 'canary', result: 'canary' }] }
  assert.doesNotMatch(JSON.stringify(describeRuleTrace({ ...trace, request })), /canary/)
})
