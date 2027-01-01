import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const ui = await loadModule([
  'composables/useSniffSessions.js', 'composables/sniff/useSniffList.js',
  'composables/sniff/useSniffActions.js', 'composables/sniff/useSniffHarExport.js', 'desktop/api.js',
], {
  'desktop/api.js': `
    export { ref, nextTick, effectScope } from 'vue'
    export const mock = {}
    export const ExportSniffHAR = () => mock.write('raw')
    export const ExportRedactedSniffHAR = () => mock.write('all')
    export const ExportRedactedSniffHARSelection = keys => mock.write(keys)
    const unexpected = () => { throw Error('额外请求') }
    export const GetCapturePage = unexpected, GetCaptureSummary = unexpected, GetCaptureDetail = unexpected,
      GetSniffRequestBody = unexpected, DeleteCapture = unexpected, ClearCaptures = unexpected,
      ExportSniffSessionsByIDs = unexpected, ExportSniffSessionsToPath = unexpected, ImportSniffSessionsPath = unexpected,
      SelectSniffOpenFile = unexpected, SelectSniffSaveFile = unexpected, BatchHTTPDissect = unexpected, StartHTTPDissect = unexpected
  `,
  'desktop/runtime.js': 'export const Events = {}',
  'utils/notification.js': `
    import { mock } from '@/desktop/api'
    export const toastError = text => { throw Error(text) }
    export const toastWarning = text => mock.warning = text
    export const toastSuccess = text => mock.success = text
    export const showNotification = () => {}, toastInfo = () => {}
  `,
  'utils/confirm.js': 'export const confirmDialog = () => {}',
  'utils/cryptUtils.js': 'export const copyText = () => {}',
  'composables/useSniffSettings.js': 'export const bypassSslHost = () => {}, openSniffSettings = () => {}',
  'composables/useRequestNavigation.js': 'export const openSessionInRequest = () => {}',
  'composables/useCommandPalette.js': 'export const requestCommandTarget = () => {}',
  'composables/useProtoEditor.js': 'export const openProtoEditor = () => {}',
})

const key = seq => ({ id: 'request-' + seq, seq, timestamp: '2026-07-01T01:02:03.123456789Z' })
const row = seq => ({
  ...key(seq), method: seq % 2 ? 'GET' : 'POST', statusCode: seq === 3 ? 200 : 404,
  host: 'private-site.invalid', url: 'https://private-site.invalid/private-path?q=private-marker',
  responseBody: 'private-response',
})
const { mock, ref } = ui

async function pane(t) {
  const writes = []
  mock.write = data => { writes.push(data); return '已导出' }
  mock.success = mock.warning = ''
  ui.clearSniffSessions()
  ui.applySniffBatch([row(1), row(2), row(3), row(4)])
  ui.historyHasMore.value = true
  const scope = ui.effectScope()
  t.after(() => { scope.stop(); ui.clearSniffSessions() })
  const searchText = ref('')
  const activeFilter = ref('all')
  const list = scope.run(() => ui.useSniffList({ searchText, activeFilter, tableRef: ref(null) }))
  const actions = ui.useSniffActions({ ...list, selected: ref(row(2)), searchText })
  const dialog = () => ui.useSniffHarExport({ sessions: actions.harExport.value })
  return { ...list, ...actions, activeFilter, searchText, writes, dialog }
}

test('筛选只使用已加载行和即时筛选条件，打开后范围固定，导出预览只保留会话身份', async t => {
  const view = await pane(t)
  view.activeFilter.value = 'error'
  view.searchText.value = 'method:GET'
  await ui.nextTick()
  assert.equal(ui.historyHasMore.value, true)
  await view.exportSniffHAR(true)
  const dialog = view.dialog()
  assert.equal(dialog.scope.value, 'all')
  assert.deepEqual(view.writes, [])
  assert.doesNotMatch(JSON.stringify(view.harExport.value), /private-/)
  ui.applySniffBatch([row(5)])
  dialog.scope.value = 'filtered'
  assert.equal(await dialog.save(), true)
  assert.deepEqual(view.writes, [[key(1)]])
  assert.deepEqual(view.snapshotFilteredKeys(), [key(1), key(5)])
  view.togglePause()
  ui.applySniffBatch([row(7)])
  assert.deepEqual(view.snapshotFilteredKeys(), [key(1), key(5)])
})

test('指定会话可沿用当前行或多选，右键选择校验原会话，原始与全量脱敏保留各自入口', async t => {
  const view = await pane(t)
  await view.exportSniffHAR()
  await view.exportSniffHAR(true)
  const dialog = view.dialog()
  await dialog.save()
  dialog.scope.value = 'selected'
  assert.deepEqual(dialog.chosen.value, [key(2)])
  dialog.selected.value = [3, 1]
  await dialog.save()
  view.onRowContextMenu(row(3))
  await view.handleContextAction('redactedHar')
  const single = view.dialog()
  assert.equal(single.scope.value, 'selected')
  await single.save()
  assert.deepEqual(view.writes, ['raw', 'all', [key(4), key(2)], [key(3)]])
  view.harExport.value = null
  view.onRowContextMenu({ ...row(3), timestamp: '2001-01-01T00:00:00Z' })
  await view.handleContextAction('redactedHar')
  assert.match(mock.warning, /重新选择/)
  assert.equal(view.harExport.value, null)
})

test('空选区、固定范围、保存取消和失败均不会回退全量或展示错误原文', async t => {
  const view = await pane(t)
  view.searchText.value = 'method:DELETE'
  await view.exportSniffHAR(true)
  const dialog = view.dialog()
  for (const scope of ['filtered', 'selected', 'unknown']) {
    dialog.scope.value = scope
    assert.equal(dialog.canSave.value, false)
    assert.equal(await dialog.save(), false)
  }
  const empty = ui.useSniffHarExport({ selection: [] })
  assert.equal(await empty.save(), false)
  assert.deepEqual(view.writes, [])
  const external = [row(4)]
  const fixed = ui.useSniffHarExport({ selection: external })
  external.push(row(2))
  fixed.scope.value = 'all'
  assert.equal(await fixed.save(), true)
  assert.deepEqual(view.writes, [[key(4)]])
  mock.success = ''
  mock.write = () => '已取消'
  assert.equal(await fixed.save(), false)
  mock.write = () => { throw Error('private-error') }
  assert.equal(await fixed.save(), false)
  assert.doesNotMatch(fixed.error.value, /private-/)
  assert.equal(mock.success, '')
})
