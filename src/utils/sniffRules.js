// 改包规则的选项与摘要。
export const RULE_ACTIONS = [
  { value: 'rewrite', label: '改写' },
  { value: 'breakpoint', label: '断点' },
  { value: 'mapLocal', label: '映射本地' },
  { value: 'mapRemote', label: '映射远程' },
  { value: 'block', label: '拦截' },
]

export const EDIT_TARGETS = [
  { value: 'url', label: 'URL' },
  { value: 'requestHeader', label: '请求头' },
  { value: 'requestBody', label: '请求体' },
  { value: 'status', label: '状态码' },
  { value: 'responseHeader', label: '响应头' },
  { value: 'responseBody', label: '响应体' },
]

const labelOf = (list, value) => list.find((item) => item.value === value)?.label || value

/** 列表里一眼能看懂的规则摘要 */
export function ruleSummary(rule) {
  switch (rule.action) {
    case 'rewrite':
      return [...new Set((rule.edits || []).map((edit) => labelOf(EDIT_TARGETS, edit.target)))].join('、') || '未添加修改'
    case 'breakpoint':
      return [rule.onRequest && '请求', rule.onResponse && '响应'].filter(Boolean).join('、') || '未选择时机'
    case 'mapRemote':
      return rule.target || '未填写目标'
    case 'mapLocal':
      return rule.file || `返回固定内容 ${rule.status || 200}`
    default:
      return '断开连接'
  }
}

export const ruleActionLabel = (action) => labelOf(RULE_ACTIONS, action)

/** 换行、逗号或分号分隔的列表 */
export function splitList(text) {
  return String(text || '').split(/[\n,，;；]+/).map((item) => item.trim()).filter(Boolean)
}

/** @returns {number[] | null} 非法时为 null */
export function parsePorts(text) {
  const ports = splitList(String(text).replace(/\s+/g, ',')).map(Number)
  if (!ports.length || ports.some((port) => !Number.isInteger(port) || port < 1 || port > 65535)) return null
  return [...new Set(ports)]
}
