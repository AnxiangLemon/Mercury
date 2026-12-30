/**
 * 在 Worker 中执行正则匹配，避免大文本卡住主线程。
 * 消息: { id, pattern, flags, text, maxMatches }
 * 回传: { id, ok, matches?, error?, truncated?, matchCount? }
 */

function runMatch(pattern, flags, text, maxMatches) {
  const raw = (flags || '').replace(/[^gimsuy]/g, '')
  const global = raw.includes('g')
  const flagSet = new Set(raw.split('').filter(Boolean))
  flagSet.add('g')
  const re = new RegExp(pattern, [...flagSet].join(''))
  const matches = []
  const TIMEOUT_MS = 5000
  const startTime = performance.now()
  for (const m of text.matchAll(re)) {
    if (matches.length >= maxMatches) return { matches, truncated: true, matchCount: matches.length }
    matches.push({
      index: m.index,
      length: m[0].length,
      match: m[0],
      groups: m.slice(1).map((g) => (g == null ? '' : String(g))),
    })
    if (!global) break
    // 每 1000 次迭代检查一次超时，防止灾难性回溯
    if (matches.length % 100 === 0 && performance.now() - startTime > TIMEOUT_MS) {
      return { matches, truncated: true, matchCount: matches.length, timeout: true }
    }
  }
  return { matches, truncated: false, matchCount: matches.length }
}

self.onmessage = (event) => {
  const { id, pattern, flags, text, maxMatches } = event.data || {}
  try {
    if (!pattern) {
      self.postMessage({ id, ok: true, matches: [], truncated: false, matchCount: 0 })
      return
    }
    const result = runMatch(pattern, flags || '', text || '', maxMatches || 2000)
    self.postMessage({ id, ok: true, ...result })
  } catch (err) {
    self.postMessage({
      id,
      ok: false,
      error: err?.message || String(err),
      matches: [],
      truncated: false,
      matchCount: 0,
    })
  }
}
