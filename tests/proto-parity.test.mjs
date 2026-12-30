import assert from 'node:assert/strict'
import test from 'node:test'
import { loadModule } from './load-module.mjs'
import { applyProtoEdit, convertEditorField, protoFrameIndex, replaceProtoMessage } from '../src/utils/protoEditor.js'

test('写回未知字段须确认，可取消，旧对话框和失效来源不能写入', async () => {
  let writes = 0, prompts = 0
  const confirm = async () => { prompts++ }
  const write = () => { writes++ }
  const current = () => true
  assert.equal(await applyProtoEdit(0, confirm, current, write), true)
  assert.equal(prompts, 0)
  assert.equal(await applyProtoEdit(7, async () => { throw 'cancel' }, current, write), false)
  assert.equal(await applyProtoEdit(7, confirm, () => false, write), false)
  assert.equal(writes, 1)
  assert.equal(await applyProtoEdit(7, confirm, current, write), true)
  assert.equal(writes, 2)
  assert.equal(prompts, 2)
})

async function trees(t, payload) {
  const state = {raw:JSON.stringify(payload), writes:[]}
  const key = JSON.stringify(t.name)
  globalThis[t.name] = state
  t.after(()=>{ delete globalThis[t.name] })
  const mod = await loadModule(['composables/usePbTrees.js'], {
    'desktop/api.js': `
      export const LoadPbTrees=async()=>globalThis[${key}].raw
      export const SavePbTrees=async data=>globalThis[${key}].writes.push(JSON.parse(data))
      export const GetDataTabLabels=async()=>({})
    `,
    'utils/preferencesStore.js': 'export const getPrefSection=()=>({lastPbTabKey:"2"}); export const patchPrefSection=()=>{}',
  })
  return { ...mod, ...mod.usePbTrees(), fixture: state }
}

function slot(id) {
  return {
    id, label:'标签'+id, hex:'0805',
    nodes:[{id:'N'+id,label:'08 (1) [Varint] {hex=05, val=5, zigzag=-3}'}],
  }
}

test('旧版多槽 PB 缓存从偏好恢复，点选与删除后同步当前槽位', async t => {
  const pb = await trees(t,{version:1, slots:[slot('1'),slot('2')]})
  await pb.initPbTrees()
  assert.equal(pb.activeId.value,'2')
  assert.equal(pb.getActivePbSlot().sourceTabLabel,'标签2')
  assert.equal(pb.getActivePbSlot().hex,'0805')
  assert.match(pb.activeText.value,/zigzag=-3/)
  await pb.flushPbTrees()
  assert.deepEqual(pb.fixture.writes,[], '只读不重写缓存')
  pb.selectPbSlot('1')
  await pb.flushPbTrees()
  assert.equal(pb.fixture.writes.at(-1).activeId,'1')
  pb.removePbSlot('1')
  await pb.flushPbTrees()
  assert.deepEqual(pb.fixture.writes.at(-1).slots.map(s=>s.id),['2'])
  assert.equal(pb.fixture.writes.at(-1).activeId,'2')
})

test('缓存中坏槽位、重复标识和无效子节点一律保留原文件，恢复后可重试', async t => {
  const pb = await trees(t,null)
  for (const invalid of [
    { id:'2', nodes:null },
    slot('1'),
    {id:'2',nodes:[{id:'N1',label:'parent',children:[null]}]},
    {id:'2',nodes:[{id:'N1',label:'a'},{id:'N1',label:'b'}]},
    {id:'2',nodes:[{id:'N1',label:123}]},
  ]) {
    pb.fixture.raw = JSON.stringify({slots:[slot('1'), invalid]})
    await assert.rejects(pb.initPbTrees())
    assert.equal(pb.ready.value,false)
    assert.match(pb.state.loadError,/已保留/)
    assert.deepEqual(pb.slotList.value,[])
    await assert.rejects(pb.upsertPbTree({nodes:slot('3').nodes}))
    await pb.flushPbTrees()
    assert.deepEqual(pb.fixture.writes,[])
  }
  pb.fixture.raw = JSON.stringify({slots:[slot('1')]})
  await pb.initPbTrees()
  assert.equal(pb.state.loadError,'')
  await pb.upsertPbTree({nodes:slot('3').nodes,source:{tabKey:'3',tabLabel:'新槽'},hex:'08 05'})
  await pb.flushPbTrees()
  assert.equal(pb.fixture.writes.length,1)
  const saved = pb.fixture.writes[0]
  assert.equal(saved.activeId,'3')
  assert.equal(saved.slots[1].hex,'0805')
})

test('同一轮 schema 初始化不重复读取，读取失败后可以重新加载', async t => {
  const calls = {get:0, errors:[], steps:[]}
  globalThis.pbSchemaFixture = calls
  t.after(()=>{ delete globalThis.pbSchemaFixture })
  const mod = await loadModule(['composables/useProtoSchemas.js'],{
    'desktop/api.js': `
      const calls=globalThis.pbSchemaFixture
      export const GetProtoSchemas=async()=>{
        if (++calls.get===1) throw Error('读取失败')
        return {messages:['v'+calls.get]}
      }
      export const ImportProtoSchemas=async()=>{
        calls.steps.push('import')
        await Promise.resolve()
        calls.steps.push('added')
        return {files:['a.proto']}
      }
      export const RemoveProtoSchema=async()=>{calls.steps.push('remove');return {files:[]}}
    `,
    'utils/notification.js':'export const toastError=e=>globalThis.pbSchemaFixture.errors.push(e)',
  })
  await Promise.all([mod.loadProtoSchemas(), mod.loadProtoSchemas()])
  assert.equal(calls.get,1)
  assert.match(mod.protoSchemas.value.error,/读取失败/)
  await mod.loadProtoSchemas()
  assert.equal(calls.get,2)
  assert.deepEqual(mod.protoSchemas.value.messages,['v2'])
  await mod.loadProtoSchemas()
  assert.equal(calls.get,2)
  await mod.refreshProtoSchemas()
  assert.deepEqual(mod.protoSchemas.value.messages,['v3'])
  await Promise.all([mod.importProtoSchemas(false),mod.removeProtoSchema('a.proto')])
  assert.deepEqual(calls.steps,['import','added','remove'])
  assert.deepEqual(mod.protoSchemas.value.files,[])
  assert.equal(mod.protoSchemaBusy.value,false)
})

test('gRPC 编辑只替换所选帧，清空、越界、小数和截断输入不能吞掉相邻消息', () => {
  const first = [0,0,0,0,2,8,1]
  const second = [0,0,0,0,2,8,2]
  const third = [0,0,0,0,0]
  const buffer = Uint8Array.from([255, ...first,...second,...third, 255])
  const source = buffer.subarray(1,-1)
  const edited = Uint8Array.from([0,0,0,0,3,8,150,1])
  assert.equal(protoFrameIndex(1,0),0)
  assert.deepEqual([...replaceProtoMessage(source,3,2,edited)],[...first,...edited,...third])
  for (const value of [null,undefined,0,1.5,4,NaN]) {
    assert.throws(()=>replaceProtoMessage(source,3,value,edited),/序号/)
  }
  assert.throws(()=>replaceProtoMessage(source,2,2,edited),/数量/)
  assert.throws(()=>replaceProtoMessage(source.subarray(0,-1),3,2,edited),/长度/)
  assert.throws(()=>replaceProtoMessage(source,3,2,edited.subarray(0,4)),/帧头/)
  assert.deepEqual([...source],[...first,...second,...third])
})

test('字段转换处理中删除、重排或继续编辑，不会覆盖错误的行', async () => {
  const a = {type:'varint', number:1, value:'1'}
  const b = {type:'varint', number:2, value:'2'}
  const converted = {type:'sint', number:1, value:'-1'}
  const fields = [a,b]
  const convert = async()=>converted
  const deleted = convertEditorField(fields,0,'sint',convert)
  fields.shift()
  assert.equal(await deleted,false)
  assert.deepEqual(fields,[b])
  fields.unshift(a)
  const changed = convertEditorField(fields,0,'sint',convert)
  a.value='10'
  assert.equal(await changed,false)
  assert.equal(fields[0].value,'10')
  a.value='1'
  const moved = convertEditorField(fields,0,'sint',convert)
  fields.reverse()
  assert.equal(await moved,true)
  assert.deepEqual(fields,[b,converted])
})
