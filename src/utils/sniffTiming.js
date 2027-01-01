const elapsed = n => Number.isSafeInteger(n) && n >= 0
const optional = n => n == null || elapsed(n)

// The HAR connect interval contains the socket, proxy and TLS handshakes.
// Draw either the parent or its children, never both on the same time axis.
export function sniffWaterfall(session) {
  const total = elapsed(session?.duration) ? session.duration : null
  const t = session?.timings
  const result = { total, rows: [], headers: null, firstBody: null }
  if (total == null || !t || ![t.blocked, t.send, t.wait, t.receive].every(elapsed)
    || ![t.dns, t.connect].every(optional)) return result

  const headers = t.blocked + (t.dns ?? 0) + (t.connect ?? 0) + t.send + t.wait
  const recorded = headers + t.receive
  if (recorded > total || (!session.streaming && recorded !== total)) return result
  result.headers = headers
  if (elapsed(t.firstBody) && t.firstBody >= headers && t.firstBody <= total) {
    result.firstBody = t.firstBody
  }
  let start = 0
  function add(key, label, ms, hint) {
    result.rows.push({ key, label, ms: ms ?? null, start, hint })
    start += ms ?? 0
  }
  add('blocked', '准备', t.blocked, '从收到请求到开始建连或取得可用连接，含本地处理')
  add('dns', 'DNS', t.dns, '本地解析目标或上游代理的地址')
  const children = [t.tcp, t.proxy, t.ssl]
  const split = children.every(optional) && t.tcp != null
  const nested = split ? t.tcp + (t.proxy ?? 0) + (t.ssl ?? 0) : 0
  if (split && t.connect != null && nested <= t.connect) {
    add('tcp', 'TCP', t.tcp, '与目标或上游代理建立连接')
    if (t.proxy != null) add('proxy', '代理协商', t.proxy, '与上游代理协商转发')
    add('ssl', 'TLS', t.ssl, '与目标站点进行 TLS 握手')
    if (nested < t.connect) add('ready', '连接就绪', t.connect - nested, '完成上游协议初始化')
  } else {
    add('connect', '连接', t.connect, '建立上游连接所用时间，旧记录可能包含 DNS')
  }
  add('send', '发送', t.send, '从连接就绪到提交请求正文')
  add('wait', '等待响应', t.wait, '从发送结束到收到完整响应头')
  add('receive', '接收', total - headers, '从收到响应头到本次记录结束')
  return result
}
