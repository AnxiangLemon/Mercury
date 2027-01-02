import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { compileScript, parse } from 'vue/compiler-sfc'
import { loadModule } from './load-module.mjs'
import { captureHealthGroups, readCaptureHealth } from '../src/utils/captureHealth.js'

const healthy = {
  port: 8888, running: true, systemProxyState: 'active', transparentMode: false,
  elevated: false, helperConnected: false, shimRunning: false, windivertReady: false,
  mitmEnabled: true, certInstalled: true, certExists: true, sslPatterns: 3,
  upstreamEnabled: true, upstreamBypass: 2, rulesEnabled: true, enabledRuleCount: 2,
  requestCount: 7, lastRequestAt: '2025-03-01T00:02:03Z', storeBytes: 1024,
  storeLimit: 8192, storeFull: false, historyError: false, historyCount: 50,
  historyLimit: 100, sessionLimit: 50000, persistBodies: true,
}

function rows(overrides = {}, configuredSsl = false) {
  const groups = captureHealthGroups({ ...healthy, ...overrides }, configuredSsl)
  return Object.fromEntries(groups.flatMap(g => g.rows.map(row => [row.label, row])))
}

test('诊断区分正常、停用、异常和证据不足，运行时按实际解密状态判定', () => {
  const normal = rows()
  assert.match(normal.代理监听.detail, /8888/)
  assert.equal(normal.系统代理.state, 'ok')
  assert.equal(normal.透明抓包.state, 'off')
  assert.equal(normal.权限助手.state, 'off')
  assert.equal(normal['HTTPS 解密'].state, 'ok')
  assert.match(normal.历史记录.detail, /50 条.*100 条/)
  assert.match(normal.最近请求.detail, /7 条.*2025/)
  assert.match(normal.存储额度.detail, /1 KB.*8 KB/)
  const idle = rows({ running: false, systemProxyState: 'inactive', certInstalled: null, requestCount: 0 })
  assert.equal(idle.代理监听.state, 'off')
  assert.equal(idle.系统代理.state, 'off')
  assert.equal(idle.根证书.state, 'unknown')
  assert.equal(idle['HTTPS 解密'].state, 'off')
  assert.equal(idle.最近请求.state, 'off')
  assert.equal(rows({ running: false, listenerDetected: true }).代理监听.state, 'error')
  assert.equal(rows({ requestCount: 0 }).最近请求.state, 'unknown')
  assert.equal(rows({ lastRequestAt: 'invalid' }).最近请求.state, 'unknown')
  assert.equal(rows({ systemProxyState: 'unknown' }).系统代理.state, 'unknown')
  for (const systemProxyState of ['changed', 'recoveryPending', 'inactive']) {
    assert.equal(rows({ systemProxyState }).系统代理.state, 'error')
  }
  assert.equal(rows({ winHttpSyncLimited: true }).系统代理.state, 'error')
  assert.equal(rows({ pacDetected: true }).系统代理.state, 'error')
  assert.match(rows({ pacDetected: true }).系统代理.detail, /PAC/)
  assert.equal(rows({ pacDetected: false }).系统代理.state, 'ok')
})

test('透明抓包区分管理员和权限助手，识别未就绪和进程冲突', () => {
  const active = { systemProxyState: 'inactive', transparentMode: true, shimRunning: true, windivertReady: true }
  assert.equal(rows(active).系统代理.state, 'off')
  assert.equal(rows(active).透明抓包.state, 'ok')
  assert.equal(rows(active).权限助手.state, 'error')
  assert.equal(rows({ ...active, elevated: true }).权限助手.state, 'ok')
  assert.equal(rows({ ...active, helperConnected: true }).权限助手.state, 'ok')
  assert.equal(rows({ ...active, shimRunning: false }).透明抓包.state, 'error')
  assert.equal(rows({ ...active, windivertReady: false }).透明抓包.state, 'error')
  assert.match(rows({ ...active, processOverlaps: 2 }).透明抓包.detail, /排除优先/)
})

test('证书、透传、自指上游、规则遮挡和历史错误均有独立提示', () => {
  const failed = rows({
    certInstalled: false, upstreamSelfLoop: true, ruleConflict: [3, 9],
    historyError: true, storeFull: true,
  })
  for (const label of ['根证书', 'HTTPS 解密', '上游与绕过', '改包规则', '历史记录', '存储额度']) {
    assert.equal(failed[label].state, 'error', label)
  }
  assert.match(failed.改包规则.detail, /规则 3.*规则 9/)
  assert.equal(rows({ rulesEnabled: false, ruleConflict: [3, 9] }).改包规则.state, 'off')
  assert.equal(rows({ sslIncludeOnly: true, sslPatterns: 0 })['HTTPS 解密'].state, 'error')
  assert.match(rows({ autoBypassed: 2 })['HTTPS 解密'].detail, /透传 2/)
  assert.equal(rows({ upstreamBypassAll: true }).上游与绕过.state, 'error')
  assert.equal(rows({ historyLimit: null }).历史记录.state, 'error')
  assert.match(rows({ historyLimit: 0 }).历史记录.detail, /未开启自动清理/)
})

test('旧后端只回退到基础状态，不保留 URL、代理地址、错误原文或猜测证书状态', async () => {
  const calls = []
  const api = {
    GetCaptureHealth: async port => { calls.push(port); throw Error('secret IPC') },
    GetCaptureStatus: async () => {
      calls.push('status')
      return { running: true, port: 9999, lastRequest: 'secret', systemProxyMessage: 'secret', systemProxyServer: 'secret' }
    },
  }
  const partial = await readCaptureHealth(api, 8123)
  assert.deepEqual(calls, [8123, 'status'])
  assert.equal(partial.partial, true)
  assert.equal(partial.port, 9999)
  assert.doesNotMatch(JSON.stringify(partial), /secret/)
  for (const row of captureHealthGroups(partial).flatMap(g => g.rows)) {
    if (row.label !== '代理监听') assert.equal(row.state, 'unknown', row.label)
  }
  api.GetCaptureStatus = async () => { throw Error('secret fallback') }
  assert.deepEqual(await readCaptureHealth(api, 8123), { unavailable: true })
})

test('面板仅在打开与刷新时读取，关闭后迟到的结果不会覆盖新快照', async () => {
  const file = 'components/capture/CaptureHealthPanel.vue'
  const source = await readFile(new URL('../src/' + file, import.meta.url), 'utf8')
  const { descriptor } = parse(source, { filename: file })
  const script = compileScript(descriptor, { id: 'health', genDefaultAs: 'Panel' })
  const { Panel, createRenderer, ref, h, pending } = await loadModule([file, 'desktop/api.js'], {
    [file]: script.content + '\nexport { Panel }',
    'desktop/api.js': `
      export { createRenderer, ref, h } from 'vue'
      export const pending = []
      export const GetCaptureHealth = port => new Promise(resolve => pending.push({ port, resolve }))
      export const GetCaptureStatus = async () => null
    `,
  })
  const visible = ref(false)
  const tick = () => new Promise(resolve => setImmediate(resolve))
  let view
  const setup = Panel.setup
  Panel.setup = (props, context) => {
    view = setup(props, context)
    return () => null
  }
  const renderer = createRenderer({
    createComment: () => ({}), insert() {}, remove() {}, parentNode() {}, nextSibling() {},
  })
  const app = renderer.createApp({ render: () => h(Panel, { modelValue: visible.value, port: 8081 }) })
  app.mount({})
  assert.equal(pending.length, 0)
  visible.value = true
  await tick()
  assert.equal(pending[0].port, 8081)
  visible.value = false
  await tick()
  visible.value = true
  await tick()
  pending[1].resolve(healthy)
  await tick()
  pending[0].resolve({ running: false })
  await tick()
  assert.equal(view.report.value.running, true)
  const refreshed = view.refresh()
  pending[2].resolve(null)
  await refreshed
  assert.equal(view.report.value.unavailable, true)
  assert.equal(view.groups.value.length, 0)
  assert.equal(view.stamp.value, '')
  app.unmount()
})
