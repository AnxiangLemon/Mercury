import test from 'node:test'
import assert from 'node:assert/strict'
import { encodeRequestExport, parseExportFile, serializeRequest } from '../src/utils/requestExport.js'
import { loadModule } from './load-module.mjs'

test('包含二进制正文的单请求备份保持字节和非 ASCII 名称', () => {
  const request = { id: 'bin', type: 'request', name: '附件 📁', bodyType: 'binary', bodyBase64: 'AAD/' }
  assert.deepEqual(parseExportFile(encodeRequestExport(serializeRequest(request))).request, request)
})

test('备份按 UTF-8 字节校验，允许 64 MiB 正文经 Base64 编码，OpenAPI 仍受 64 MiB 限制', () => {
  const MiB = 1024 ** 2
  const body = 'A'.repeat(Math.ceil(64 * MiB / 3) * 4)
  const envelope = '{"bodyBase64":"' + body + '"}'
  assert.equal(encodeRequestExport(envelope).length, envelope.length)
  assert.throws(() => encodeRequestExport(envelope, 'openapi'), /64 MiB/)
  assert.throws(() => encodeRequestExport('文'.repeat(43 * MiB)), /128 MiB/)
  assert.throws(() => encodeRequestExport(body + body), /128 MiB/)
})

test('导出失败只显示实际错误，导入备份使用专用文件读取接口', async () => {
  const { useRequestImport } = await loadModule(['composables/request/useRequestImport.js'], {
    'desktop/api.js': `
      export const SelectExportFile = async () => 'test-backup.json'
      export const WriteExportFile = async () => { throw new Error('写入失败') }
      export const SelectRequestBackupFile = async () => 'test-backup.json'
      export const ReadRequestBackupFile = async () => JSON.stringify({
        exportSchema: 'mercury-request-item', version: 1, request: { name:'示例', method:'GET', url:'/a' }
      })
      export const SelectSwaggerFile = async () => ''
      export const ReadSwaggerFile = async () => { throw new Error('错误读取路径') }
    `,
    'utils/notification.js': `
      export const toastWarning = msg => globalThis.backupNotices.push(msg)
      export const toastError = msg => globalThis.backupNotices.push(msg)
      export const showNotification = ({message}) => globalThis.backupNotices.push(message)
    `,
  })
  const list = []
  const project = { id: 'a', name:'A', tree:list }
  const actions = useRequestImport({
    activeProject:{value:project}, activeId:{value:''}, getTargetList:()=>list, ensureTabOpen:()=>{},
  })
  globalThis.backupNotices = []
  try {
    await actions.exportProjectBackup()
    assert.deepEqual(globalThis.backupNotices, ['写入失败'])
    await actions.importBackup()
    assert.equal(list[0].name, '示例')
    assert.match(globalThis.backupNotices[1], /已导入请求/)
  } finally {
    delete globalThis.backupNotices
  }
})

test('项目结构损坏时拒绝替换，旧标签丢失时恢复有效请求', () => {
  const project = { id:'p', tree:[{ id:'req', type:'request', method:'GET', url:'/a' }] }
  const parsed = parseExportFile({version:2, activeProjectId:'removed', activeId:'old', projects:[project]})
  assert.equal(parsed.collection.activeProjectId, 'p')
  assert.equal(parsed.collection.activeId, 'req')
  assert.equal(parsed.collection.projects[0].environments.length, 1)
  assert.throws(()=>parseExportFile({exportSchema:'mercury-request-project',project:{}}), /项目缺少/)
  assert.throws(()=>parseExportFile({version:2, projects:[project,structuredClone(project)]}), /重复/)
  assert.throws(()=>parseExportFile({version:2, projects:[{id:'p', tree:[null]}]}), /标识/)
})

test('用 Swagger 替换请求树时选中新建的请求，避免选项卡没有内容', async () => {
  const { useRequestImport } = await loadModule(['composables/request/useRequestImport.js'], {
    'desktop/api.js': `
      export const SelectSwaggerFile = async () => 'test.json'
      export const ReadSwaggerFile = async () => JSON.stringify({
        openapi:'3.0.0', info:{title:'test',version:'1'}, paths:{'/new':{get:{summary:'new',responses:{}}}}
      })
      export const ReadRequestBackupFile = async () => ''
      export const SelectRequestBackupFile = async () => ''
      export const SelectExportFile = async () => ''
      export const WriteExportFile = async () => {}
    `,
    'utils/notification.js': `
      export const toastWarning = () => {}
      export const toastError = message => { throw Error(message) }
      export const showNotification = () => {}
    `,
  })
  const activeId = {value:'old'}
  const project = {id:'proj', tree:[{id:'old', type:'request', method:'GET', url:'/old'}], openTabIds:['old'], environments:[]}
  const actions = useRequestImport({activeProject:{value:project}, activeId})
  await actions.importSwagger()
  assert.equal(actions.swaggerImportConfirmOpen.value,true)
  actions.confirmSwaggerImport('replace')
  assert.notEqual(activeId.value,'old')
  assert.ok(activeId.value)
  assert.deepEqual(project.openTabIds,[activeId.value])
})

test('合并省略环境、空环境或同名变量的项目时不丢失本地设置', async () => {
  const { useRequestImport } = await loadModule(['composables/request/useRequestImport.js'], {
    'desktop/api.js': `
      export const ReadRequestBackupFile = async () => JSON.stringify(globalThis.projectFixture)
      export const SelectRequestBackupFile = async () => 'project.json'
      export const SelectSwaggerFile = async () => ''
      export const ReadSwaggerFile = async () => ''
      export const SelectExportFile = async () => ''
      export const WriteExportFile = async () => {}
    `,
    'utils/notification.js': `
      export const toastWarning = () => {}
      export const toastError = message => { throw Error(message) }
      export const showNotification = () => {}
    `,
  })
  const local = {id:'local', name:'默认环境', baseUrl:'https://local.example', variables:[{key:'city',value:'demo'}]}
  const proj = {id:'work', tree:[], environments:[local], activeEnvId:'local'}
  const actions = useRequestImport({activeProject:{value:proj}, activeId:{value:''}})
  try {
    const empty = { id:'env', name:'默认环境', variables:[] }
    for (const environments of [undefined, [], [empty], [{...empty,baseUrl:'https://other.example',variables:[{key:'city', value:'new'}, {key:'extra',value:'42'}]}]]) {
      const project = {id:'p', tree:[], environments}
      globalThis.projectFixture = {exportSchema:'mercury-request-project',version:2,project}
      await actions.importBackup()
      assert.equal(actions.backupImportConfirmOpen.value,true)
      actions.confirmBackupImport('merge')
      assert.equal(proj.environments.length,1)
      assert.equal(proj.activeEnvId,'local')
      assert.equal(local.baseUrl,'https://local.example')
      assert.equal(local.variables[0].value,'demo')
    }
    assert.deepEqual(local.variables[1],{key:'extra',value:'42'})
    const old = {exportSchema:'mercury-request-project', version:2, project:{id:'p', tree:[{id:'a',type:'request',method:'GET'}]}}
    assert.deepEqual(parseExportFile(old).project.environments,[])
    globalThis.projectFixture = old
    await actions.importBackup()
    actions.confirmBackupImport('replace')
    assert.equal(proj.environments.length,1)
    assert.notEqual(proj.activeEnvId, 'local')
    assert.equal(proj.activeEnvId, proj.environments[0].id)
  } finally {
    delete globalThis.projectFixture
  }
})

test('带环境扩展的 OpenAPI 在合并、替换并重启后保持环境 id，坏输入在导入前报错', async () => {
  const { parseSwagger } = await import('../src/utils/swagger.js')
  const { normalizeCollection } = await import('../src/utils/requestModel.js')
  const doc = {openapi:'3.0.3',paths:{},'x-mercury-environments':[{name:'local',variables:[]}]}
  const parsed = parseSwagger(doc)
  assert.ok(parsed.environments[0].id)
  assert.throws(()=>parseSwagger({...doc,'x-mercury-environments':[{variables:[null]}]}), /变量格式/)
  const { useRequestImport } = await loadModule(['composables/request/useRequestImport.js'], {
    'desktop/api.js': `
      export const SelectSwaggerFile = async () => 'test.json'
      export const ReadSwaggerFile = async () => JSON.stringify({
        openapi:'3.0.3',paths:{'/new':{get:{responses:{}}}},'x-mercury-environments':[{name:'local',variables:[]}]
      })
      export const ReadRequestBackupFile = async () => ''
      export const SelectRequestBackupFile = async () => ''
      export const SelectExportFile = async () => ''
      export const WriteExportFile = async () => {}
    `,
    'utils/notification.js': `
      export const toastWarning = () => {}
      export const toastError = message => { throw Error(message) }
      export const showNotification = () => {}
    `,
  })
  for (const mode of ['merge','replace']) {
    const proj = {id:'p', tree:[{id:'old',type:'request',method:'GET',url:'/old'}], environments:[{id:'first',name:'first',variables:[]}]}
    const actions = useRequestImport({activeProject:{value:proj},activeId:{value:'old'}})
    await actions.importSwagger()
    actions.confirmSwaggerImport(mode)
    const id = proj.environments.find(e=>e.name === 'local').id
    assert.ok(id)
    const restored = normalizeCollection(JSON.parse(JSON.stringify({projects:[proj]})))
    assert.equal(restored.projects[0].environments.find(e=>e.name === 'local').id,id)
  }
})
