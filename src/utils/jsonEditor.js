// Token-based formatting preserves large integers, exponents and duplicate keys.
const tokens = /"(?:\\.|[^"\\])*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null|[^\s]/g

export function formatJsonText(text, compact = false) {
  JSON.parse(text) // Validate only; never serialize the parsed numeric values.
  const parts = text.match(tokens) || []
  if (compact) return parts.join('')
  let depth = 0
  let output = ''
  const newline = () => '\n' + '  '.repeat(depth)
  parts.forEach((token, index) => {
    const previous = parts[index - 1]
    if (token === '{' || token === '[') {
      output += token
      depth++
      if (parts[index + 1] !== (token === '{' ? '}' : ']')) output += newline()
    } else if (token === '}' || token === ']') {
      depth--
      if (previous !== (token === '}' ? '{' : '[')) output += newline()
      output += token
    } else if (token === ',') output += ',' + newline()
    else if (token === ':') output += ': '
    else output += token
  })
  return output
}

export function highlightJson(text) {
  const escape = value => value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  const pattern = /"(?:\\.|[^"\\])*"\s*:?|-?\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b|\b(?:true|false|null)\b/g
  let cursor = 0
  let html = ''
  for (const match of text.matchAll(pattern)) {
    html += escape(text.slice(cursor, match.index))
    const value = match[0]
    const kind = value.startsWith('"') ? (value.endsWith(':') ? 'key' : 'string') : 'literal'
    html += `<span class="json-${kind}">${escape(value)}</span>`
    cursor = match.index + value.length
  }
  return html + escape(text.slice(cursor)) + '\n'
}
