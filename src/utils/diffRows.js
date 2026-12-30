/** 差异行上下保留的相同行数；超过则折叠中间段 */
const EQUAL_CONTEXT = 2
/** 至少这么多连续相同行才折叠 */
const MIN_FOLD_LINES = 8
/** 不超过这么多行时整体渲染，保留跨屏选择和复制 */
export const FULL_RENDER_ROWS = 500
const OVERSCAN_ROWS = 20

export const isDiffRow = (row) => row.kind !== 'eq' && row.kind !== 'fold'

/**
 * 折叠大段相同行，避免只有底部不同时狂滚。
 * 输入为 Rust DiffPlain 返回的 rows，输出在其中插入 { kind: 'fold', id, count }。
 */
export function buildCollapsedRows(rows, expanded = new Set()) {
  const n = rows.length
  const keep = new Uint8Array(n)
  let hasDiff = false
  for (let i = 0; i < n; i++) {
    if (!isDiffRow(rows[i])) continue
    hasDiff = true
    keep.fill(1, Math.max(0, i - EQUAL_CONTEXT), i + EQUAL_CONTEXT + 1)
  }
  if (!hasDiff) return rows

  const out = []
  let foldId = 0
  let i = 0
  while (i < n) {
    if (keep[i]) {
      out.push(rows[i++])
      continue
    }
    let end = i
    while (end < n && !keep[end]) end++
    const count = end - i
    const foldable = count >= MIN_FOLD_LINES
    if (foldable && !expanded.has(foldId)) {
      out.push({ kind: 'fold', id: foldId, count })
    } else {
      for (let k = i; k < end; k++) out.push(rows[k])
    }
    if (foldable) foldId++
    i = end
  }
  return out
}

export function collectDiffIndexes(rows) {
  const indexes = []
  rows.forEach((row, i) => {
    if (isDiffRow(row)) indexes.push(i)
  })
  return indexes
}

/** 行数较多时只渲染视口附近的行，返回半开区间 [start, end) */
export function visibleRange(total, scrollTop, viewportHeight, rowHeight) {
  if (total <= FULL_RENDER_ROWS) return { start: 0, end: total }
  const first = Math.floor(scrollTop / rowHeight)
  const count = Math.ceil(viewportHeight / rowHeight)
  const start = Math.min(Math.max(0, first - OVERSCAN_ROWS), total)
  return { start, end: Math.min(total, first + count + OVERSCAN_ROWS) }
}

function textColumns(text) {
  let columns = text.length
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i)
    if (code === 9) columns += 7
    else if (code > 0xff) columns += 1
  }
  return columns
}

/** 最长行的近似列数：虚拟列表靠它固定横向滚动宽度，避免滚动时宽度跳变 */
export function maxColumns(rows) {
  let max = 0
  for (const row of rows) {
    for (const text of [row.left, row.right]) {
      // 单个字符最多占 8 列，短行不必逐字计算
      if (text && text.length * 8 > max) max = Math.max(max, textColumns(text))
    }
  }
  return max
}
