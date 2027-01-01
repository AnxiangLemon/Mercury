import assert from 'node:assert/strict'
import test from 'node:test'
import { setImmediate as settle } from 'node:timers/promises'
import { loadModule } from './load-module.mjs'

const ui = await loadModule([
  'composables/useCaptureNic.js', 'desktop/api.js', 'desktop/runtime.js', 'utils/notification.js', 'utils/preferencesStore.js',
], {
  'composables/appStatus.js': 'export const STATUS_TYPE = { SUCCESS: "success" }; export function setLoadingProgress() {}',
  'utils/sniffStartGuide.js': 'export function showSniffStartGuide() {}',
  'utils/confirm.js': 'export function confirmUnsavedCapture() {}',
  'utils/preferencesStore.js': `
    export const prefs = {}
    export function getPrefSection(name) { return prefs[name] }
    export function patchPrefSection(name, patch) { prefs[name] = { ...prefs[name], ...patch } }
  `,
  'utils/notification.js': `
    export const warnings = [], errors = [], notices = []
    export const toastWarning = msg => warnings.push(msg)
    export const reportOperationError = (action, err) => errors.push([action, err.message])
    export function showNotification({ message }) { notices.push(message) }
    export function toastInfo() {}
    export function toastError() {}
  `,
  'desktop/runtime.js': `
    export { createRenderer, nextTick, ref } from 'vue'
    export const listeners = new Map()
    export const Events = { On(name, handler) {
      if (listeners.has(name)) throw Error('duplicate subscription ' + name)
      listeners.set(name, handler)
      return () => listeners.delete(name)
    } }
    export function emit(name, data) { listeners.get(name)?.({ data }) }
  `,
  'desktop/api.js': [
    'export const hooks = {}, calls = []',
    ...['ClearPackets', 'ExportConnectionHex', 'ExportNicConnectionPcapToPath', 'ExportNicPcapToPath',
      'GetConnectionPackets', 'GetNicConnections', 'GetPacketDevices', 'GetPacketLayerTree', 'GetPacketStatus',
      'ImportNicPcapPath', 'SelectPcapOpenFile', 'SelectPcapSaveFile', 'SetNicPacketStreamEnabled',
      'SetPacketCaptureFilter', 'StartPacketCapture', 'StopPacketCapture',
    ].map(name => `export async function ${name}(...args) { calls.push(['${name}', ...args]); return hooks.${name}?.(...args) }`),
  ].join('\n'),
})

const row = (key, packetCount = 1) => ({ key, packetCount })
const batch = rows => ui.emit('nic-conn-batch', rows)
const versioned = (from, count, rows) => batch({ from, count, rows })
const advance = (t, ms) => {
  t.mock.timers.tick(ms)
  return settle()
}
const snapshotReads = () => ui.calls.filter(([name]) => name === 'GetNicConnections').length
const flushStatus = t => {
  t.mock.timers.tick(80)
  t.mock.timers.tick(250)
  return settle()
}

async function openPane(t, running = true) {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] })
  const active = ui.ref(true)
  const renderer = ui.createRenderer({ createComment: () => ({}), insert() {}, remove() {}, parentNode() {} })
  let pane
  const app = renderer.createApp({ setup() { pane = ui.useCaptureNic({ active }); return () => null } })
  app.mount({})
  let mounted = true
  const unmount = () => {
    if (mounted) app.unmount()
    mounted = false
  }
  t.after(() => {
    unmount()
    for (const key of Object.keys(ui.hooks)) delete ui.hooks[key]
    delete ui.prefs.capture
    ui.warnings.length = ui.errors.length = ui.notices.length = ui.calls.length = 0
    assert.equal(ui.listeners.size, 0)
  })
  const state = { active, rows: running ? [row('a')] : [], status: { running, count: running ? 1 : 0 } }
  Object.assign(ui.hooks, {
    GetPacketDevices: () => [{ name: 'test' }],
    GetNicConnections: () => structuredClone(state.rows),
    GetPacketStatus: () => ({ ...state.status }),
    GetConnectionPackets: key => {
      const total = state.rows.find(r => r.key === key)?.packetCount || 0
      return { total, packets: Array.from({ length: total }, (_, i) => ({ id: key + i })) }
    },
    GetPacketLayerTree: () => ({ layers: [] }),
  })
  await pane.initNicView()
  await settle()
  return { pane, state, unmount }
}

test('从空会话启动只订阅一次，正常批次增量更新且不重复读取整张列表', async t => {
  const { pane, state } = await openPane(t, false)
  assert.equal(ui.listeners.size, 0)
  ui.hooks.StartPacketCapture = () => {
    state.status.running = true
    return '启动'
  }
  assert.equal(await pane.startCapture(), true)
  assert.equal(ui.listeners.size, 3)
  state.status.count = 3
  batch([row('first'), row('second')])
  batch([row('first', 2)])
  await flushStatus(t)
  assert.deepEqual(pane.connections.value, [row('second'), row('first', 2)])
  assert.equal(pane.packetCount.value, 3)
  assert.equal(ui.calls.filter(([name]) => name === 'GetNicConnections').length, 2)
  assert.deepEqual(ui.calls.filter(([name]) => name === 'SetNicPacketStreamEnabled'), [['SetNicPacketStreamEnabled', true, true]])
})

test('停止在 80ms 内完成时，列表、总数、选中的连接和报文以工作线程退出后的快照为准', async t => {
  const { pane, state } = await openPane(t)
  await pane.openConnectionDetail(pane.connections.value[0])
  await pane.selectPacket(pane.selectedConnectionPackets.value[0])
  batch([row('a', 2)])
  ui.hooks.StopPacketCapture = () => {
    // 后端在 Stop 返回前写入最后一个包，并发出最后一批摘要。
    state.rows = [row('a', 3), row('last')]
    state.status = { running: false, count: 4 }
    batch(state.rows)
    return '停止'
  }
  await pane.stopCapture()
  assert.equal(pane.isRunning.value, false)
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(pane.packetCount.value, 4)
  assert.equal(pane.selectedConnection.value.packetCount, 3)
  assert.equal(pane.selectedConnectionPacketTotal.value, 3)
  assert.equal(pane.selectedConnectionPackets.value.at(-1).id, 'a2')
  assert.equal(pane.selectedPacket.value.id, 'a0')
  assert.equal(ui.listeners.size, 0)
  const calls = ui.calls.length
  t.mock.timers.tick(1000)
  await settle()
  assert.equal(ui.calls.length, calls)
})

test('摘要队列溢出后全量校准，快照慢于实时更新时保留新增行且不倒退计数', async t => {
  const { pane, state } = await openPane(t)
  const pending = Promise.withResolvers()
  state.rows = Array.from({ length: 2001 }, (_, i) => row('b' + i))
  state.rows[0] = row('b0', 3)
  state.status.count = 2003
  ui.hooks.GetNicConnections = () => pending.promise
  batch(state.rows)
  t.mock.timers.tick(80)
  await settle()
  batch([row('b0', 2), row('b1', 2), row('late')])
  t.mock.timers.tick(80)
  pending.resolve(state.rows)
  await settle()
  t.mock.timers.tick(80)
  await settle()
  assert.equal(pane.connections.value.length, 2002)
  assert.equal(pane.connections.value.find(item => item.key === 'b0').packetCount, 3)
  assert.equal(pane.connections.value.find(item => item.key === 'b1').packetCount, 2)
  assert.equal(pane.connections.value.at(-1).key, 'late')
  assert.equal(ui.warnings.length, 0)
  assert.equal(ui.calls.filter(([name]) => name === 'GetNicConnections').length, 2)
})

test('停止前发出的计数查询晚到不能覆盖终态，真实磁盘错误不冒充容量不足', async t => {
  const { pane, state } = await openPane(t)
  const pending = Promise.withResolvers()
  ui.hooks.GetPacketStatus = () => pending.promise
  batch([row('a', 2)])
  await flushStatus(t)
  assert.equal(ui.calls.at(-1)[0], 'GetPacketStatus')
  state.rows = [row('a', 7)]
  ui.hooks.GetPacketStatus = () => ({ running: false, count: 7, writeStopped: true, lastError: '写入帧数据失败' })
  await pane.stopCapture()
  pending.resolve({ running: true, count: 2, warn: '过期提示' })
  await settle()
  assert.equal(pane.packetCount.value, 7)
  assert.deepEqual(ui.warnings, ['写入帧数据失败'])
})

test('区分网卡记录数量限制与磁盘配额，停止失败仍可收到后续批次', async t => {
  const { pane, state } = await openPane(t)
  ui.hooks.StopPacketCapture = () => { throw Error('线程尚未退出') }
  await pane.stopCapture()
  assert.equal(pane.isRunning.value, true)
  assert.deepEqual(ui.errors, [['停止捕获', '线程尚未退出']])
  state.status = { running: true, count: 200000, droppedQueue: 12 }
  batch([row('a', 200000)])
  await flushStatus(t)
  assert.equal(pane.packetCount.value, 200000)
  assert.match(ui.warnings[0], /包数.*上限.*12/)
  assert.doesNotMatch(ui.warnings[0], /队列|拥堵|丢包|磁盘/)
  const lastError = '网卡会话文件已达 2 GiB 上限，停止写入新帧'
  state.status = { running: true, count: 200000, writeStopped: true, lastError }
  ui.emit('nic-capture-warn', lastError)
  batch([row('a', 200000)])
  await flushStatus(t)
  assert.deepEqual(ui.warnings.slice(1), [lastError])
})

test('切页恢复先订阅再读取，新快照覆盖更早结果，已删除的选中连接不保留详情', async t => {
  const { pane, state } = await openPane(t)
  await pane.openConnectionDetail(pane.connections.value[0])
  await pane.selectPacket(pane.selectedConnectionPackets.value[0])
  state.active.value = false
  await ui.nextTick()
  assert.equal(ui.listeners.size, 0)
  const old = Promise.withResolvers()
  ui.hooks.GetNicConnections = () => old.promise
  state.active.value = true
  await settle()
  assert.equal(ui.listeners.size, 3)
  batch([row('old')])
  state.active.value = false
  await ui.nextTick()
  ui.hooks.GetNicConnections = () => {
    batch([row('late')])
    return [row('new')]
  }
  state.status.count = 2
  state.active.value = true
  await settle()
  old.resolve([row('old')])
  await settle()
  await flushStatus(t)
  assert.deepEqual(pane.connections.value, [row('new'), row('late')])
  assert.equal(pane.packetCount.value, 2)
  assert.equal(pane.selectedConnection.value, null)
  assert.equal(pane.selectedConnectionPacketTotal.value, 0)
  assert.equal(pane.selectedPacket.value, null)
  assert.equal(pane.packetDetailVisible.value, false)
})

test('清空作废未完成的列表和后续增量，延迟的读取不能复活旧历史', async t => {
  const { pane } = await openPane(t)
  const old = Promise.withResolvers()
  ui.hooks.GetNicConnections = () => old.promise
  batch(Array.from({ length: 2001 }, (_, i) => row('old' + i)))
  t.mock.timers.tick(80)
  await settle()
  batch([row('old-late')])
  ui.emit('nic-packets-cleared')
  old.resolve([row('old')])
  await settle()
  await flushStatus(t)
  assert.deepEqual(pane.connections.value, [])
  assert.equal(pane.packetCount.value, 0)
})

test('停止时包数上限显示最终未保存数，旧详情查询不能覆盖最后一页', async t => {
  const { pane, state } = await openPane(t)
  const old = Promise.withResolvers()
  ui.hooks.GetConnectionPackets = () => old.promise
  const first = pane.openConnectionDetail(pane.connections.value[0])
  state.rows = [row('a', 200000)]
  state.status = { running: false, count: 200000, droppedQueue: 31, warn: '网卡会话包数已达上限（200000 个），后续数据包未保存' }
  ui.hooks.GetConnectionPackets = () => ({ total: 200000, packets: [{ id: 'last' }] })
  await pane.stopCapture()
  old.resolve({ total: 1, packets: [{ id: 'early' }] })
  await first
  assert.equal(pane.detailLoading.value, false)
  assert.equal(pane.selectedConnectionPacketTotal.value, 200000)
  assert.deepEqual(pane.selectedConnectionPackets.value, [{ id: 'last' }])
  assert.match(ui.warnings.at(-1), /31 个包未保存/)
})

test('手动清空等待后端成功，再停用订阅并清表，不依赖清空通知', async t => {
  const { pane } = await openPane(t)
  const pending = Promise.withResolvers()
  ui.hooks.ClearPackets = () => pending.promise
  const clearing = pane.clearData()
  assert.deepEqual(pane.connections.value, [row('a')])
  batch([row('tail')])
  pending.resolve('已清空')
  await clearing
  await flushStatus(t)
  assert.equal(pane.isRunning.value, false)
  assert.equal(ui.listeners.size, 0)
  assert.deepEqual(pane.connections.value, [])
  assert.equal(pane.packetCount.value, 0)
  assert.match(ui.notices.at(-1), /已停止.*清空/)
  assert.ok(!ui.calls.some(([name]) => name === 'StartPacketCapture' || name === 'StopPacketCapture'))
})

test('磁盘重置失败时工作线程可能已停，回读并保留原表、选中连接和尾批', async t => {
  const { pane, state } = await openPane(t)
  await pane.openConnectionDetail(pane.connections.value[0])
  ui.hooks.ClearPackets = () => {
    state.rows = [row('a', 2), row('tail')]
    state.status = { running: false, count: 3 }
    throw Error('重置失败')
  }
  await pane.clearData()
  assert.deepEqual(ui.errors, [['清空捕获', '重置失败']])
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(pane.selectedConnectionPacketTotal.value, 2)
  assert.equal(pane.packetCount.value, 3)
  assert.equal(pane.isRunning.value, false)
  assert.equal(ui.listeners.size, 0)
})

test('清空失败且状态查询也失败时保留已知数据和订阅', async t => {
  const { pane } = await openPane(t)
  ui.hooks.ClearPackets = () => { throw Error('停止超时') }
  ui.hooks.GetPacketStatus = () => { throw Error('状态不可用') }
  await pane.clearData()
  assert.deepEqual(ui.errors, [['清空捕获', '停止超时']])
  assert.deepEqual(pane.connections.value, [row('a')])
  assert.equal(pane.packetCount.value, 1)
  assert.equal(ui.listeners.size, 3)
})

test('清空停止超时且仍在抓包时回读表格，保留现有订阅继续接收', async t => {
  const { pane, state } = await openPane(t)
  ui.hooks.ClearPackets = () => { throw Error('停止超时') }
  state.rows = [row('a', 2)]
  state.status.count = 2
  await pane.clearData()
  assert.deepEqual(ui.errors, [['清空捕获', '停止超时']])
  assert.equal(pane.isRunning.value, true)
  assert.deepEqual(pane.connections.value, state.rows)
  state.status.count = 3
  batch([row('tail')])
  await flushStatus(t)
  assert.deepEqual(pane.connections.value, [row('a', 2), row('tail')])
  assert.equal(pane.packetCount.value, 3)
  assert.equal(ui.calls.filter(([name]) => name === 'SetNicPacketStreamEnabled').length, 1)
})

for (const running of [true, false]) {
  test(running ? '运行中修改和恢复筛选只热更新，保留旧包并继续接收' : '停止时筛选只写偏好，不操作捕获', async t => {
    const { pane, state } = await openPane(t, running)
    ui.calls.length = 0
    pane.openCaptureFilter()
    pane.captureFilterDraft.value = 'include:both:tcp'
    await pane.applyCaptureFilterSettings()
    assert.equal(pane.captureFilterActive.value, true)
    assert.equal(ui.prefs.capture.filterRules, 'include:both:tcp')
    assert.match(ui.notices.at(-1), running ? /后续.*保留/ : /启动抓包时生效/)
    await pane.clearCaptureFilterSettings()
    assert.equal(pane.captureFilterActive.value, false)
    assert.equal(ui.prefs.capture.filterRules, '')
    assert.match(ui.notices.at(-1), running ? /后续.*保留/ : /已清除/)
    assert.equal(pane.isRunning.value, running)
    assert.deepEqual(ui.calls, running ? [['SetPacketCaptureFilter', '(tcp)'], ['SetPacketCaptureFilter', 'tcp or udp']] : [])
    if (running) {
      state.status.count = 2
      batch([row('next')])
      await flushStatus(t)
      assert.deepEqual(pane.connections.value, [row('a'), row('next')])
    }
  })
}

test('保存运行中筛选时只记录已发给后端的规则', async t => {
  const { pane } = await openPane(t)
  const pending = Promise.withResolvers()
  ui.hooks.SetPacketCaptureFilter = () => pending.promise
  pane.captureFilterDraft.value = ' include:both:tcp '
  const applying = pane.applyCaptureFilterSettings()
  pane.captureFilterDraft.value = 'include:both:udp'
  pending.resolve()
  await applying
  assert.deepEqual(ui.calls.at(-1), ['SetPacketCaptureFilter', '(tcp)'])
  assert.equal(pane.captureFilterText.value, 'include:both:tcp')
  assert.equal(ui.prefs.capture.filterRules, 'include:both:tcp')
})

test('热更新失败不提交草稿、清空原规则或删除历史', async t => {
  const { pane } = await openPane(t)
  pane.captureFilterDraft.value = 'include:both:tcp'
  await pane.applyCaptureFilterSettings()
  pane.openCaptureFilter()
  pane.captureFilterDraft.value = 'include:both:udp'
  ui.hooks.SetPacketCaptureFilter = () => { throw Error('筛选更新失败') }
  await pane.applyCaptureFilterSettings()
  await pane.clearCaptureFilterSettings()
  assert.equal(pane.captureFilterVisible.value, true)
  assert.equal(pane.captureFilterText.value, 'include:both:tcp')
  assert.equal(ui.prefs.capture.filterRules, 'include:both:tcp')
  assert.deepEqual(ui.errors.map(([action]) => action), ['应用捕获筛选', '清除捕获筛选'])
  assert.deepEqual(pane.connections.value, [row('a')])
  assert.equal(pane.isRunning.value, true)
})

test('停止超时后尾批发现线程已退出，立即释放订阅并校准选中详情', async t => {
  const { pane, state } = await openPane(t)
  await pane.openConnectionDetail(pane.connections.value[0])
  ui.hooks.StopPacketCapture = () => { throw Error('线程尚未退出') }
  await pane.stopCapture()
  assert.equal(pane.isRunning.value, true)
  state.rows = [row('a', 2)]
  state.status = { running: false, count: 2 }
  batch(state.rows)
  await flushStatus(t)
  assert.equal(pane.isRunning.value, false)
  assert.equal(ui.listeners.size, 0)
  assert.equal(pane.packetCount.value, 2)
  assert.equal(pane.selectedConnectionPacketTotal.value, 2)
  const calls = ui.calls.length
  t.mock.timers.tick(10000)
  await settle()
  assert.equal(ui.calls.length, calls)
})

test('停止超时后没有尾批，状态查询短暂失败后仍能同步停机', async t => {
  const { pane, state } = await openPane(t)
  ui.hooks.StopPacketCapture = () => { throw Error('线程尚未退出') }
  await pane.stopCapture()
  ui.hooks.GetPacketStatus = () => { throw Error('状态暂不可用') }
  t.mock.timers.tick(500)
  await settle()
  assert.equal(pane.isRunning.value, true)
  state.rows = [row('a', 3), row('tail')]
  ui.hooks.GetPacketStatus = () => ({ running: false, count: 4 })
  t.mock.timers.tick(1500)
  await settle()
  assert.equal(pane.isRunning.value, false)
  assert.equal(ui.listeners.size, 0)
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(pane.packetCount.value, 4)
  assert.deepEqual(ui.errors, [['停止捕获', '线程尚未退出']])
})

test('停止后线程还在运行，仅有限次复核状态，不反复取整表或下发停止', async t => {
  const { pane } = await openPane(t)
  ui.hooks.StopPacketCapture = () => { throw Error('线程尚未退出') }
  await pane.stopCapture()
  ui.calls.length = 0
  for (let i = 0; i < 8; i++) {
    t.mock.timers.tick(10000)
    await settle()
  }
  assert.ok(ui.calls.length > 0 && ui.calls.length <= 4)
  assert.ok(ui.calls.every(([name]) => name === 'GetPacketStatus'))
  assert.equal(pane.isRunning.value, true)
  assert.equal(ui.listeners.size, 3)
})

for (const reset of ['切页恢复', '重新启动']) {
  test(reset + '后，之前停止超时的旧状态不能关停当前订阅', async t => {
    const { pane, state } = await openPane(t)
    ui.hooks.StopPacketCapture = () => { throw Error('线程尚未退出') }
    await pane.stopCapture()
    const old = Promise.withResolvers()
    ui.hooks.GetPacketStatus = () => old.promise
    ui.calls.length = 0
    t.mock.timers.tick(500)
    await settle()
    assert.deepEqual(ui.calls, [['GetPacketStatus']])
    state.rows = [row('new', 4)]
    ui.hooks.GetPacketStatus = () => ({ running: true, count: 4 })
    if (reset === '切页恢复') {
      state.active.value = false
      await ui.nextTick()
      state.active.value = true
      await settle()
    } else {
      await pane.clearData()
      assert.equal(await pane.startCapture(), true)
    }
    old.resolve({ running: false, count: 1, warn: '过期' })
    await settle()
    assert.equal(pane.isRunning.value, true)
    assert.equal(ui.listeners.size, 3)
    assert.equal(pane.packetCount.value, 4)
    assert.deepEqual(pane.connections.value, state.rows)
    assert.deepEqual(ui.warnings, [])
  })
}

test('卸载使在途停机复核失效，不再取表或安排下次查询', async t => {
  const { pane, unmount } = await openPane(t)
  ui.hooks.StopPacketCapture = () => { throw Error('线程尚未退出') }
  await pane.stopCapture()
  const old = Promise.withResolvers()
  ui.hooks.GetPacketStatus = () => old.promise
  t.mock.timers.tick(500)
  await settle()
  unmount()
  ui.calls.length = 0
  old.resolve({ running: false, count: 10, warn: '过期' })
  await settle()
  t.mock.timers.tick(10000)
  await settle()
  assert.equal(ui.listeners.size, 0)
  assert.deepEqual(ui.calls, [])
  assert.deepEqual(ui.warnings, [])
})

for (const method of ['GetPacketStatus', 'GetNicConnections']) {
  test('停止成功后独立重试临时失败的 ' + method, async t => {
    const { pane, state } = await openPane(t)
    state.rows = [row('a', 5)]
    state.status = { running: false, count: 5 }
    let failures = 0
    const original = ui.hooks[method]
    ui.hooks[method] = () => {
      if (!failures++) throw Error('临时失败')
      return original()
    }
    ui.calls.length = 0
    await pane.stopCapture()
    assert.equal(pane.isRunning.value, false)
    assert.deepEqual(pane.connections.value, state.rows)
    assert.equal(pane.packetCount.value, 5)
    assert.deepEqual(ui.errors, [])
    assert.equal(ui.calls.filter(([name]) => name === method).length, 2)
    assert.equal(ui.calls.filter(([name]) => name.startsWith('Get')).length, 3)
  })
}

test('停止后状态持续不可用，保留可读的列表，按每个连接汇总包数', async t => {
  const { pane, state } = await openPane(t)
  await pane.openConnectionDetail(pane.connections.value[0])
  state.rows = [row('a', 5), row('tail', 2)]
  ui.hooks.GetPacketStatus = () => { throw Error('状态不可用') }
  ui.calls.length = 0
  await pane.stopCapture()
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(pane.selectedConnectionPacketTotal.value, 5)
  assert.equal(pane.packetCount.value, 7)
  assert.equal(ui.calls.filter(([name]) => name === 'GetPacketStatus').length, 2)
  assert.deepEqual(ui.errors, [['刷新网卡捕获记录', '状态不可用']])
})

test('停止时重试的状态迟到，不覆盖新会话的列表和提示', async t => {
  const { pane, state } = await openPane(t)
  const old = Promise.withResolvers()
  let reads = 0
  ui.hooks.GetPacketStatus = () => {
    if (++reads === 1) throw Error('临时失败')
    return old.promise
  }
  const stopping = pane.stopCapture()
  await settle()
  assert.equal(reads, 2)
  await pane.clearData()
  state.rows = [row('new', 3)]
  ui.hooks.GetPacketStatus = () => ({ running: true, count: 3 })
  assert.equal(await pane.startCapture(), true)
  old.resolve({ running: false, count: 1, warn: '过期' })
  await stopping
  assert.equal(pane.isRunning.value, true)
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(pane.packetCount.value, 3)
  assert.deepEqual(ui.warnings, [])
  assert.deepEqual(ui.errors, [])
})

test('中间一批未送达，下一批仍在更新时只校准一次，补齐漏掉的连接和选中详情', async t => {
  const { pane, state } = await openPane(t)
  await pane.openConnectionDetail(pane.connections.value[0])
  state.rows = [row('a', 3), row('lost'), row('b'), row('c')]
  state.status.count = 6
  // 丢失了 [1, 4) 对应的更新，两批同时到达只需补一次。
  versioned(4, 5, [row('b')])
  versioned(5, 6, [row('c')])
  await advance(t, 80)
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(pane.packetCount.value, 6)
  assert.equal(pane.selectedConnectionPacketTotal.value, 3)
  assert.equal(snapshotReads(), 2)
  assert.deepEqual(ui.warnings, [])
  state.status.count = 7
  versioned(6, 7, [row('d')])
  await flushStatus(t)
  assert.equal(pane.connections.value.at(-1).key, 'd')
  assert.equal(snapshotReads(), 2)
})

test('最后一批无后续事件，用低频状态校准一次，静止后仅查状态', async t => {
  const { pane, state } = await openPane(t)
  state.rows = [row('a'), row('tail', 4)]
  state.status.count = 5
  await advance(t, 5000)
  await advance(t, 500)
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(pane.packetCount.value, 5)
  assert.equal(snapshotReads(), 2)
  const calls = ui.calls.length
  for (let i = 0; i < 3; i++) {
    await advance(t, 5000)
    await advance(t, 500)
  }
  assert.equal(snapshotReads(), 2)
  assert.equal(ui.calls.length - calls, 3)
})

test('正常持续流可合并同一连接的多包，状态领先批次和旧批次重放不会触发全量', async t => {
  const { pane, state } = await openPane(t)
  for (let from = 1; from < 61; from += 3) {
    state.status.count = from + 5
    versioned(from, from + 3, [row('a', from + 3)])
    await flushStatus(t)
  }
  versioned(1, 4, [row('a', 4)])
  state.status.count = 63
  versioned(61, 63, [row('a', 63)])
  await flushStatus(t)
  await advance(t, 5000)
  await advance(t, 500)
  assert.deepEqual(pane.connections.value, [row('a', 63)])
  assert.equal(snapshotReads(), 1)
})

test('订阅后快照与批次交叠，以列表包数为基线，保留读取期间新到的批次', async t => {
  const { pane, state } = await openPane(t)
  state.active.value = false
  await ui.nextTick()
  const loading = Promise.withResolvers()
  ui.hooks.GetNicConnections = () => loading.promise
  state.status.count = 6
  state.active.value = true
  await settle()
  versioned(0, 2, [row('a', 2)])
  versioned(2, 5, [row('a', 4), row('b')])
  versioned(5, 6, [row('c')])
  loading.resolve([row('a', 3)])
  await settle()
  await flushStatus(t)
  assert.deepEqual(pane.connections.value, [row('a', 4), row('b'), row('c')])
  assert.equal(pane.packetCount.value, 6)
  assert.equal(snapshotReads(), 2)
})

test('心跳先看见新包，批次在宽限期内到达时无需取整表', async t => {
  const { pane, state } = await openPane(t)
  state.status.count = 3
  await advance(t, 5000)
  versioned(1, 3, [row('a', 3)])
  await flushStatus(t)
  await advance(t, 500)
  assert.deepEqual(pane.connections.value, [row('a', 3)])
  assert.equal(snapshotReads(), 1)
})

test('旧版数组可与新版批次衔接，心跳失败后再查仍能补齐漏掉的尾批', async t => {
  const { pane, state } = await openPane(t)
  state.status.count = 3
  batch([row('a', 2)])
  versioned(2, 3, [row('b')])
  await flushStatus(t)
  assert.deepEqual(pane.connections.value, [row('a', 2), row('b')])
  assert.equal(snapshotReads(), 1)
  ui.hooks.GetPacketStatus = () => { throw Error('查询失败') }
  await advance(t, 5000)
  state.rows = [row('a', 2), row('b'), row('tail')]
  ui.hooks.GetPacketStatus = () => ({ running: true, count: 4 })
  await advance(t, 5000)
  await advance(t, 500)
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(snapshotReads(), 2)
})

test('切页前的在途心跳和已解绑的旧批次不影响新订阅，卸载后心跳停止', async t => {
  const { pane, state, unmount } = await openPane(t)
  const old = Promise.withResolvers()
  const oldBatch = ui.listeners.get('nic-conn-batch')
  ui.hooks.GetPacketStatus = () => old.promise
  await advance(t, 5000)
  state.active.value = false
  await ui.nextTick()
  state.rows = [row('new', 2)]
  ui.hooks.GetPacketStatus = () => ({ running: true, count: 2 })
  state.active.value = true
  await settle()
  old.resolve({ running: false, count: 9, warn: '过期' })
  oldBatch({ data: { from: 2, count: 3, rows: [row('old')] } })
  await flushStatus(t)
  assert.deepEqual(pane.connections.value, state.rows)
  assert.equal(pane.isRunning.value, true)
  assert.equal(ui.listeners.size, 3)
  assert.deepEqual(ui.warnings, [])
  unmount()
  const calls = ui.calls.length
  await advance(t, 30000)
  assert.equal(ui.calls.length, calls)
})

test('版本批次超过队列上限时只补一次，保留慢快照期间排队的新批次', async t => {
  const { pane, state } = await openPane(t)
  const pending = Promise.withResolvers()
  const rows = Array.from({ length: 2001 }, (_, i) => row('r' + i))
  state.status.count = 2002
  ui.hooks.GetNicConnections = () => pending.promise
  versioned(1, 2002, rows)
  await advance(t, 80)
  versioned(2002, 2003, [row('tail')])
  state.status.count = 2003
  pending.resolve([row('a'), ...rows])
  await settle()
  await flushStatus(t)
  assert.equal(snapshotReads(), 2)
  assert.equal(pane.connections.value.length, 2003)
  assert.equal(pane.connections.value.at(-1).key, 'tail')
  assert.equal(pane.packetCount.value, 2003)
})

test('连续事件中的慢状态查询仍能推进总数，迟到的旧计数不能覆盖较新结果', async t => {
  const { pane } = await openPane(t)
  const reads = [Promise.withResolvers(), Promise.withResolvers(), Promise.withResolvers()]
  let i = 0
  ui.hooks.GetPacketStatus = () => reads[i++].promise
  for (let from = 1; from <= 3; from++) {
    versioned(from, from + 1, [row('a', from + 1)])
    await flushStatus(t)
  }
  reads[0].resolve({ running: true, count: 2 })
  await settle()
  assert.equal(pane.packetCount.value, 2)
  reads[2].resolve({ running: true, count: 4 })
  await settle()
  reads[1].resolve({ running: true, count: 3, warn: '过期' })
  await settle()
  assert.equal(pane.packetCount.value, 4)
  assert.deepEqual(ui.warnings, [])
})
