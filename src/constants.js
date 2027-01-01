export const COMPONENTS = {
  TOOLBOX: 'ToolBox',
  TREE: 'TreeData',
  DIFFHEX: 'DiffHex',
  CAPTURE: 'Capture',
  CODEC: 'Codec',
  DATA: 'Data',
  REQUEST: 'Request',
  DIAGNOSTICS: 'Diagnostics',
  NOTE: 'Note',
}

// 导航和命令面板共用模块名、图标名和排序，保留原中文入口的检索优先级。
export const APP_MODULES = [
  { id: COMPONENTS.CAPTURE, title: 'Sniff', hint: '抓包' },
  { id: COMPONENTS.REQUEST, title: 'Client', hint: 'HTTP / WebSocket / gRPC 请求' },
  { id: COMPONENTS.DIAGNOSTICS, title: 'Diagnostics', alias: '诊断', hint: 'Client / Sniff / 离线 HAR / PCAP 统计' },
  { id: COMPONENTS.CODEC, title: 'Codec', hint: '编码与加解密' },
  { id: COMPONENTS.TREE, title: 'Protobuf', hint: '解析结果' },
  { id: COMPONENTS.DIFFHEX, title: 'Diff', hint: '对比' },
  { id: COMPONENTS.DATA, title: 'Data', hint: '数据处理' },
  { id: COMPONENTS.TOOLBOX, title: 'Tool', hint: '工具箱' },
  { id: COMPONENTS.NOTE, title: 'Note', hint: '便签' },
]
