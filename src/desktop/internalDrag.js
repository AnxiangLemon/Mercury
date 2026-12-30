/**
 * Windows 上 Tauri 占用原生文件拖放。只在以下组件之间转发鼠标拖动，
 * 数据和排序规则仍归原有的 dragstart / dragover / drop 处理器。
 */
const treeNode = '.request-collection-tree .el-tree-node'
const zones = [
  ['.note-card', '.note-card, .note-grid'],
  ['.note-todo-item', '.note-todo-item, .note-todo-list'],
  ['.analysis-operation, .analysis-number', '.analysis-steps-card'],
  [treeNode, treeNode],
]
const installed = new WeakMap()

export function installInternalDrag(view = globalThis.window) {
  if (!view || !('__TAURI_INTERNALS__' in view) || !view.navigator.userAgent.includes('Windows')) return
  if (installed.has(view)) return installed.get(view)

  let press = null
  let suppressClick = false

  function send(type, node, relatedTarget = null) {
    const { clientX, clientY, dataTransfer } = press
    const event = new view.DragEvent(type, {
      bubbles: true, cancelable: true, clientX, clientY, dataTransfer, relatedTarget,
    })
    return node.dispatchEvent(event)
  }

  function hover(event) {
    const { clientX, clientY } = event
    press.clientX = clientX
    press.clientY = clientY
    const target = view.document.elementFromPoint(clientX, clientY)?.closest(press.zone)
    if (press.target && press.target !== target) send('dragleave', press.target, target)
    press.target = target
    // 与 HTML 拖放相同，只有阻止 dragover 默认行为的目标才接收 drop。
    return target && !send('dragover', target)
  }

  function finish(release = null) {
    if (press?.dataTransfer) {
      if (release && press.source.isConnected && hover(release)) {
        send('drop', press.target)
      } else {
        if (press.target) send('dragleave', press.target)
        // Element Plus 树在 dragend 提交最后一次悬停位置。取消时先悬停回自身。
        if (press.zone === treeNode && press.source.isConnected) send('dragover', press.source)
      }
      send('dragend', press.source)
    }
    press = null
  }

  function down(event) {
    finish()
    suppressClick = false
    if (event.button !== 0 || event.defaultPrevented || event.altKey) return
    const source = event.target.closest?.('[draggable="true"]')
    if (!source || source.matches(':disabled')) return
    const zone = zones.find(([selector]) => source.matches(selector))?.[1]
    if (!zone) return
    const control = event.target.closest('input, textarea, select, label, a, button, [contenteditable], .selectable')
    if (control && control !== source && source.contains(control)) return
    // 防止 WebView 同时发起原生拖动。普通按下和松开仍会产生 click。
    event.preventDefault()
    source.focus({ preventScroll: true })
    press = { source, zone, clientX: event.clientX, clientY: event.clientY }
  }

  function move(event) {
    if (!press) return
    if (!(event.buttons & 1) || !press.source.isConnected) return finish()
    if (!press.dataTransfer) {
      if (Math.hypot(event.clientX - press.clientX, event.clientY - press.clientY) < 5) return
      suppressClick = true
      press.dataTransfer = new view.DataTransfer()
      if (!send('dragstart', press.source)) return finish()
    }
    hover(event)
  }

  function escape(event) {
    if (event.key !== 'Escape' || !press?.dataTransfer) return
    event.preventDefault()
    event.stopImmediatePropagation()
    finish()
  }

  function click(event) {
    if (!suppressClick || event.detail === 0) return
    suppressClick = false
    event.preventDefault()
    event.stopImmediatePropagation()
  }

  const controller = new AbortController()
  const { signal } = controller
  view.addEventListener('mousedown', down, { capture: true, signal })
  view.addEventListener('mousemove', move, { capture: true, signal })
  view.addEventListener('mouseup', event => { if (event.button === 0) finish(event) }, { capture: true, signal })
  view.addEventListener('keydown', escape, { capture: true, signal })
  view.addEventListener('click', click, { capture: true, signal })
  view.addEventListener('blur', () => finish(), { signal })
  const dispose = () => {
    finish()
    controller.abort()
    installed.delete(view)
  }
  installed.set(view, dispose)
  return dispose
}
