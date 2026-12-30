import assert from 'node:assert/strict'
import test from 'node:test'
import { loadModule } from './load-module.mjs'

const { useRequestCollection, mock, effectScope, nextTick } = await loadModule([
  'composables/request/useRequestCollection.js', 'desktop/api.js',
], {
  'desktop/api.js': `
    export { effectScope, nextTick } from 'vue'
    export const mock = {}
    export const LoadRequestCollection = async () => mock.input
    export const SaveRequestCollection = async raw => { mock.writes.push(JSON.parse(raw)) }
  `,
  'utils/notification.js': 'export function toastWarning() {} export function reportOperationError() {}',
  'utils/durableFlush.js': `
    import { mock } from '../desktop/api.js'
    export function registerDurableFlush(flush) { mock.flush = flush; return () => {} }
  `,
})

async function open(t, data) {
  mock.input = JSON.stringify(data)
  mock.writes = []
  const scope = effectScope()
  t.after(() => scope.stop())
  const state = scope.run(useRequestCollection)
  await new Promise(resolve => setImmediate(resolve))
  return state
}

test('Client 浏览标签不写回，关闭最后一个标签也不会在渲染时重新打开', async t => {
  const state = await open(t, {
    version: 2, activeId: 'row', activeProjectId: 'p', extraPrefs: { labels: ['a'] }, extraFlag: false,
    projects: [{ id: 'p', tree: [{ type: 'request', id: 'row', name: '示例', method: 'GET' }] }],
  })
  assert.equal(state.collectionReady.value, true)
  assert.equal(state.openTabs.value[0].id, 'row')
  await nextTick()
  await mock.flush()
  assert.equal(mock.writes.length, 0)
  state.closeTab('row')
  assert.deepEqual(state.openTabs.value, [])
  await nextTick()
  await mock.flush()
  assert.equal(mock.writes.length, 1)
  assert.deepEqual(mock.writes[0].extraPrefs, { labels: ['a'] })
  assert.equal(mock.writes[0].extraFlag, false)
  assert.deepEqual(mock.writes[0].projects[0].openTabIds, [])
})

test('Client 拒绝未知版本，重新读取空的旧版集合后仅在编辑时保存偏好', async t => {
  const state = await open(t, { version: 3, projects: [] })
  assert.equal(state.collectionReady.value, false)
  assert.match(state.loadError.value, /原文件已保留/)
  mock.input = JSON.stringify({ projects: [], extraPrefs: ['旧版'] })
  await state.initCollection()
  assert.equal(state.collectionReady.value, true)
  await nextTick()
  await mock.flush()
  assert.equal(mock.writes.length, 0)
  state.renameProject(state.activeProjectId.value, '新名称')
  await nextTick()
  await mock.flush()
  assert.equal(mock.writes.length, 1)
  assert.equal(mock.writes[0].version, 2)
  assert.deepEqual(mock.writes[0].extraPrefs, ['旧版'])
  assert.equal(mock.writes[0].projects[0].name, '新名称')
})

test('项目间有同名标识时，切换后当前请求仍有可关闭的对应标签', async t => {
  const state = await open(t, {
    version: 2, activeProjectId: 'a', activeId: 'a',
    projects: ['a', 'b'].map(id => ({
      id, openTabIds: [id],
      tree: [id, 'shared'].map(key => ({ id: key, type: 'request', name: key, method: 'GET' })),
    })),
  })
  state.selectRequest('shared')
  state.selectProject('b')
  assert.equal(state.activeId.value, 'shared')
  assert.deepEqual(state.openTabs.value.map(tab => tab.id), ['b', 'shared'])
  state.closeTab('shared')
  assert.equal(state.activeId.value, 'b')
  await nextTick()
  await mock.flush()
})
