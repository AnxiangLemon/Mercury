/**
 * Lightweight desktop-app chrome for Tauri WebView.
 * Keep content areas (editors, response body/headers, trees) fully selectable;
 * only block whole-page Ctrl+A and a few browser-only shortcuts.
 */

const CONTENT_SELECTOR = [
  'input',
  'textarea',
  '[contenteditable="true"]',
  '[contenteditable=""]',
  '.selectable',
  '.el-textarea__inner',
  '.el-input__inner',
  '.full-textarea',
  '.themed-textarea',
  '.find-input',
  '.el-tree',
  '.el-tree-v2',
  '.el-vl-tree',
  '.tree-body',
  '.request-response-body',
  '.request-response-body-wrap',
  '.request-response-headers-scroll',
  '.request-kv-table',
  '.el-message-box__message',
  'pre',
  'code',
  'table',
  'td',
  'th',
].join(',')

const CHROME_SELECTOR = [
  '.title-bar',
  '.nav-container',
  '.footer',
  '.app-chrome',
  'button',
  '.el-button',
  '.el-menu',
  '.el-menu-item',
  '.el-radio-button',
  '.control-btn',
].join(',')

/** 有模态窗口时，后台页面的快捷键不应改变数据或切换页签。 */
export function hasVisibleDialog() {
  return [...document.querySelectorAll('.el-overlay')].some(el => el.checkVisibility())
}

// 仅移动主导航焦点，Enter / 空格交给菜单确认，经过其他模块时不触发加载。
export function moveNavFocus(event) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.isComposing) return
  const items = [...event.currentTarget.querySelectorAll('[role="menuitem"]')]
  const index = items.indexOf(event.target)
  if (index < 0) return
  let next
  switch (event.key) {
    case 'ArrowLeft': next = (index + items.length - 1) % items.length; break
    case 'ArrowRight': next = (index + 1) % items.length; break
    case 'Home': next = 0; break
    case 'End': next = items.length - 1; break
    default: return
  }
  event.preventDefault()
  items[next].focus()
}

function isEditableElement(el) {
  if (!el || el.nodeType !== 1) return false
  const tag = el.tagName
  if (tag === 'TEXTAREA') return !el.disabled
  if (tag === 'INPUT') {
    if (el.disabled) return false
    const type = (el.type || 'text').toLowerCase()
    return !['button', 'checkbox', 'radio', 'file', 'submit', 'reset', 'image', 'range', 'color', 'hidden'].includes(type)
  }
  if (el.isContentEditable) return true
  return !!el.closest?.('[contenteditable="true"], [contenteditable=""]')
}

function findContentRegion(el) {
  if (!el || el.nodeType !== 1) return null
  if (isEditableElement(el)) {
    return el.closest?.('textarea, input, [contenteditable="true"], [contenteditable=""]') || el
  }
  return el.closest?.(CONTENT_SELECTOR)
}

function isChromeTarget(el) {
  if (!el || el.nodeType !== 1) return false
  if (findContentRegion(el)) return false
  if (el === document.body || el === document.documentElement || el.id === 'app') return true
  return !!el.closest?.(CHROME_SELECTOR)
}

function selectElementContents(el) {
  if (!el) return
  if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {
    const len = el.value?.length ?? 0
    el.focus()
    try {
      el.setSelectionRange(0, len)
    } catch {
      el.select?.()
    }
    return
  }
  const selection = window.getSelection()
  if (!selection) return
  const range = document.createRange()
  range.selectNodeContents(el)
  selection.removeAllRanges()
  selection.addRange(range)
}

function insertTabInEditable(el) {
  if (!el || el.disabled || el.readOnly) return false

  if (el.tagName === 'TEXTAREA') {
    const start = el.selectionStart ?? 0
    const end = el.selectionEnd ?? start
    if (typeof el.setRangeText === 'function') {
      el.setRangeText('\t', start, end, 'end')
    } else {
      el.value = `${el.value.slice(0, start)}\t${el.value.slice(end)}`
      const pos = start + 1
      el.setSelectionRange(pos, pos)
    }
    el.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: '\t' }))
    return true
  }

  if (el.isContentEditable || el.closest?.('[contenteditable="true"], [contenteditable=""]')) {
    const editable = el.isContentEditable
      ? el
      : el.closest('[contenteditable="true"], [contenteditable=""]')
    if (!editable) return false
    editable.focus()
    if (document.execCommand) {
      document.execCommand('insertText', false, '\t')
      return true
    }
    const selection = window.getSelection()
    if (!selection?.rangeCount) return false
    const range = selection.getRangeAt(0)
    range.deleteContents()
    const node = document.createTextNode('\t')
    range.insertNode(node)
    range.setStartAfter(node)
    range.collapse(true)
    selection.removeAllRanges()
    selection.addRange(range)
    editable.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: '\t' }))
    return true
  }

  return false
}

function onTabKeydown(event) {
  if (event.key !== 'Tab' || event.shiftKey || event.ctrlKey || event.metaKey || event.altKey) return
  if (event.defaultPrevented || event.isComposing) return
  const el = event.target
  if (!isEditableElement(el)) return
  // 单行 input 仍用于焦点切换；多行编辑区插入制表符
  if (el.tagName === 'INPUT') return
  if (!insertTabInEditable(el)) return
  event.preventDefault()
  event.stopPropagation()
}

function onKeydown(event) {
  const key = event.key
  if (!key) return
  const lower = key.length === 1 ? key.toLowerCase() : key
  const ctrl = event.ctrlKey || event.metaKey

  // Browser-only shortcuts
  if (key === 'F5' || (ctrl && lower === 'r')) {
    event.preventDefault()
    return
  }
  if (ctrl && (lower === 'p' || lower === 'u')) {
    event.preventDefault()
    return
  }
  if (ctrl && (key === '+' || key === '-' || key === '=' || key === '_' || lower === '0')) {
    event.preventDefault()
    return
  }

  // Ctrl+A: only intercept when focus is on window chrome.
  // In editors / response body / tables, let the browser select normally.
  if (ctrl && !event.altKey && lower === 'a') {
    if (isEditableElement(event.target)) return
    const region = findContentRegion(event.target)
    if (region) {
      // Prefer selecting the concrete content node (pre/table), not a huge wrap
      const preferred =
        event.target.closest?.('pre, code, table, textarea, input, .request-response-body, .el-textarea__inner') ||
        region
      event.preventDefault()
      selectElementContents(preferred)
      return
    }
    if (isChromeTarget(event.target)) {
      event.preventDefault()
    }
  }
}

function onContextMenu(event) {
  // Keep native menu for content; only block on pure chrome
  if (!isChromeTarget(event.target)) return
  event.preventDefault()
}

function onDragStart(event) {
  const target = event.target
  if (!target || target.nodeType !== 1) return
  if (isEditableElement(target)) return
  if (target.closest?.('[draggable="true"], [data-allow-drag]')) return
  if (target.tagName === 'IMG' || target.closest?.('a[href], img')) {
    event.preventDefault()
  }
}

function onAuxClick(event) {
  if (event.button !== 1) return
  const link = event.target?.closest?.('a[href]')
  if (link && !isEditableElement(event.target)) {
    event.preventDefault()
  }
}

let installed = false

export function installDesktopChrome() {
  if (installed || typeof document === 'undefined') return
  installed = true

  document.addEventListener('keydown', onKeydown, true)
  // bubble：让组件内 Tab（如变量补全）先 preventDefault，再决定是否插入制表符
  document.addEventListener('keydown', onTabKeydown, false)
  document.addEventListener('contextmenu', onContextMenu, true)
  document.addEventListener('dragstart', onDragStart, true)
  document.addEventListener('auxclick', onAuxClick, true)

  document.documentElement.style.overscrollBehavior = 'none'
  if (document.body) {
    document.body.style.overscrollBehavior = 'none'
  }
}
