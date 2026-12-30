import test from 'node:test'
import assert from 'node:assert/strict'
import { loadModule } from './load-module.mjs'

const { useRequest, mock, effectScope, nextTick } = await loadModule([
  'composables/useRequest.js', 'desktop/api.js',
], {
  'desktop/api.js': `
    export { effectScope, nextTick } from 'vue'
    export const mock = {}
    export const LoadRequestCollection = async () => JSON.stringify(mock.saved)
    export const SaveRequestCollection = async () => {}
    export const SendHTTPRequest = raw => new Promise((resolve, reject) => {
      mock.sent.push({ id: JSON.parse(raw).requestId, resolve, reject })
    })
    export const CancelHTTPRequest = async id => { mock.cancelled.push(id) }
    export const SelectRequestBackupFile = async () => 'backup.json'
    export const ReadRequestBackupFile = async () => JSON.stringify(mock.backup)
    export const SelectExportFile = async () => ''
    export const WriteExportFile = async () => {}
    export const SelectSwaggerFile = async () => ''
    export const ReadSwaggerFile = async () => ''
  `,
  'desktop/runtime.js': `
    import { mock } from './api.js'
    export const Events = { On(name, fn) { mock.emit = data => fn({ data }) } }
  `,
  'utils/notification.js': `
    import { mock } from '../desktop/api.js'
    export const toastError = msg => mock.errors.push(msg)
    export const toastWarning = toastError
    export const reportOperationError = toastError
    export const showNotification = () => {}
  `,
})

const request = id => ({ id, type: 'request', name: id, method: 'GET', url: 'https://example.test/' })
const folder = (id, ...children) => ({ id, name: id, type: 'folder', children })
const project = (id, tree, openTabIds = []) => ({
  id, name: id, tree, openTabIds, pinnedTabIds: [],
  activeEnvId: 'env', environments: [{ id: 'env', name: 'Env', baseUrl: '', variables: [] }],
})

async function setup(t) {
  mock.saved = {
    version: 2, activeProjectId: 'a', activeId: 'one',
    projects: [
      project('a', [folder('root', folder('sub', request('one')), request('two'))], ['one', 'two']),
      project('b', [request('first'), request('open')], ['open']),
    ],
  }
  mock.sent = []
  mock.cancelled = []
  mock.errors = []
  const scope = effectScope()
  t.after(() => scope.stop())
  const app = scope.run(useRequest)
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(app.collectionReady.value, true, app.loadError.value)
  return app
}

test('删除当前项目会激活剩余项目已打开的标签，并取消原项目请求', async t => {
  const app = await setup(t)
  const pending = app.sendRequest()
  app.activeFolderId.value = 'root'
  app.removeProject('a')
  await nextTick()
  assert.equal(app.activeProjectId.value, 'b')
  assert.equal(app.activeId.value, 'open')
  assert.equal(app.activeRequest.value.id, 'open')
  assert.equal(app.activeFolderId.value, '')
  assert.deepEqual(mock.cancelled, [mock.sent[0].id])
  mock.sent[0].reject(new Error('迟到的错误'))
  await pending
  assert.deepEqual(mock.errors, [])
  assert.deepEqual(app.responsesByKey.value, {})
})

test('关闭标签和切换项目保持请求运行，删除嵌套文件夹只取消其后代', async t => {
  const app = await setup(t)
  const first = app.sendRequest()
  app.closeTab('one')
  const second = app.sendRequest()
  app.selectProject('b')
  await nextTick()
  assert.deepEqual(mock.cancelled, [])
  app.selectProject('a')
  app.removeNode('sub')
  await nextTick()
  assert.deepEqual(mock.cancelled, [mock.sent[0].id])
  assert.equal(app.sending.value, true)
  mock.sent[0].resolve('{"error":"已删除"}')
  mock.sent[1].resolve('{"statusCode":200,"body":"ok"}')
  await Promise.all([first, second])
  assert.deepEqual(mock.errors, [])
  assert.deepEqual(Object.keys(app.responsesByKey.value), ['a:two'])
  assert.equal(app.response.value.body, 'ok')
})

test('删除 SSE 后重新添加同 id 请求，迟到的事件和返回值不会污染新任务', async t => {
  const app = await setup(t)
  const first = app.sendRequest()
  const requestId = mock.sent[0].id
  mock.emit({ requestId, type: 'open', statusCode: 200 })
  mock.emit({ requestId, type: 'event', data: 'before' })
  assert.equal(app.response.value.events.length, 1)
  app.removeNode('one')
  await nextTick()
  assert.deepEqual(mock.cancelled, [requestId])
  app.activeProject.value.tree.push(request('one'))
  app.selectRequest('one')
  const second = app.sendRequest()
  mock.emit({ requestId: mock.sent[1].id, type: 'open', statusCode: 201 })
  mock.emit({ requestId, type: 'open', statusCode: 202 })
  mock.emit({ requestId, type: 'event', data: 'late' })
  mock.sent[0].resolve('{"stream":true,"statusCode":203}')
  await first
  assert.equal(app.response.value.statusCode, 201)
  assert.deepEqual(app.response.value.events, [])
  assert.equal(app.sending.value, true)
  mock.sent[1].resolve('{"statusCode":200}')
  await second
})

test('替换工作区按项目和请求 id 判断存续，跨项目同 id 不会误取消', async t => {
  const app = await setup(t)
  const first = app.sendRequest()
  app.selectProject('b')
  app.activeProject.value.tree.push(request('one'))
  app.selectRequest('one')
  const second = app.sendRequest()
  mock.backup = {
    version: 2, activeProjectId: 'b', activeId: 'one',
    projects: [project('a', [request('new')]), project('b', [request('one')])],
  }
  await app.importBackup()
  app.confirmBackupImport('replace')
  await nextTick()
  assert.deepEqual(mock.cancelled, [mock.sent[0].id])
  assert.equal(app.sending.value, true)
  mock.sent[0].resolve('{"statusCode":400}')
  mock.sent[1].resolve('{"statusCode":200}')
  await Promise.all([first, second])
  assert.equal(app.response.value.statusCode, 200)
  assert.deepEqual(Object.keys(app.responsesByKey.value), ['b:one'])
})

test('项目内移动节点不会终止 SSE，替换项目移除节点后清空流并取消', async t => {
  const app = await setup(t)
  const pending = app.sendRequest()
  const requestId = mock.sent[0].id
  mock.emit({ requestId, type: 'open', statusCode: 200 })
  const tree = app.activeProject.value.tree
  tree.push(tree[0].children[0].children.pop())
  await nextTick()
  assert.deepEqual(mock.cancelled, [])
  assert.equal(app.response.value.live, true)
  mock.backup = {
    exportSchema: 'mercury-request-project', version: 2,
    project: project('other', [request('new')]),
  }
  await app.importBackup()
  app.confirmBackupImport('replace')
  await nextTick()
  assert.deepEqual(mock.cancelled, [requestId])
  assert.deepEqual(app.responsesByKey.value, {})
  mock.sent[0].resolve('{"stream":true,"statusCode":200}')
  await pending
  assert.deepEqual(app.responsesByKey.value, {})
})

test('响应已排入微任务时同步删除节点，也不会复活响应或弹出旧错误', async t => {
  const app = await setup(t)
  const pending = app.sendRequest()
  await nextTick()
  mock.sent[0].resolve('{"error":"迟到的响应"}')
  app.removeNode('one')
  await pending
  assert.deepEqual(mock.errors, [])
  assert.deepEqual(app.responsesByKey.value, {})
})
