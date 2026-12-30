/** Mercury 顶栏 Tab 线性图标 — viewBox 0 0 24 24，currentColor 描边 */

const base = {
  fill: 'none',
  stroke: 'currentColor',
  'stroke-width': '1.85',
  'stroke-linecap': 'round',
  'stroke-linejoin': 'round',
}

function icon(paths, overrides = {}) {
  return { ...base, ...overrides, paths }
}

/** Sniff — 放大镜 + 镜内信号波（嗅探/抓包） */
const IconSniff = icon([
  // 镜片（加大）
  'M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0',
  // 手柄（缩短）
  'M16.9 16.9 20.5 20.5',
  // 镜内信号波（小弧 + 大弧 + 信号源点）
  'M8.2 12.6a4 4 0 0 1 5.6 0',
  'M6.1 10a7 7 0 0 1 9.8 0',
  'M11 15h.01',
])

/** Client — 请求面板 + 发送箭头 */
const IconClient = icon([
  'M4 7a1.5 1.5 0 0 1 1.5-1.5h9A1.5 1.5 0 0 1 16 7v10a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 4 17V7z',
  'M4 9.5h12',
  'M17 12h4',
  'M19 9.5 21.5 12 19 14.5',
])

/** Codec — </>，加粗以便 16px 可读 */
const IconCodec = icon(
  [
    'M8.5 8 5 12l3.5 4',
    'M15.5 8 19 12l-3.5 4',
    'M13.6 8 10.4 16',
  ],
  { 'stroke-width': '2.15' },
)

/** Protobuf — 嵌套 message */
const IconProtobuf = icon([
  'M4.5 5h7v7h-7z',
  'M12.5 12h7v7h-7z',
  'M11.5 8.5h3a2 2 0 0 1 2 2V12',
  'M8 12v1.5a2 2 0 0 0 2 2h1.5',
])

/** Diff — 左右对照 +/- */
const IconDiff = icon([
  'M5 5.5A1.5 1.5 0 0 1 6.5 4H10v16H6.5A1.5 1.5 0 0 1 5 18.5v-13z',
  'M14 4h3.5A1.5 1.5 0 0 1 19 5.5v13a1.5 1.5 0 0 1-1.5 1.5H14V4z',
  'M6.75 9.5h2.5',
  'M8 8.25v2.5',
  'M15.25 14.5h2.5',
])

/** Data — 数据库 */
const IconData = icon([
  'M4.5 7c0-1.66 3.36-3 7.5-3s7.5 1.34 7.5 3-3.36 3-7.5 3-7.5-1.34-7.5-3z',
  'M4.5 7v10c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3V7',
  'M4.5 12c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3',
])

/** Tool — Feather "tool", Copyright (c) 2013-2023 Cole Bemis, MIT. See docs/第三方组件.md. */
const IconTool = icon([
  'M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z',
])

/** Note — 便签 */
const IconNote = icon([
  'M14 3v4a1 1 0 0 0 1 1h4',
  'M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z',
  'M9 13h6',
  'M9 17h4',
])

export const NAV_ICONS = {
  Sniff: IconSniff,
  Client: IconClient,
  Diagnostics: icon(['M3 4v16h18', 'M6 13h3l3-7 3 10 2-5h4']),
  Codec: IconCodec,
  Protobuf: IconProtobuf,
  Diff: IconDiff,
  Data: IconData,
  Tool: IconTool,
  Note: IconNote,
}
