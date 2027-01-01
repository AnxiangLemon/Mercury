import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { compileScript, parse } from 'vue/compiler-sfc'
import { loadModule } from './load-module.mjs'

const ui = await loadModule([
  'composables/useCaptureProxy.js', 'composables/useSniffSessions.js',
  'composables/sniff/useSniffSearchNavigation.js', 'utils/sniffSearch.js', 'desktop/api.js',
], {
  'composables/sniff/useSniffProxyControl.js': "import {ref} from 'vue'; export const useSniffProxyControl = () => ({isRunning:ref(false)})",
  'composables/sniff/useSniffSideResize.js': 'export const useSniffSideResize = () => ({ initSideDetailWidth() {} })',
  'composables/sniff/useSniffActions.js': 'export const useSniffActions = () => ({})',
  'utils/notification.js': "import { mock } from '@/desktop/api'; export const toastError = message => mock.toasts.push(message)",
  'desktop/api.js': [
    "export {ref, effectScope, nextTick} from 'vue'",
    'export const mock = {}',
    'export const GetCapturePage = (...args) => mock.page(...args)',
    'export const GetCaptureSummary = id => mock.summary(id)',
    'export const GetCaptureDetail = id => mock.detail(id)',
    'export const GetCaptureWsPage = (...args) => mock.ws(...args)',
    'export const GetCapturePartChunk = (...args) => mock.part(...args)',
    'export const StartHTTPDissect = async () => {}',
  ].join('\n'),
})

const { mock, ref, searchRange, bodySearchRanges } = ui
const bytes = text => Buffer.byteLength(text)
const settle = () => new Promise(resolve => setImmediate(resolve))
const match = (scope, prefix, match) => ({ scope, offset: bytes(prefix), match })
const hit = (id, ...args) => ({ id, match: match(...args), mode: 'text' })
const row = (id, seq = 1, protocol = 'HTTP') => ({
  id, seq, protocol, method: 'POST', url: 'https://a.test/目录/定位', host: 'a.test', statusCode: 200,
})
const chunk = data => ({ data, byteOffset: bytes(data), total: bytes(data), eof: true })

async function setup(t, rows = [row('a')], host = '') {
  globalThis.requestAnimationFrame = cb => cb()
  ui.clearSniffSessions()
  const reads = []
  mock.toasts = []
  mock.page = () => ({ items: rows, revision: 1, hasMore: false })
  mock.summary = id => row(id)
  mock.detail = id => rows.find(r => r.id === id)
  mock.part = (_id, part) => { reads.push(part); return chunk('') }
  await ui.loadSniffSessionsFromBackend({ host })
  const scope = ui.effectScope()
  t.after(() => { scope.stop(); ui.clearSniffSessions(); delete globalThis.requestAnimationFrame })
  const opts = { activeFilter: ref('error'), searchText: ref('原筛选'), mainRef: ref(null), historyControls: ref({ host }) }
  const proxy = scope.run(() => ui.useCaptureProxy(opts))
  const nav = scope.run(() => ui.useSniffSearchNavigation(proxy, opts))
  return { ...opts, ...proxy, ...nav, reads }
}

test('字节偏移精确区分重复命中、代理对和 HTML 字面量，旧偏移或不同文本不猜测', () => {
  const prefix = '定位🙂é'
  const text = prefix + '定位<em>'
  assert.deepEqual(searchRange(text, match('reqBody', prefix, '定位<em>'), 'regex'), { start: 5, end: 11 })
  assert.equal(searchRange(text, { match: '定位', offset: 1 }), null)
  assert.equal(searchRange(text, { match: '定位', offset: bytes(prefix) + 1 }), null)
  assert.equal(searchRange(text, { match: '定位' }), null)
  assert.equal(searchRange(text, match('reqBody', prefix, '其他')), null)
  assert.deepEqual(searchRange(text, { match: '9f99', offset: 7 }, 'hex'), { start: 2, end: 4 })
  assert.equal(searchRange(text, { match: '9f98', offset: 7 }, 'hex'), null)
})

test('原始页仅映射头部字节偏移，支持跨行命中，忽略请求行和正文中的重复文本', () => {
  const raw = 'GET /定位 HTTP/1.1\r\nA: 中文\r\nB: 定位\r\nC: X\r\n\r\n定位'
  const range = searchRange(raw, match('reqHeader', 'A: 中文\nB: ', '定位\nC'))
  assert.equal(raw.slice(range.start, range.end), '定位\r\nC')
  assert.equal(searchRange(raw, match('reqHeader', 'A: 中文\nB: 定位\nC: X\n\n', '定位')), null)
  const lf = 'HTTP/1.1 200 OK\nA: 中文\nB: 定位\n\n'
  const second = searchRange(lf, match('respHeader', 'A: 中文\nB: ', '定位'))
  assert.equal(lf.slice(second.start, second.end), '定位')
})

test('正文按照原始换行分配标记，WS Hex 跨显示折行精确选中字节', () => {
  const text = '前缀\r\n1定位\r\n123\n456'
  const range = searchRange(text, match('respBody', '前缀\r\n1', '定位\r\n12'))
  assert.deepEqual([...bodySearchRanges(text, range)], [
    [2, { start: 1, end: 3, continuation: false }],
    [3, { start: 0, end: 2, continuation: true }],
  ])
  assert.deepEqual([...bodySearchRanges(text, { start: 3, end: 4 })], [
    [1, { start: 2, end: 2, continuation: false }],
  ])
  assert.deepEqual([...bodySearchRanges(text, { start: 4, end: 4 })], [
    [2, { start: 0, end: 0, continuation: false }],
  ])
  const hex = '00'.repeat(31) + 'ab\ncdef'
  assert.deepEqual(searchRange(hex, { scope: 'ws', offset: 31, match: 'ABCD' }, 'hex', 'hex'), { start: 62, end: 67 })
  assert.deepEqual(searchRange(hex, { scope: 'ws', offset: 32, match: 'cd' }, 'hex', 'hex'), { start: 65, end: 67 })
})

test('诊断跳回先校准断流摘要再定位，不丢匹配筛选，不跳过其他在途增量', async t => {
  const initial = { ...row('a'), timestamp: '2026-07-01T10:00:00Z', revision: 1, streaming: true }
  const p = await setup(t, [initial])
  p.searchText.value = 'a.test'
  const failed = { ...initial, revision: 3, streaming: false, error: 'interrupted' }
  p.prepareSessionFilters(failed)
  assert.equal(p.activeFilter.value, 'error')
  assert.equal(p.searchText.value, 'a.test')
  assert.equal((await p.revealSession('a')).error, 'interrupted')
  assert.equal(ui.captureRevision.value, 1)
  ui.applySniffBatch([{ ...initial, revision: 2 }, { ...row('b', 2), revision: 2 }])
  p.prepareSessionFilters(initial)
  assert.equal(p.activeFilter.value, 'error')
  assert.equal(ui.loadedSniffSession('a').revision, 3)
  assert.equal(ui.loadedSniffSession('b').revision, 2)
  p.prepareSessionFilters({ ...failed, timestamp: '2026-07-01T11:00:00Z', revision: 4 })
  assert.equal(ui.loadedSniffSession('a').revision, 3)
  p.prepareSessionFilters({ ...initial, revision: 5 })
  assert.equal(p.activeFilter.value, 'all')
  assert.equal(p.searchText.value, 'a.test')
  assert.equal(ui.loadedSniffSession('a').error, undefined)
})

test('从诊断页定位同域旧会话保留已加载历史和游标，防止同 ID 的异域摘要混入', async t => {
  const p = await setup(t, [row('a', 7)], 'A.test')
  p.activeFilter.value = 'HTTP'
  p.searchText.value = 'a.test'
  const latest = Array.from({ length: 500 }, (_, i) => row('a' + i, i + 7))
  mock.page = () => ({ items: latest, hasMore: true, nextBefore: 7, revision: 2 })
  assert.equal(await ui.loadSniffSessionsFromBackend(), true)
  const pages = []
  mock.page = (before, size, host) => {
    pages.push([before, host])
    return { items: [row('middle', 6), row('old', 3)], hasMore: false, revision: 2 }
  }
  mock.summary = id => id === 'old' ? row(id, 3) : { ...row(id, 1), host: 'b.test' }
  assert.equal((await p.revealSession('old', undefined, 'a.test')).id, 'old')
  assert.equal(await p.revealSession('replaced', undefined, 'a.test'), undefined)
  assert.deepEqual(pages, [])
  assert.equal(ui.historyHost.value, 'A.test')
  assert.deepEqual(p.displaySessions.value.map(r => r.id), ['old', ...latest.map(r => r.id)])
  await ui.loadSniffSessionsFromBackend({ earlier: true })
  assert.deepEqual(pages, [[7, 'A.test']])
  assert.deepEqual(p.displaySessions.value.map(r => r.id), ['old', 'middle', ...latest.map(r => r.id)])
})

test('定位 URL 或响应头后可恢复筛选、输入、跟尾和历史域名，不更改暂停状态', async t => {
  const p = await setup(t, [row('a')], 'a.test')
  p.historyControls.value.host = '未提交'
  p.togglePause()
  mock.page = (_before, _size, host) => ({ items: [row(host ? 'a' : 'b')], hasMore: false, revision: 2 })
  const raw = 'HTTP/1.1 200 OK\r\nX-A: 定位\r\n\r\n'
  mock.detail = id => ({ ...row(id), responseRaw: raw })
  await p.openSearchMatch(hit('b', 'url', 'https://a.test/目录/', '定位'))
  assert.equal(ui.historyHost.value, '')
  p.historyControls.value.host = ''
  assert.equal(p.reqTab.value, 'overview')
  const { start, end } = p.searchPosition.value.range
  assert.equal(p.overviewRequest.value.slice(start, end), '定位')
  await p.openSearchMatch(hit('b', 'respHeader', 'X-A: ', '定位'))
  await settle()
  assert.equal(p.sideTab.value, 'res')
  assert.equal(p.resTab.value, 'raw')
  assert.equal(p.searchPosition.value.range.start, raw.indexOf('定位'))
  assert.equal(p.followTail.value, false)
  assert.ok(await p.returnToSearch())
  assert.equal(p.activeFilter.value, 'error')
  assert.equal(p.searchText.value, '原筛选')
  assert.equal(p.followTail.value, true)
  assert.equal(p.paused.value, true)
  assert.equal(ui.historyHost.value, 'a.test')
  assert.equal(p.historyControls.value.host, '未提交')
  assert.equal(p.searchTarget.value, null)
})

test('预览内命中无需额外读取，超出预览才按需加载截断正文，旧记录内容不同则提示', async t => {
  const p = await setup(t)
  const prefix = '首行\n' + '😺'.repeat(70_000)
  mock.detail = id => ({ ...row(id), requestBody: '首行\n', requestBodyLazy: true, requestBodyTruncated: true })
  mock.part = (_id, part) => { p.reads.push(part); return chunk(prefix + '定位') }
  await p.openSearchMatch(hit('a', 'reqBody', '', '首行'))
  assert.equal(p.reqTab.value, 'body')
  assert.equal(p.reqViewMode.value, 'text')
  assert.equal(p.searchPosition.value.range.start, 0)
  assert.deepEqual(p.reads, [])
  await p.openSearchMatch(hit('a', 'reqBody', prefix, '定位'))
  assert.deepEqual(p.reads, ['req-body'])
  assert.equal(p.reqBodyPreview.value, false)
  assert.equal(p.searchPosition.value.range.start, prefix.length)
  await p.openSearchMatch(hit('a', 'reqBody', prefix, '已过期'))
  assert.equal(p.searchPosition.value.range, undefined)
  assert.match(p.searchPosition.value.message, /变更/)
})

test('二进制响应体按字节定位，支持文本查询和 Hex 查询', async t => {
  const p = await setup(t)
  mock.detail = id => ({ ...row(id), responseBodyBinary: true, responseBodyLazy: true })
  mock.part = (_id, part) => { p.reads.push(part); return chunk('ff0041') }
  await p.openSearchMatch({ id: 'a', mode: 'hex', match: { scope: 'respBody', offset: 1, match: '0041' } })
  await settle()
  assert.equal(p.resTab.value, 'body')
  assert.equal(p.resViewMode.value, 'hex')
  assert.deepEqual(p.reads, ['resp-hex'])
  assert.deepEqual(p.searchPosition.value.range, { start: 2, end: 6 })
  await p.openSearchMatch({ id: 'a', mode: 'text', match: { scope: 'respBody', offset: 2, match: 'A' } })
  assert.deepEqual(p.searchPosition.value.range, { start: 4, end: 6 })
})

test('SSE 结果定位响应体，不停留在默认事件页，不把正文搜索应用到原始页', async t => {
  const p = await setup(t, [row('a', 1, 'SSE')])
  const prefix = 'event: note\ndata: '
  const responseBody = prefix + '定位\n\n'
  mock.detail = id => ({ ...row(id, 1, 'SSE'), responseBody, responseSize: bytes(responseBody) })
  mock.part = () => chunk(responseBody)
  await p.openSearchMatch(hit('a', 'respBody', prefix, '定位'))
  await settle()
  assert.equal(p.sideTab.value, 'res')
  assert.equal(p.resTab.value, 'body')
  assert.equal(p.searchPosition.value.range.start, prefix.length)
  p.resTab.value = 'raw'
  assert.equal(p.searchPosition.value.range, undefined)
})

test('WS 根据稳定帧号定位，滚动淘汰后不误选其他帧，兼容省略零帧号的结果', async t => {
  const p = await setup(t, [row('a', 1, 'WebSocket')])
  let frames = [87, 92, 95].map(index => ({ index, text: '🙂定位' }))
  mock.ws = () => ({ firstIndex: frames[0].index, lastIndex: frames.at(-1).index, frames })
  const result = hit('a', 'ws', '🙂', '定位')
  await p.openSearchMatch({ ...result, match: { ...result.match, index: 92 } })
  assert.equal(p.sideTab.value, 'messages')
  assert.equal(p.selectedWsIndex.value, 1)
  assert.equal(p.searchPosition.value.range.start, 2)
  p.selected.value = { ...p.selected.value, wsMessages: frames.slice(2) }
  await ui.nextTick()
  assert.equal(p.selectedWsIndex.value, -1)
  assert.match(p.searchPosition.value.message, /淘汰/)
  frames = [{ index: 0, text: '🙂定位' }, ...frames]
  await p.openSearchMatch(result)
  assert.equal(p.selectedWsIndex.value, 0)
  assert.equal(p.searchPosition.value.range.start, 2)
})

for (const manual of [false, true]) {
  test(manual ? 'WS 目标淘汰时保留手选帧和查看模式' : 'WS 目标淘汰后连续增量不跳到无关尾帧，退出定位后恢复普通行为', async t => {
    t.mock.timers.enable({ apis: ['setTimeout'] })
    const socket = row('a', 11, 'WebSocket')
    const p = await setup(t, [socket])
    let indexes = [87, 92, 95]
    mock.ws = (_id, after) => ({
      firstIndex: indexes[0], lastIndex: indexes.at(-1),
      frames: indexes.filter(index => index > (after ?? -1)).map(index => ({ index, text: '定位', contentHex: 'abc0' })),
    })
    async function update(next) {
      indexes = next
      p.applySessionBatch([{ ...socket, wsRevision: indexes.at(-1) }])
      t.mock.timers.tick(210)
      await settle()
      assert.deepEqual(p.wsMessages.value.map(frame => frame.index), indexes)
    }
    const result = hit('a', 'ws', '', '定位')
    await p.openSearchMatch({ ...result, match: { ...result.match, index: 87 } })
    assert.equal(p.selectedWsFrame.value?.index, 87)
    if (manual) {
      p.selectWsFrame(2)
      p.wsViewMode.value = 'hex'
    }
    for (const next of [[92, 95, 97], [95, 97, 98]]) {
      await update(next)
      assert.equal(p.selectedWsFrame.value?.index, manual ? 95 : undefined)
      assert.equal(p.selectedWsIndex.value, manual ? next.indexOf(95) : -1)
      if (manual) assert.equal(p.wsViewMode.value, 'hex')
      assert.equal(p.searchPosition.value.range, undefined)
      assert.match(p.searchPosition.value.message, /淘汰/)
    }
    p.dismissSearch()
    await update([97, 98, 99])
    assert.equal(p.selectedWsFrame.value?.index, 99)
  })
}

test('快速选择后忽略过期详情，应对搜索结果已不存在，返回后在途查询不能覆盖当前列表', async t => {
  const p = await setup(t, [row('a'), row('b', 2)])
  const late = Promise.withResolvers()
  mock.detail = id => id === 'a' ? late.promise : { ...row(id, 2), responseBody: '定位' }
  const first = p.openSearchMatch(hit('a', 'reqHeader', '', '定位'))
  await settle()
  await p.openSearchMatch(hit('b', 'respBody', '', '定位'))
  late.resolve(row('a'))
  await first
  assert.equal(p.selected.value.id, 'b')
  assert.equal(p.sideTab.value, 'res')
  assert.equal(p.resTab.value, 'body')
  assert.equal(p.searchPosition.value.range.start, 0)
  mock.summary = () => { throw Error('已删除') }
  await p.openSearchMatch(hit('missing', 'url', '', 'https'))
  assert.match(p.searchPosition.value.message, /失败|清理/)
  const summary = Promise.withResolvers()
  mock.summary = () => summary.promise
  const opening = p.openSearchMatch(hit('slow', 'url', '', 'https'))
  await settle()
  await p.returnToSearch()
  summary.resolve(row('slow', 3))
  await opening
  assert.notEqual(p.selected.value?.id, 'slow')
  assert.deepEqual(ui.sniffSessions.value.map(item => item.id), ['a', 'b'])
  assert.equal(p.followTail.value, true)
  assert.equal(p.searchTarget.value, null)
})

test('列表命中后 ID 被复用，先核对原始详情，再合并摘要，不高亮替换后的会话', async t => {
  const p = await setup(t, [row('a', 11), row('b', 12)])
  for (const revision of [12345, 0]) {
    mock.detail = id => ({ ...row(id, 91), requestBody: 'abc', revision })
    await p.openSearchMatch({ ...hit('a', 'reqBody', '', 'abc'), seq: 11 })
    assert.match(p.searchPosition.value.message, /替换/)
    assert.equal(p.searchPosition.value.range, undefined)
    assert.equal(p.selected.value, null)
  }
})

test('搜索弹窗保留命中时间戳，快照替换后即使 ID 和序号相同也不误跳，兼容旧结果', async t => {
  const file = 'components/capture/SniffSearchDialog.vue'
  const source = await readFile(new URL('../src/' + file, import.meta.url), 'utf8')
  const script = compileScript(parse(source, { filename: file }).descriptor, { id: 'search', genDefaultAs: 'Dialog' })
  const { Dialog, createRenderer, h } = await loadModule([file, 'desktop/api.js'], {
    [file]: script.content + '\nexport { Dialog }',
    'desktop/api.js': "export { createRenderer, h } from 'vue'; export const SearchSniffSessions = () => ({}); export const CancelSniffSearch = () => {}",
  })
  const original = { ...row('snapshot', 17), timestamp: '2026-01-01T00:00:00Z', requestBody: 'ABC: original' }
  const p = await setup(t, [original])
  let dialog, opening
  const renderer = createRenderer({ createComment: () => ({}), insert() {}, remove() {}, parentNode() {}, nextSibling() {} })
  const component = { ...Dialog, setup(props, context) { dialog = Dialog.setup(props, context); return () => null } }
  const app = renderer.createApp({ render: () => h(component, {
    modelValue: true, onSelect: value => { opening = p.openSearchMatch(value) },
  }) })
  app.mount({})
  t.after(() => app.unmount())
  dialog.hits.value = [{ ...original, matches: [match('reqBody', '', 'ABC')] }]
  const [retained] = dialog.hits.value
  ui.clearSniffSessions()
  const newer = { ...original, timestamp: '2027-01-01T00:00:00Z', requestBody: 'ABC: replaced' }
  mock.page = () => ({ items: [newer], hasMore: false })
  mock.detail = () => ({ ...newer })
  await ui.loadSniffSessionsFromBackend()
  dialog.pick(retained, retained.matches[0], {})
  await opening
  assert.equal(p.selected.value, null)
  assert.match(p.searchPosition.value.message, /替换/)
  dialog.pick({ ...retained, timestamp: undefined }, retained.matches[0], {})
  await opening
  assert.deepEqual(p.searchPosition.value.range, { start: 0, end: 3 })
})

test('按摘要键跳转时核对时间戳，普通打开不受搜索校验影响，取消后不关闭新选区', async t => {
  const a = { ...row('a', 11), timestamp: '2026-01-01T00:00:00Z' }
  const b = row('b', 12)
  const p = await setup(t, [a, b])
  const replaced = { ...a, timestamp: '2026-01-02T00:00:00Z', revision: 45 }
  mock.detail = () => replaced
  assert.equal(await p.onRowClick(a, { key: a }), false)
  assert.equal(p.selected.value, null)
  await p.onRowClick(a)
  assert.equal(p.selected.value.timestamp, replaced.timestamp)
  const late = Promise.withResolvers()
  mock.detail = id => id === 'a' ? late.promise : b
  let current = true
  const opening = p.onRowClick(a, { key: a, current: () => current })
  current = false
  await p.onRowClick(b)
  late.resolve(replaced)
  assert.equal(await opening, undefined)
  assert.equal(p.selected.value?.id, 'b')
})

test('跨域搜索在途时切换搜索或普通选中，迟到整页不得替换当前域名、选区和排队增量', async t => {
  const p = await setup(t, [row('a', 11), row('b', 12)], 'a.test')
  for (const manual of [true, false]) {
    const late = Promise.withResolvers()
    mock.page = () => late.promise
    const first = p.openSearchMatch(hit('off-host', 'url', '', 'https'))
    await settle()
    assert.equal(ui.historyLoading.value, true)
    if (manual) {
      p.dismissSearch()
      await p.onRowClick(row('b', 12))
    } else {
      await p.openSearchMatch(hit('b', 'url', '', 'https'))
    }
    ui.applySniffBatch([row('queued', 13)])
    late.resolve({
      items: Array.from({ length: 500 }, (_, i) => ({ ...row(i ? 'other' + i : 'off-host', 999 - i), host: 'b.test' })),
      hasMore: true, nextBefore: 500,
    })
    await first
    await settle()
    assert.equal(ui.historyHost.value, 'a.test')
    assert.equal(ui.historyLoading.value, false)
    assert.deepEqual(ui.sniffSessions.value.map(item => item.id), ['a', 'b', 'queued'])
    assert.equal(p.selected.value?.id, 'b')
    if (!manual) assert.equal(p.searchPosition.value.range.start, 5)
  }
})

test('返回搜索后在途详情和跨域页不会写入，已经在原域名时不重复发起恢复查询', async t => {
  const p = await setup(t, [row('a', 11)], 'a.test')
  const late = Promise.withResolvers()
  mock.detail = () => late.promise
  const first = p.openSearchMatch(hit('a', 'reqBody', '', 'abc'))
  await settle()
  await p.returnToSearch()
  late.resolve({ ...row('a', 91), requestBody: 'abc' })
  await first
  assert.equal(p.selected.value, null)
  assert.equal(p.searchTarget.value, null)
  const page = Promise.withResolvers()
  let reads = 0
  mock.page = () => ++reads === 1 ? page.promise : { items: [], hasMore: false }
  const second = p.openSearchMatch(hit('other', 'url', '', 'https'))
  await settle()
  await p.returnToSearch()
  page.resolve({ items: [row('other')], hasMore: false })
  await second
  assert.equal(reads, 1)
  assert.equal(ui.historyHost.value, 'a.test')
  assert.deepEqual(ui.sniffSessions.value.map(item => item.id), ['a'])
  assert.equal(p.searchText.value, '原筛选')
})

async function pagedSearch(t, total) {
  const p = await setup(t, [], 'a.test')
  const remote = { ...row('other', 2000), host: 'b.test' }
  const paging = { total, reads: 0 }
  mock.page = (before, size, host) => {
    if (!host) return { items: [remote], hasMore: false }
    paging.reads++
    const last = before ? before - 1 : paging.total
    const items = Array.from({ length: Math.min(last, size) }, (_, i) => ({
      ...row('local' + (last - i), last - i), host,
    }))
    return { items, hasMore: last > size, nextBefore: items.at(-1)?.seq }
  }
  mock.detail = id => ({ ...ui.loadedSniffSession(id) })
  await ui.loadSniffSessionsFromBackend()
  return { p, paging }
}

test('工作区定位遇到更早发起的域名查询时，待查询完成后再决定是否跨域', async t => {
  const p = await setup(t, [row('local1', 1), row('local2', 2)])
  p.activeFilter.value = 'all'
  p.searchText.value = 'a.test'
  const delayed = Promise.withResolvers()
  const requests = []
  mock.page = (_before, _size, host) => {
    requests.push(host)
    return host ? delayed.promise : {
      items: Array.from({ length: 500 }, (_, i) => row('local' + (501 - i), 501 - i)),
      hasMore: true, nextBefore: 2,
    }
  }
  const pending = ui.loadSniffSessionsFromBackend({ host: 'b.test' })
  const reveal = p.revealSession('local1', undefined, 'a.test')
  await settle()
  delayed.resolve({ items: [{ ...row('other', 3), host: 'b.test' }], hasMore: false })
  await pending
  assert.equal((await reveal)?.seq, 1)
  assert.deepEqual(mock.toasts, [])
  assert.equal(ui.loadedSniffSession('local1')?.seq, 1)
  assert.deepEqual(requests, ['b.test', ''])
  assert.equal(ui.historyHost.value, '')
  assert.equal(p.searchText.value, 'a.test')
  assert.equal(ui.historyLoading.value, false)
})

test('定位等待手动查询期间若用户改查另一个域名，不再回退到旧的定位目标', async t => {
  const p = await setup(t, [row('local1')])
  p.activeFilter.value = 'all'
  p.searchText.value = ''
  const delayed = Promise.withResolvers()
  const newer = Promise.withResolvers()
  mock.page = (_before, _size, host) => host === 'b.test' ? delayed.promise : newer.promise
  const pending = ui.loadSniffSessionsFromBackend({ host: 'b.test' })
  const reveal = p.revealSession('local1', undefined, 'a.test')
  await settle()
  const latest = ui.loadSniffSessionsFromBackend({ host: 'c.test' })
  await settle()
  newer.resolve({ items: [{ ...row('other', 3), host: 'c.test' }], hasMore: false })
  await latest
  delayed.resolve({ items: [], hasMore: false })
  await pending
  assert.equal(await reveal, undefined)
  assert.equal(ui.historyHost.value, 'c.test')
  assert.equal(ui.loadedSniffSession('local1'), undefined)
})

test('工作区跳转和历史校准重叠时不把单独补入的旧会话当成已删除', async t => {
  const { p } = await pagedSearch(t, 1000)
  p.activeFilter.value = 'all'
  p.searchText.value = 'a.test'
  const read = mock.page
  const delayed = Promise.withResolvers()
  mock.page = () => delayed.promise
  const snapshot = ui.loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true })
  const reveal = p.revealSession('local1', undefined, 'a.test')
  await settle()
  delayed.resolve(read(0, 500, 'a.test'))
  await snapshot
  assert.equal((await reveal)?.seq, 1)
  assert.equal(ui.loadedSniffSession('local1')?.seq, 1)
  assert.equal(ui.historyDelta.value.removed, false)
  assert.equal(ui.sniffSessions.value.length, 501)
  assert.equal(p.searchText.value, 'a.test')
})

test('校准发生在定位读取摘要期间时重新核对，清空则取消定位', async t => {
  const { p } = await pagedSearch(t, 1000)
  p.activeFilter.value = 'all'
  p.searchText.value = ''
  const delayed = Promise.withResolvers()
  mock.summary = () => delayed.promise
  const reveal = p.revealSession('local1', undefined, 'a.test')
  await settle()
  await ui.loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true })
  mock.summary = id => ({ ...row(id), revision: 3 })
  delayed.resolve({ ...row('local1'), revision: 2 })
  assert.equal((await reveal)?.revision, 3)

  const pending = Promise.withResolvers()
  mock.page = () => pending.promise
  const snapshot = ui.loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true })
  const cancelled = p.revealSession('local2', undefined, 'a.test')
  ui.clearSniffSessions()
  pending.resolve({ items: [], hasMore: false })
  await snapshot
  assert.equal(await cancelled, undefined)
  assert.equal(ui.sniffSessions.value.length, 0)
})

test('5 万条历史单独定位最早会话，停机校准和跨域返回都只读取首页与目标', async t => {
  const { p, paging } = await pagedSearch(t, 50_000)
  p.activeFilter.value = 'all'
  p.searchText.value = ''
  mock.summary = id => row(id, 1)
  await p.revealSession('local1', undefined, 'a.test')
  assert.equal(ui.sniffSessions.value.length, 501)
  const read = mock.page
  const requests = []
  mock.page = (before, size, host) => {
    if (host) requests.push([before, size])
    return read(before, size, host)
  }
  await ui.loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true })
  assert.equal(ui.sniffSessions.value.length, 501)
  assert.deepEqual(requests, [[0, 500], [2, 1]])
  await p.openSearchMatch(hit('other', 'url', '', 'https'))
  requests.length = 0
  assert.ok(await p.returnToSearch())
  assert.deepEqual(requests, [[0, 500], [2, 1]])
  assert.equal(ui.sniffSessions.value.length, 501)
  assert.equal(ui.sniffSessions.value[0].seq, 1)
  assert.equal(ui.sniffSessions.value[1].seq, 49_501)
  await ui.loadSniffSessionsFromBackend({ earlier: true })
  assert.equal(ui.sniffSessions.value.length, 1001)
  assert.equal(ui.sniffSessions.value[1].seq, 49_001)
  assert.equal(paging.reads, 6)
})

test('散落的定位行分组校准，只接收仍存在的原会话，迟到的页不覆盖清空操作', async t => {
  const { p } = await pagedSearch(t, 5000)
  const timestamp = '2026-07-01T10:00:00Z'
  mock.summary = id => ({ ...row(id, Number(id.slice(5))), timestamp })
  for (const seq of [3, 7, 9, 510, 515]) await p.revealSession('local' + seq, undefined, 'a.test')
  const page = mock.page
  const reads = []
  mock.page = (before, size, host) => {
    reads.push([before, size])
    const result = page(before, size, host)
    if (!before) return result
    result.items = result.items.filter(r => r.seq !== 3).map(r => ({
      ...r, timestamp: r.seq === 7 ? '2026-07-01T11:00:00Z' : timestamp, duration: 100,
    }))
    return result
  }
  await ui.loadSniffSessionsFromBackend({ preserveRange: true, reconcile: true })
  assert.deepEqual(reads, [[0, 500], [516, 6], [10, 7]])
  assert.deepEqual(ui.sniffSessions.value.slice(0, 4).map(r => r.seq), [9, 510, 515, 4501])
  assert.equal(ui.loadedSniffSession('local9').duration, 100)
  const delayed = Promise.withResolvers()
  mock.page = (before, size, host) => before ? delayed.promise : page(before, size, host)
  const pending = ui.loadSniffSessionsFromBackend({ preserveRange: true })
  await settle()
  ui.clearSniffSessions()
  delayed.resolve(page(516, 6, 'a.test'))
  assert.equal(await pending, undefined)
  assert.equal(ui.sniffSessions.value.length, 0)
})

test('跨域返回保留原分页下界，新增一条时显示 501 条，继续加载更早不跳行', async t => {
  const { p, paging } = await pagedSearch(t, 999)
  assert.equal(ui.sniffSessions.value[0].seq, 500)
  await p.openSearchMatch(hit('other', 'url', '', 'https'))
  paging.total++
  assert.ok(await p.returnToSearch())
  assert.equal(ui.sniffSessions.value.length, 501)
  assert.equal(ui.sniffSessions.value[0].seq, 500)
  assert.equal(ui.historyHasMore.value, true)
  await ui.loadSniffSessionsFromBackend({ earlier: true })
  assert.equal(ui.sniffSessions.value.length, 1000)
  assert.equal(ui.sniffSessions.value[0].seq, 1)
  assert.equal(ui.historyHasMore.value, false)
})

test('跨域返回恢复加载全部，同域翻页不回退，主动换域名仍只读第一页', async t => {
  const { p, paging } = await pagedSearch(t, 501)
  await p.openSearchMatch(hit('local501', 'url', '', 'https'))
  await ui.loadSniffSessionsFromBackend({ earlier: true, all: true })
  assert.ok(await p.returnToSearch())
  assert.equal(paging.reads, 2)
  assert.equal(ui.sniffSessions.value.length, 501)
  await p.openSearchMatch(hit('other', 'url', '', 'https'))
  assert.ok(await p.returnToSearch())
  assert.equal(ui.sniffSessions.value.length, 501)
  assert.equal(ui.historyHasMore.value, false)
  await ui.loadSniffSessionsFromBackend({ host: 'new.test' })
  assert.equal(ui.sniffSessions.value.length, 500)
  assert.equal(ui.historyHasMore.value, true)
})

test('较新的历史查询取代跨域恢复时，不覆盖新域名草稿或重开搜索弹窗', async t => {
  const { p } = await pagedSearch(t, 501)
  await p.openSearchMatch(hit('other', 'url', '', 'https'))
  const late = Promise.withResolvers()
  mock.page = () => late.promise
  const returning = p.returnToSearch()
  await settle()
  mock.page = () => ({ items: [], hasMore: false })
  await ui.loadSniffSessionsFromBackend({ host: 'new.test' })
  p.historyControls.value.host = 'new.test'
  late.resolve({ items: [row('late')], hasMore: false })
  assert.equal(await returning, false)
  assert.equal(ui.historyHost.value, 'new.test')
  assert.equal(p.historyControls.value.host, 'new.test')
  assert.equal(ui.sniffSessions.value.length, 0)
})

test('跨域恢复失败保留实际生效域名和可重试入口，成功后才还原草稿和筛选', async t => {
  const a = row('a', 11)
  const b = { ...row('b', 12), host: 'b.test' }
  const p = await setup(t, [a], 'a.test')
  p.historyControls.value.host = '尚未提交'
  let fail = true
  mock.page = async (_before, _size, host) => {
    if (host && fail) throw Error('暂时无法读取')
    return { items: host ? [a] : [a, b], hasMore: false }
  }
  mock.detail = () => ({ ...b })
  await p.openSearchMatch(hit('b', 'url', '', 'https'))
  assert.equal(await p.returnToSearch(), false)
  assert.match(mock.toasts[0], /暂时无法读取/)
  assert.equal(ui.historyHost.value, '')
  assert.equal(p.historyControls.value.host, '')
  assert.deepEqual(p.displaySessions.value.map(item => item.id), ['a', 'b'])
  assert.equal(p.activeFilter.value, 'all')
  assert.equal(p.searchText.value, '')
  assert.equal(p.followTail.value, false)
  assert.equal(p.searchTarget.value?.id, 'b')
  assert.match(p.searchPosition.value.message, /重试/)
  fail = false
  assert.equal(await p.returnToSearch(), true)
  assert.equal(ui.historyHost.value, 'a.test')
  assert.equal(p.historyControls.value.host, '尚未提交')
  assert.deepEqual(ui.sniffSessions.value.map(item => item.id), ['a'])
  assert.equal(p.activeFilter.value, 'error')
  assert.equal(p.searchText.value, '原筛选')
  assert.equal(p.followTail.value, true)
  assert.equal(p.searchTarget.value, null)
})

test('点击退出定位只关闭尚未加载的目标，已加载的详情保留原文', async t => {
  const p = await setup(t)
  const late = Promise.withResolvers()
  const detail = { ...row('a'), requestBody: 'ABC content' }
  mock.detail = () => late.promise
  const result = hit('a', 'reqBody', '', 'ABC')
  const opening = p.openSearchMatch(result)
  await settle()
  assert.equal(p.detailLoading.value, true)
  p.dismissSearch()
  late.resolve(detail)
  await opening
  assert.equal(p.detailVisible.value, false)
  assert.equal(p.selected.value, null)
  assert.equal(p.detailLoading.value, false)
  await p.openSearchMatch(result)
  assert.equal(p.searchPosition.value.range.start, 0)
  p.dismissSearch()
  assert.equal(p.detailVisible.value, true)
  assert.equal(p.reqBodySource.value, detail.requestBody)
  assert.equal(p.searchPosition.value.range, undefined)
})

test('退出在途搜索时不会关闭用户随后打开且仍在加载的另一条会话', async t => {
  const p = await setup(t, [row('a', 11), row('b', 12)])
  const first = Promise.withResolvers(), second = Promise.withResolvers()
  mock.detail = id => id === 'a' ? first.promise : second.promise
  const opening = p.openSearchMatch(hit('a', 'reqBody', '', 'ABC'))
  await settle()
  const manual = p.onRowClick(row('b', 12))
  p.dismissSearch()
  first.resolve({ ...row('a', 11), requestBody: 'ABC' })
  await opening
  assert.equal(p.selected.value?.id, 'b')
  assert.equal(p.detailLoading.value, true)
  second.resolve({ ...row('b', 12), requestBody: '新会话' })
  await manual
  assert.equal(p.reqBodySource.value, '新会话')
})
