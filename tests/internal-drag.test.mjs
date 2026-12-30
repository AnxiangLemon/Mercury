import test from 'node:test'
import assert from 'node:assert/strict'
import { installInternalDrag } from '../src/desktop/internalDrag.js'

// 模拟窗口与组件各自的事件订阅。真实 WebView2 的交互另由桌面验收覆盖。
class DragEvent extends Event {
  constructor(name, init) {
    super(name, init)
    const { clientX, clientY, dataTransfer, relatedTarget } = init
    Object.assign(this, { clientX, clientY, dataTransfer, relatedTarget })
  }
}
class Transfer extends Map {
  setData(key, value) { this.set(key, value) }
  getData(key) { return this.get(key) }
}
function node(selector, draggable = false, parent = null) {
  return Object.assign(new EventTarget(), {
    parent, isConnected: true,
    focus() {},
    matches(query) {
      return query.split(', ').includes(selector) || (draggable && query === '[draggable="true"]')
    },
    closest(query) {
      return this.matches(query) ? this : parent?.closest(query)
    },
    contains(child) {
      return child === this || (child?.parent && this.contains(child.parent))
    },
  })
}
function fixture(sourceName, targetName = sourceName) {
  const source = node(sourceName, true)
  const target = node(targetName)
  const view = Object.assign(new EventTarget(), {
    __TAURI_INTERNALS__: {}, navigator: { userAgent: 'Windows NT 10.0' },
    DragEvent, DataTransfer: Transfer, document: { elementFromPoint: (x) => x >= 0 ? target : null },
  })
  function fire(type, x, options = {}) {
    const event = new Event(type, { cancelable: true })
    Object.defineProperty(event, 'target', { value: options.target || source })
    Object.assign(event, { button: 0, buttons: 1, clientX: x, clientY: 12, detail: 1, key: options.key })
    return view.dispatchEvent(event)
  }
  return { view, source, target, fire }
}

test('普通单击、内嵌编辑控件、外部文件与无关拖动不被接管', () => {
  const { view, source, fire } = fixture('.note-card')
  const dispose = installInternalDrag(view)
  assert.equal(dispose, installInternalDrag(view))
  let started = 0
  source.addEventListener('dragstart', () => started++)
  for (const tag of ['input', 'textarea', 'button', 'a', '[contenteditable]', '.selectable']) {
    assert.equal(fire('mousedown', 1, { target: node(tag, false, source) }), true)
    fire('mousemove', 40)
    fire('mouseup', 40)
  }
  assert.equal(fire('mousedown', 1, { target: node('unknown', true) }), true)
  assert.equal(fire('mousedown', 1, { target: node('.note-card') }), true)
  assert.equal(fire('dragover', 5), true)
  assert.equal(fire('drop', 5), true)
  fire('mousedown', 1)
  fire('mousemove', 5)
  fire('mouseup', 5)
  assert.equal(fire('click', 5), true)
  assert.equal(started, 0)
  dispose()
  assert.equal(fire('mousedown', 1), true)
  delete view.__TAURI_INTERNALS__
  assert.equal(installInternalDrag(view), undefined)
})

for (const [name, destination] of [
  ['.note-card', '.note-card'], ['.note-todo-item', '.note-todo-list'],
  ['.analysis-operation', '.analysis-steps-card'], ['.analysis-number', '.analysis-steps-card'],
]) {
  test(name + ' 在有效区域投放一次，保持数据、指针坐标和点击隔离', () => {
    const { view, source, target, fire } = fixture(name, destination)
    const dispose = installInternalDrag(view)
    const log = []
    source.addEventListener('dragstart', event => {
      event.dataTransfer.setData('text/plain', '42')
      log.push(['start', event.clientX])
    })
    target.addEventListener('dragover', event => event.preventDefault())
    target.addEventListener('drop', event => log.push(['drop', event.clientX, event.dataTransfer.getData('text/plain')]))
    source.addEventListener('dragend', () => log.push(['end']))
    assert.equal(fire('mousedown', 1, { target: node('span', false, source) }), false)
    fire('mousemove', 25)
    fire('mouseup', 50)
    assert.deepEqual(log, [['start', 1], ['drop', 50, '42'], ['end']])
    assert.equal(fire('click', 50), false)
    fire('mousedown', 1)
    fire('mouseup', 1)
    assert.equal(fire('click', 1), true)
    dispose()
  })
}

test('Esc、失焦、指针离开和未接受的拖动不投放，树取消时清除旧落点', () => {
  for (const reason of ['Escape', 'blur', 'outside', 'rejected']) {
    const { view, source, target, fire } = fixture('.request-collection-tree .el-tree-node')
    const dispose = installInternalDrag(view)
    const log = []
    source.addEventListener('dragover', () => log.push('reset'))
    source.addEventListener('dragend', () => log.push('end'))
    target.addEventListener('dragover', event => { if (reason !== 'rejected') event.preventDefault() })
    target.addEventListener('drop', () => log.push('drop'))
    target.addEventListener('dragleave', () => log.push('leave'))
    fire('mousedown', 0)
    fire('mousemove', 10)
    if (reason === 'Escape') assert.equal(fire('keydown', 10, { key: reason }), false)
    if (reason === 'blur') fire('blur', 10)
    fire('mouseup', reason === 'outside' ? -1 : 10)
    assert.deepEqual(log, ['leave', 'reset', 'end'], reason)
    dispose()
  }
})
