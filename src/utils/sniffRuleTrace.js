import { RULE_ACTIONS } from './sniffRules.js'

const actions = new Map(RULE_ACTIONS.map(({ value, label }) => [value, label]))
const outcomes = new Map([
  ['matched', '命中'],
  ['missed', '未匹配'],
  ['disabled', '已停用'],
  ['notApplicable', '本阶段不适用'],
  ['unavailable', '命中，映射失败'],
])
const bodyResults = new Map([
  ['changed', '已改写正文'],
  ['unchanged', '正文无变化'],
  ['skipped', '已跳过正文改写'],
])

const measured = value => Number.isSafeInteger(value) && value >= 0
const duration = us => !measured(us) ? '—' : us < 1000 ? `${us} μs` : `${us / 1000} ms`

// Labels and timings always come from this capture, not the current editor.
export function describeRuleTrace(trace) {
  if (!trace) return { notice: '此会话没有规则执行记录' }
  if (!trace.enabled) return { notice: '抓取时规则总开关已关闭' }
  if (!trace.ruleCount) return { notice: '抓取时未配置规则' }

  const stages = ['request', 'response'].map(key => {
    const phase = trace[key]
    const label = key === 'request' ? '请求' : '响应'
    if (!phase) {
      const upgrade = trace.upgrade && (key === 'request' || !trace.response)
      return { label, skipped: upgrade ? 'WebSocket 升级，未执行' : '未执行' }
    }
    const rows = phase.rows.map(row => ({
      line: row.line,
      action: actions.get(row.action) || '未知动作',
      result: outcomes.has(row.result) ? row.result : 'unknown',
      label: outcomes.get(row.result) || '未知结果',
    }))
    return {
      label, rows,
      matched: phase.matched,
      elapsed: duration(phase.elapsedUs),
      body: bodyResults.get(phase.body),
      omitted: Math.max(0, phase.visited - rows.length),
      remaining: Math.max(0, trace.ruleCount - phase.visited),
    }
  })
  const phases = [trace.request, trace.response].filter(Boolean)
  const total = phases.length && phases.every(phase => measured(phase.elapsedUs))
    ? phases.reduce((sum, phase) => sum + phase.elapsedUs, 0)
    : null
  return { stages, elapsed: duration(total) }
}
