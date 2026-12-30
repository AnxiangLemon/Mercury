import test from 'node:test'
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { setTimeout as delay } from 'node:timers/promises'
import WebSocket, { WebSocketServer } from 'ws'
import { loadModule } from './load-module.mjs'
import { clientActivity, streamActivity } from '../src/utils/clientActivity.js'
import { normalizeGrpcSettings, normalizeSettings } from '../src/utils/requestSettings.js'

function observe(t) {
  const original = globalThis.window
  const events = []
  globalThis.window = new EventTarget()
  window.addEventListener('mercury:client-activity', e => events.push(e.detail))
  t.after(() => {
    if (original === undefined) delete globalThis.window
    else globalThis.window = original
  })
  return events
}

test('活动摘要只接受已知状态和数值，连续 2000 条事件合并，关闭前补齐汇总', t => {
  const events = observe(t)
  const extras = { url:'https://private.test/', text:'private', name:'private', id:'private', at: 10, bytes: 3 }
  clientActivity('invalid','receive',extras)
  clientActivity('WS','invalid',extras)
  clientActivity('WS','open',extras)
  for (let i=0; i<2000; i++) clientActivity('WS','receive',extras)
  clientActivity('WS','close',{...extras,status:1000})
  assert.equal(events.length,4)
  assert.deepEqual(events[0],{kind:'WS',stage:'open',at:10})
  assert.deepEqual(events[2],{kind:'WS',stage:'receive',at:10,count:1999,bytes:5997})
  assert.equal(events[3].status,1000)
  assert.doesNotMatch(JSON.stringify(events), /private/)
})

test('gRPC 结果补记尚未送达的事件，迟到消息和重复结束不会重复计数', t => {
  const events = observe(t)
  const activity = streamActivity('gRPC')
  const meta = {httpStatus:200,sentBytes:15,sentCount:2,requestId:'private'}
  activity.open(meta)
  activity.receive({bytes:7,data:'private'})
  activity.finish({...meta,receivedBytes:27,receivedCount:3,grpcStatus:0,durationMs:5})
  activity.receive({bytes:20,data:'private'})
  activity.finish({error:'private'})
  assert.deepEqual(events.map(e=>e.stage), ['open','send','receive','receive','done'])
  assert.deepEqual(events.filter(e=>e.stage==='receive').map(e=>[e.count,e.bytes]), [[1,7],[2,20]])
  assert.equal(events[1].bytes,15)
  assert.equal(events.at(-1).status,0)
  assert.equal(events.at(-1).durationMs,5)
  assert.doesNotMatch(JSON.stringify(events), /private/)
})

test('SSE 取消、错误、普通请求和无事件的单次 gRPC 使用实际状态', t => {
  const events = observe(t)
  streamActivity('SSE').finish({statusCode:200,body:'private'})
  assert.equal(events.length,0)
  const sse = streamActivity('SSE')
  sse.open({statusCode:200})
  sse.receive({bytes:4})
  sse.finish({stream:true,streamCancelled:true,statusCode:200,receivedCount:1,receivedBytes:4})
  assert.deepEqual(events.map(e=>e.stage),['open','receive','close'])
  streamActivity('SSE').finish({statusCode:400,stream:true,streamError:'private'})
  assert.equal(events.at(-1).stage,'error')
  streamActivity('gRPC').finish({httpStatus:200,grpcStatus:12,receivedCount:1,receivedBytes:0,sentCount:1,sentBytes:0})
  assert.deepEqual(events.slice(-4).map(e=>e.stage),['open','send','receive','error'])
  assert.equal(events.at(-2).bytes,0)
  assert.equal(events.at(-1).status,12)
  assert.doesNotMatch(JSON.stringify(events), /private/)
})

test('真实本机 WebSocket 按 UTF-8 和二进制字节计数，暂停接收不停止传输', async t => {
  const { useWsSession } = await loadModule(['composables/useWsSession.js'], {
    'utils/preferencesStore.js': 'export const getPrefSection=()=>({}); export const patchPrefSection=()=>{}',
  })
  const events = observe(t)
  const previous = globalThis.WebSocket
  globalThis.WebSocket = WebSocket
  const ws = useWsSession()
  const server = new WebSocketServer({host:'127.0.0.1',port:0})
  t.after(() => {
    for (const client of server.clients) client.terminate()
    server.close()
    globalThis.WebSocket = previous
  })
  await once(server,'listening')
  ws.state.url = 'ws://127.0.0.1:' + server.address().port + '/private'
  const connected = once(server,'connection')
  ws.connect()
  const [client] = await connected
  async function until(condition) {
    for (let i=0; i<150 && !condition();i++) await delay(10)
    assert.ok(condition(), '等待本地 WebSocket 状态超时')
  }
  await until(()=>ws.connected.value)
  const received = once(client,'message')
  assert.equal(ws.send('中文'),true)
  assert.equal((await received)[0].toString(),'中文')
  client.send('private')
  client.send(Buffer.from([255,0,7]))
  await until(()=>ws.state.messages.some(m=>m.text.includes('ff 00 07')))
  ws.state.paused = true
  client.send('paused')
  await until(()=>events.filter(e=>e.stage==='receive').reduce((n,e)=>n+e.count,0) === 3)
  assert.equal(ws.state.messages.some(m=>m.text==='paused'),false)
  ws.state.clearOnSend = true
  ws.state.sendText = 'draft'
  ws.state.pingIntervalSec = 0.2
  ws.state.pingPayload = 'tick'
  const scheduled = once(client, 'message')
  ws.startPing()
  assert.equal((await scheduled)[0].toString(), 'tick')
  ws.stopPing()
  assert.equal(ws.state.sendText, 'draft')
  client.close(1000)
  await until(()=>ws.state.status==='closed')
  assert.equal(events[0].stage,'open')
  assert.equal(events.find(e=>e.stage==='send').bytes,6)
  assert.equal(events.at(-1).status,1000)
  assert.equal(events.filter(e=>e.stage==='receive').reduce((n,e)=>n+e.bytes,0),16)
  assert.doesNotMatch(JSON.stringify(events),/private|paused|中文|ff 00 07/)
})

test('导入的 HTTP 和 gRPC 设置只保留可用选项，超时限制为整秒', () => {
  const grpc = normalizeGrpcSettings({target:'http://localhost',method:'/abc',messageKind:'hex',message:'01',proxyMode:'mercury',timeout:123,ignored:1})
  assert.deepEqual(grpc,{target:'http://localhost',method:'/abc',messageKind:'hex',message:'01',metadata:'',proxyMode:'mercury',proxyUrl:'',timeout:123})
  assert.equal(normalizeGrpcSettings({proxyMode:'bogus'}).proxyMode,'none')
  assert.equal(normalizeSettings({timeout:1.2}).timeout,60)
  assert.equal(normalizeGrpcSettings({timeout:3601}).timeout,60)
  assert.equal(normalizeGrpcSettings({target:[],metadata:null}).target,'')
})
