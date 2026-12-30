// Preview transformations never write back to the stored note.
export function normalizeNotePreview(value = '') {
  return String(value).replace(/\r\n?/g, '\n').split('\n')
    .map(line => line.trim()).filter(line => line && !/^(?:\.{3,}|…+)$/.test(line)).join('\n')
}

function queryPattern(query) {
  const value = String(query || '').trim()
  return value ? new RegExp(value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu') : null
}

export function highlightNoteText(text, query) {
  const re = queryPattern(query)
  if (!re) return [{ text, match: false }]
  const parts = []
  let end = 0
  for (const m of text.matchAll(re)) {
    if (m.index > end) parts.push({ text: text.slice(end, m.index), match: false })
    parts.push({ text: m[0], match: true })
    end = m.index + m[0].length
  }
  if (end < text.length) parts.push({ text: text.slice(end), match: false })
  return parts
}

export function notePreviewSource(note, query = '') {
  const content = normalizeNotePreview(note.content)
  const todos = note.todos || []
  const re = queryPattern(query)
  if (re && !re.test(content)) {
    const matched = todos.find(todo => { re.lastIndex = 0; return re.test(todo.text || '') })
    if (matched) return `${matched.archived ? '已归档' : matched.done ? '已完成' : '待办'}：${normalizeNotePreview(matched.text)}`
  }
  if (content) return content
  const pending = todos.find(todo => !todo.archived && !todo.done)
  if (pending) return normalizeNotePreview(pending.text)
  const completed = todos.filter(todo => !todo.archived).length
  if (completed) return `已完成 ${completed} 项待办`
  return todos.length ? `已归档 ${todos.length} 项待办` : '暂无内容'
}

export function notePreviewSegments(text, query = '', limit = 240, links = true) {
  const re = queryPattern(query)
  const match = re?.exec(text)
  const start = match ? Math.max(0, match.index - 16) : 0
  const end = Math.min(text.length, start + Math.max(limit, (match?.[0].length || 0) + 36))
  const out = []
  const append = (value, href) => { if (value) out.push({ href, parts: highlightNoteText(value, query) }) }
  if (start > 0) append('…')
  let cursor = start
  if (links) {
    for (const url of text.matchAll(/\bhttps?:\/\/[^\s<>"']+/g)) {
      const left = Math.max(start, url.index), right = Math.min(end, url.index + url[0].length)
      if (left >= right) continue
      append(text.slice(cursor, left))
      append(text.slice(left, right), url[0])
      cursor = right
    }
  }
  append(text.slice(cursor, end))
  if (end < text.length) append('…')
  return out
}
