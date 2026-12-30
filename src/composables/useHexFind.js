/** 普通字符串查找（可区分大小写） */
export function findTextMatch(text, query, fromIndex = 0, direction = 1, caseSensitive = false) {
  const needle = String(query ?? '')
  if (!needle) return null
  const source = String(text ?? '')
  if (!source) return null

  const hay = caseSensitive ? source : source.toLowerCase()
  const n = caseSensitive ? needle : needle.toLowerCase()
  if (hay.length < n.length) return null

  if (direction > 0) {
    const startFrom = Math.max(0, fromIndex)
    let idx = hay.indexOf(n, startFrom)
    if (idx === -1 && startFrom > 0) idx = hay.indexOf(n, 0)
    if (idx === -1) return null
    return { start: idx, end: idx + needle.length, index: idx }
  }

  const startFrom = Math.max(0, fromIndex - 1)
  let idx = hay.lastIndexOf(n, startFrom)
  if (idx === -1 && startFrom < hay.length - 1) idx = hay.lastIndexOf(n)
  if (idx === -1) return null
  return { start: idx, end: idx + needle.length, index: idx }
}
