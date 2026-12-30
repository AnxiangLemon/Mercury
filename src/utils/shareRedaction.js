import { createDefaultAuth } from './requestAuth.js'

const MASK = '***'
const sensitiveNames = new Set([
  'auth', 'key', 'sid', 'jwt', 'pwd', 'pass', 'passphrase', 'passcode', 'pin', 'otp', 'sign', 'sig', 'csrf', 'xsrf', 'codeverifier',
  'username', 'email', 'phone', 'mobile', 'creditcard', 'cardnumber', 'cvv',
  'referer', 'location', 'forwarded', 'xforwardedfor', 'xrealip',
  '密码', '口令', '密钥', '手机号', '身份证号',
])
const sensitivePattern = /authorization|authentication|cookie|token|password|passwd|secret|apikey|privatekey|accesskey|signature|credential|(?:session(?:id|key)?|appkey|authkey|xauth)$/

function normalized(key) {
  return String(key ?? '').normalize('NFKC').toLowerCase().replace(/[\s._-]/g, '')
}

function fieldMatcher(extraFields) {
  const extra = new Set(extraFields.map(normalized).filter(Boolean))
  const matches = name => sensitiveNames.has(name) || sensitivePattern.test(name) || extra.has(name)
  // 自定义请求头常带 X- 前缀，嵌套表单常见 user[password]、user.phone 等写法。
  return key => {
    const name = normalized(key)
    if (matches(name) || (/^\s*x[-_]/i.test(key) && matches(name.slice(1)))) return true
    return /[.\[\]]/.test(key) && key.split(/[.\[\]]/).some(part => matches(normalized(part)))
  }
}

function safeValue(key, value, sensitive) {
  if (sensitive(key) || typeof value !== 'string') return MASK
  // 跨字段嵌套的链接、序列化对象及多行头无法按外层字段名可靠判断。
  if (/^\s*(?:Bearer\s|Basic\s|\[|\{(?!\{))|[\r\n]|[?&][^=?&]*=|:\/\/[^/]*@/i.test(value)) return MASK
  return value
}

function redactPairs(text, sensitive) {
  // 用解码后的键值判断，普通参数保留原样，包括 {{变量}}、重复项和转义方式。
  const decode = value => decodeURIComponent(value.replaceAll('+', ' '))
  return text.split('&').map(pair => {
    const index = pair.indexOf('=')
    if (index < 0) return pair
    const key = pair.slice(0, index)
    const value = pair.slice(index + 1)
    try {
      if (!pair.includes(';') && safeValue(decode(key), decode(value), sensitive) !== MASK) return pair
    } catch { /* 不完整的编码也隐藏原值 */ }
    return key + '=' + MASK
  }).join('&')
}

function redactUrl(url, sensitive) {
  // 不用 new URL()，请求可为相对路径，开头还可能保留 {{baseUrl}}。
  const raw = String(url ?? '').trim().split('#', 1)[0]
  const start = raw.indexOf('?')
  const path = (start < 0 ? raw : raw.slice(0, start)).replace(/^((?:[^/]+:)?\/\/)?[^/]*@/, '$1')
  if (start < 0) return path
  return path + '?' + redactPairs(raw.slice(start + 1), sensitive)
}

// 校验后按 token 遮盖字段值，保留原始大整数、重复键与排版。敏感对象整段替换。
function redactJson(text, sensitive) {
  try { JSON.parse(text) } catch { return '' }
  const tokens = /("(?:\\.|[^"\\])*")(\s*:)?|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null|\S/g
  let maskNext = false
  let skipDepth = 0
  return text.replace(tokens, (token, quoted, colon) => {
    const opening = token === '{' || token === '['
    if (skipDepth) {
      if (opening) skipDepth++
      if (token === '}' || token === ']') skipDepth--
      return ''
    }
    if (maskNext) {
      maskNext = false
      if (opening) skipDepth++
      return JSON.stringify(MASK)
    }
    if (colon) maskNext = sensitive(JSON.parse(quoted))
    else if (quoted && safeValue('', JSON.parse(quoted), sensitive) === MASK) return JSON.stringify(MASK)
    return token
  })
}

function redactBody(body, type, sensitive) {
  if (!body || typeof body !== 'string') return ''
  if (/^\s*[\[{]/.test(body)) return redactJson(body, sensitive)
  if (type === 'application/x-www-form-urlencoded' && body.split(/[&;]/).every(pair => /^[^=\s]+=.*/.test(pair))) {
    return redactPairs(body, sensitive)
  }
  return ''
}

function contentType(headers) {
  const header = Object.entries(headers).find(([key]) => key.trim().toLowerCase() === 'content-type')
  return String(header?.[1] ?? '').split(';', 1)[0].trim().toLowerCase()
}

/** 对 buildRequestData 的结果做脱敏。自定义 API Key 的名称需由调用方传入 extraFields。 */
export function redactRequestData(data, extraFields = []) {
  const sensitive = fieldMatcher(extraFields)
  const headers = data.headers || {}
  return {
    url: redactUrl(data.url, sensitive),
    headers: Object.fromEntries(Object.entries(headers).map(([key, value]) => [key, safeValue(key, value, sensitive)])),
    body: redactBody(data.body, contentType(headers), sensitive),
    bodyBase64: '',
  }
}

/** 仅复制可分享的请求字段，排除历史、脚本、代理、文件名和切换正文类型后残留的输入。 */
export function redactRequest(req, extraFields = []) {
  const sensitive = fieldMatcher([...extraFields, req.auth?.key])
  const rows = values => (values || []).map(row => {
    const key = String(row.key ?? '')
    return { key, value: safeValue(key, row.value, sensitive), enabled: row.enabled !== false }
  })
  const headers = rows(req.headers)
  const mime = contentType(Object.fromEntries(headers.filter(row => row.enabled).map(row => [row.key, row.value])))
  const form = req.bodyType === 'form'
  const body = ['json', 'raw'].includes(req.bodyType) ? redactBody(req.body, mime, sensitive) : ''
  return {
    id: 'req_shared',
    type: 'request',
    name: '已脱敏请求',
    method: req.method || 'GET',
    url: redactUrl(req.url, sensitive),
    params: rows(req.params),
    headers,
    cookies: [],
    auth: createDefaultAuth(),
    settings: { bodyOnGet: !!req.settings?.bodyOnGet },
    bodyType: form ? 'form' : body ? req.bodyType : 'none',
    body,
    formRows: form ? rows(req.formRows) : [],
  }
}
