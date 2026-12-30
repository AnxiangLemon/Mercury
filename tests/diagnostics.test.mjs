import test from 'node:test'
import assert from 'node:assert/strict'
import { activityRow, activityReport, summarizeEvents, usageInterval, usageReport, traceReport, size } from '../src/utils/diagnostics.js'
import { record, filterRows, statistics, anonymousHar, compareMetrics } from '../src/utils/traffic.js'

test('诊断事件仅保留数字和限定类别，批量消息数与码 0 不丢失', () => {
  const first=activityRow({kind:'gRPC',stage:'send',at:1700000000000,bytes:44,count:3,url:'private',payload:'private'},1)
  const recv=activityRow({kind:'gRPC',stage:'receive',at:1700000000050,bytes:21},2)
  const last=activityRow({kind:'gRPC',stage:'done',at:1700000000100,status:0,error:'private'},3)
  const report=activityReport([last,recv,{...first,headers:'private'}])
  assert.equal(report.events[0].offsetMs,0)
  assert.equal(report.events[2].offsetMs,100)
  assert.equal(report.events[2].status,0)
  assert.doesNotMatch(JSON.stringify(report),/private|170000000|payload|url|headers/)
  assert.deepEqual(summarizeEvents([last,recv,first]),{sent:3,received:1,bytes:65,faults:0})
  assert.equal(activityRow({kind:'gRPC',stage:'__proto__',at:1},0),null)
  assert.equal(activityRow({kind:'HTTP',stage:'send',at:1},0),null)
  assert.equal(activityRow({kind:'SSE',stage:'open',at:NaN},0),null)
})

test('网卡计数按实际间隔计算，接口改变、回绕和睡眠不会产生虚假峰值',()=>{
  const base={tickMs:1000,generation:1,physical:true,adapters:1,received:100,sent:100,rxPackets:10,txPackets:1,errors:0,discarded:1}
  const next={...base,tickMs:2250,received:2600,sent:1350,rxPackets:18,txPackets:4,errors:1}
  const diff=usageInterval(base,next)
  assert.equal(diff.rxRate,2000)
  assert.equal(diff.txRate,1000)
  assert.equal(diff.errors,1)
  assert.equal(diff.discarded,0)
  for(const invalid of [{tickMs:0},{generation:2},{adapters:0},{received:50},{tickMs:22000},{errors:null},{sent:-1}]) {
    assert.equal(usageInterval(base,{...next,...invalid}),null)
  }
  const report=usageReport([{...diff,at:123456789,device:'private'}, diff])
  assert.equal(report.intervals[1].offsetMs,1250)
  assert.doesNotMatch(JSON.stringify(report),/private|123456789/)
  assert.equal(size(1048576),'1 MiB')
})

test('PCAP 导出消除真实文件名、完整时间和未知字段',()=>{
  const report=traceReport({name:'private',format:'PCAPNG',packets:2,bytes:8,capturedBytes:7,
    firstMs:1200000000000,lastMs:1200000000015,truncated:1,untimed:0,links:[{type:'Ethernet',packets:2,bytes:8,name:'private'}],
    bins:[{startMs:1200000000000,endMs:1200000000020,packets:2,bytes:8,note:'private'}]})
  assert.deepEqual(report.bins,[{startMs:0,endMs:20,packets:2,bytes:8}])
  assert.equal(report.durationMs,15)
  assert.doesNotMatch(JSON.stringify(report),/private|12000000000/)
})

test('性能筛选支持方法、完整站点和状态码，未知时间不进入平均值和 P95',()=>{
  const rows=[45,17,190,null].map((n,i)=>record({url:i===0?'https://sub.test.invalid/a':'https://test.invalid/b',method:i===1?'PUT':'GET',id:i,statusCode:i===2?503:200,durationMs:n}))
  assert.deepEqual(filterRows(rows,'b','2','GET','test.invalid'),[rows[3]])
  assert.equal(filterRows(rows,'','all','','test.invalid').length,3)
  assert.deepEqual(statistics(rows),{mean:84,p95:190,errors:1,sites:2})
  assert.equal(anonymousHar([rows[3]]).log.entries[0].time,-1)
  assert.equal(record({at:null}).at,'')
  assert.equal(record({url:'wss://demo.invalid/messages?secret=val#private'}).url,'wss://demo.invalid/messages')
})

test('两条记录对比以选择次序为准，缺失的耗时或大小不能按 0 处理',()=>{
  const first=record({durationMs:30.1,bytes:0,protocol:'HTTP1',phases:{dns:0,wait:23.724,ssl:-1,send:-1,blocked:11}})
  const second=record({durationMs:50.4,protocol:'HTTP2',phases:{dns:2,ssl:4,wait:14.692,send:-1}})
  assert.deepEqual([first.protocol,second.protocol],['HTTP/1.1','HTTP/2.0'])
  const metrics=compareMetrics(first,second,true)
  assert.deepEqual(metrics.map(m=>m.name),['总耗时','排队','DNS','TLS','等待','响应大小'])
  assert.deepEqual(metrics.map(m=>m.delta),[20.3,null,2,null,-9.03,null])
  assert.equal(compareMetrics(second,first)[0].delta,-20.3)
  assert.equal(compareMetrics(first,record({}))[0].delta,null)
  assert.equal(anonymousHar([second]).log.entries[0].request.httpVersion,'HTTP/2.0')
})
