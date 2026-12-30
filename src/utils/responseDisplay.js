export const RESPONSE_LAZY_CHUNK = 64 * 1024
export const RESPONSE_RESIZER_HEIGHT = 8
export const RESPONSE_PANEL_MIN = 120
const SEARCH_MATCH_LIMIT = 999
const SEARCH_CONTEXT_CHARS = 1200

function normalizeSearch(text, query, caseSensitive) {
  return {
    src: caseSensitive ? text : text.toLowerCase(),
    q: caseSensitive ? query : query.toLowerCase(),
  }
}

/** 查找第 n 个匹配（0-based）的起始位置，找不到返回 -1 */
function findNthMatch(text, query, n = 0, caseSensitive = false) {
  if (!query || !text || n < 0) return -1
  const { src, q } = normalizeSearch(text, query, caseSensitive)
  let pos = 0
  let count = 0
  while (count <= n) {
    const idx = src.indexOf(q, pos)
    if (idx < 0) return -1
    if (count === n) return idx
    count++
    pos = idx + Math.max(q.length, 1)
  }
  return -1
}

/** 统计匹配数，最多扫描到 max 个 */
export function countMatches(text, query, max = SEARCH_MATCH_LIMIT, caseSensitive = false) {
  if (!query || !text) return { count: 0, capped: false }
  const { src, q } = normalizeSearch(text, query, caseSensitive)
  let pos = 0
  let count = 0
  while (count < max) {
    const idx = src.indexOf(q, pos)
    if (idx < 0) break
    count++
    pos = idx + Math.max(q.length, 1)
  }
  const nextIdx = src.indexOf(q, pos)
  return { count, capped: nextIdx >= 0 }
}

/** 构建当前匹配附近的展示片段（不高亮全文） */
export function buildSearchSnippet(text, query, activeIndex = 0, context = SEARCH_CONTEXT_CHARS) {
  if (!query || !text) return null
  const pos = findNthMatch(text, query, activeIndex)
  if (pos < 0) return { type: 'none' }

  const end = pos + query.length
  const sliceStart = Math.max(0, pos - context)
  const sliceEnd = Math.min(text.length, end + context)

  return {
    type: 'hit',
    before: text.slice(sliceStart, pos),
    match: text.slice(pos, end),
    after: text.slice(end, sliceEnd),
    hasPrefix: sliceStart > 0,
    hasSuffix: sliceEnd < text.length,
    offset: pos,
  }
}

export function readFileAsBase64(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => {
      const result = String(reader.result || '')
      const comma = result.indexOf(',')
      resolve(comma >= 0 ? result.slice(comma + 1) : result)
    }
    reader.onerror = () => reject(reader.error || new Error('读取文件失败'))
    reader.readAsDataURL(file)
  })
}
