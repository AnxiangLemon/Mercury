import { formatJsonText } from './jsonEditor.js'

// 后端为超出抓包上限的正文追加的尾部说明。
const TRUNCATION_NOTE = /\n…\((?:[^()]*已截断[^()]*|流式正文仅保留前[^()]*)\)\s*$/

export function isTruncatedBody(source) {
  return TRUNCATION_NOTE.test(String(source || ''))
}

export function buildBodyModel(source, format = false) {
  let text = String(source || '')
  let json = false
  let error = ''
  if (format && text.trim()) {
    if (isTruncatedBody(text)) {
      error = '正文已截断，无法完整格式化'
    } else {
      try {
        text = formatJsonText(text)
        json = true
      } catch {
        error = '正文不是有效 JSON，已保留原始内容'
      }
    }
  }
  const lines = text.split(/\r\n|\n|\r/).map((text, index) => ({ text, number: index + 1, end: -1 }))
  if (json) {
    const stack = []
    lines.forEach((line, index) => {
      // Formatted JSON opens nonempty containers at the end of a line.
      if (/^\s*[}\]]/.test(line.text) && stack.length) lines[stack.pop()].end = index
      if (/[{[]$/.test(line.text)) stack.push(index)
    })
  }
  return { lines, json, error }
}

export function visibleBodyLines(lines, collapsed) {
  const result = []
  for (let index = 0; index < lines.length; index++) {
    result.push(lines[index])
    if (collapsed.has(index) && lines[index].end > index) index = lines[index].end - 1
  }
  return result
}
