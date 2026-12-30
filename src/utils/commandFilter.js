/**
 * 命令面板筛选：每个词都要命中标题或说明；标题开头 > 标题 > 说明。
 * @template {{ title: string, hint?: string, alias?: string }} T
 * @param {T[]} items
 * @param {string} query
 * @param {number} [limit]
 * @returns {T[]}
 */
export function filterCommands(items, query, limit = 60) {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean)
  if (!words.length) return items.slice(0, limit)
  const phrase = words.join(' ')
  const scored = []
  for (const item of items) {
    const title = item.title.toLowerCase()
    const alias = item.alias?.toLowerCase() || ''
    const hint = (item.hint || '').toLowerCase()
    let score = 0
    for (const word of words) {
      const at = title.indexOf(word)
      if (at === 0 || alias.startsWith(word)) score += 4
      else if (at > 0 || alias.includes(word)) score += 2
      else if (hint.includes(word)) score += 1
      else {
        score = -1
        break
      }
    }
    if (score > 0) scored.push({ item, score: score + (title === phrase || alias === phrase ? 10 : 0) })
  }
  return scored.sort((a, b) => b.score - a.score).slice(0, limit).map(({ item }) => item)
}
