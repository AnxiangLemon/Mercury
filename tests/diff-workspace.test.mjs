import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { compileScript, parse } from 'vue/compiler-sfc'
import { loadModule } from './load-module.mjs'

// Render the actual templates, including EmptyState's named actions slot.
async function component(path, name) {
  const source = await readFile(new URL('../src/components/' + path, import.meta.url), 'utf8')
  const { descriptor } = parse(source, { filename: path })
  const script = compileScript(descriptor, {
    id: name, genDefaultAs: name, inlineTemplate: true,
    templateOptions: { compilerOptions: { hoistStatic: false } },
  })
  return script.content + '\nexport { ' + name + ' }; export default ' + name
}

const diff = await component('DiffHex.vue', 'DiffHex')
const empty = await component('ui/EmptyState.vue', 'EmptyState')
const stored = {
  version: 1, activeId: '2',
  slots: [
    { id: '1', label: '历史', text1: '历史左', text2: '历史右', updatedAt: 1 },
    { id: '2', label: '当前', text1: '原左', text2: '原右', updatedAt: 2 },
  ],
}

function node(tag, text = '') {
  return { tag, text, props: {}, children: [] }
}
function remove(el) {
  if (!el.parent) return
  el.parent.children.splice(el.parent.children.indexOf(el), 1)
  el.parent = null
}
const host = {
  createElement: tag => node(tag),
  createText: text => node('#text', text),
  createComment: () => node('#comment'),
  patchProp: (el, key, _, next) => { el.props[key] = next },
  setText: (el, text) => { el.text = text },
  setElementText: (el, text) => { el.text = text; el.children = [] },
  insert(el, parent, anchor) {
    remove(el)
    el.parent = parent
    parent.children.splice(anchor ? parent.children.indexOf(anchor) : parent.children.length, 0, el)
  },
  remove,
  parentNode: el => el.parent,
  nextSibling: el => el.parent?.children[el.parent.children.indexOf(el) + 1],
}
const walk = el => [el, ...el.children.flatMap(walk)]
const tick = () => new Promise(resolve => setImmediate(resolve))

let instance = 0
async function open(t) {
  const ui = await loadModule([
    'components/DiffHex.vue', 'desktop/api.js', 'composables/useDiffSessions.js', 'composables/useDiffNavigation.js',
  ], {
    'components/DiffHex.vue': 'class ResizeObserver { observe(){} unobserve(){} disconnect(){} }\n' + diff,
    'components/ui/EmptyState.vue': empty,
    'components/ui/ModuleSubNav.vue': 'export default () => null',
    'components/diff/DiffRows.vue': 'export default () => null',
    'desktop/api.js': [
      'export { createRenderer, ref, h, KeepAlive, nextTick } from "vue"',
      'export const loads = [], saves = [], instance = ' + (++instance),
      'export const LoadDiffSessions = () => new Promise((resolve, reject) => loads.push({ resolve, reject }))',
      'export const SaveDiffSessions = raw => saves.push(JSON.parse(raw))',
      'export const DiffPlain = async () => []',
    ].join('\n'),
    'utils/preferencesStore.js': 'export const getPrefSection = () => ({}); export const patchPrefSection = () => {}',
    'utils/notification.js': 'export const showNotification = () => {}; export const reportOperationError = showNotification, toastWarning = showNotification',
    'composables/appStatus.js': 'export const STATUS_TYPE = {}, setAppStatus = () => {}, clearLoadingIfStuck = () => {}',
  })
  const visible = ui.ref(true)
  const other = () => ui.h('aside')
  const app = ui.createRenderer(host).createApp({
    render: () => ui.h(ui.KeepAlive, null, { default: () => ui.h(visible.value ? ui.DiffHex : other) }),
  })
  app.component('el-button', (props, { slots }) => ui.h('button', props, slots.default?.()))
  app.component('el-input', props => ui.h('textarea', props))
  app.component('el-icon', () => null)
  const root = node('root')
  app.mount(root)
  let mounted = true
  const close = () => {
    if (mounted) app.unmount()
    mounted = false
  }
  t.after(close)
  return {
    ...ui, visible, close,
    text: () => walk(root).map(el => el.text).join(''),
    inputs: () => walk(root).filter(el => el.tag === 'textarea'),
    retry: () => walk(root).find(el => el.tag === 'button')?.props.onClick(),
  }
}

test('读取失败时显示原因与可点击的重试按钮，切换和退出冲刷均不写空白比较组', async t => {
  const page = await open(t)
  assert.equal(page.loads.length, 1)
  assert.equal(page.inputs().length, 0)
  page.loads[0].reject(new Error('暂时无法访问缓存'))
  await tick()
  assert.match(page.text(), /读取失败/)
  assert.match(page.text(), /暂时无法访问缓存/)
  assert.match(page.text(), /重新读取/)
  assert.equal(page.inputs().length, 0)
  page.visible.value = false
  await page.nextTick()
  await page.flushDiffSessions()
  page.visible.value = true
  await page.nextTick()
  assert.deepEqual(page.saves, [])
  assert.equal(page.loads.length, 1)
  page.retry()
  await page.nextTick()
  assert.equal(page.loads.length, 2)
  assert.equal(page.inputs().length, 0)
  assert.doesNotMatch(page.text(), /重新读取/)
  await page.flushDiffSessions()
  assert.deepEqual(page.saves, [])
  page.loads[1].resolve(JSON.stringify(stored))
  await tick()
  assert.deepEqual(page.inputs().map(el => el.props.modelValue), ['原左', '原右'])
  page.inputs()[0].props['onUpdate:modelValue']('已修改')
  page.useDiffSessions().selectDiffSlot('1')
  await page.nextTick()
  assert.deepEqual(page.inputs().map(el => el.props.modelValue), ['历史左', '历史右'])
  await page.flushDiffSessions()
  assert.equal(page.saves.length, 1)
  assert.deepEqual(page.saves[0].slots[0], stored.slots[0])
  assert.equal(page.saves[0].slots[1].text1, '已修改')
  assert.equal(page.saves[0].slots[1].text2, '原右')
})

test('缓存格式错误时保留待填入的数据，仅在重试成功后应用最新一侧', async t => {
  const page = await open(t)
  page.requestDiffSide('left', '已被新请求替换')
  page.loads[0].resolve('{"slots":{}}')
  await tick()
  assert.match(page.text(), /缓存格式无效/)
  page.requestDiffSide('right', '新数据')
  await tick()
  assert.equal(page.loads.length, 1)
  await page.flushDiffSessions()
  assert.deepEqual(page.saves, [])
  page.retry()
  page.loads[1].resolve(JSON.stringify(stored))
  await tick()
  assert.equal(page.pendingDiff.value, null)
  assert.deepEqual(page.inputs().map(el => el.props.modelValue), ['原左', '新数据'])
  await page.flushDiffSessions()
  assert.deepEqual(page.saves[0].slots[0], stored.slots[0])
})

test('带待填数据的比较页在加载中关闭，迟到的读取结果不覆盖旧数据', async t => {
  const page = await open(t)
  page.requestDiffSide('right', '不应写入')
  await page.nextTick()
  page.close()
  await page.flushDiffSessions()
  assert.equal(page.pendingDiff.value, null)
  assert.deepEqual(page.saves, [])
  page.loads[0].resolve(JSON.stringify(stored))
  await tick()
  await page.flushDiffSessions()
  assert.deepEqual(page.saves, [stored])
})

test('切到其他页面时完成重试不修改原比较组，返回后只处理最新请求', async t => {
  const page = await open(t)
  page.loads[0].reject('暂时无法访问缓存')
  await tick()
  page.requestDiffSide('left', '过期数据')
  page.retry()
  page.visible.value = false
  await page.nextTick()
  page.loads[1].resolve(JSON.stringify(stored))
  await tick()
  await page.flushDiffSessions()
  assert.deepEqual(page.saves, [stored])
  page.requestDiffSide('right', '返回时的新数据')
  page.visible.value = true
  await tick()
  assert.deepEqual(page.inputs().map(el => el.props.modelValue), ['原左', '返回时的新数据'])
  await page.flushDiffSessions()
  assert.deepEqual(page.saves[1].slots[0], stored.slots[0])
})

test('离开未加载的比较页后，新建的分析比较不接收旧的填入请求', async t => {
  const page = await open(t)
  page.requestDiffSide('left', '上次未完成的请求')
  await page.nextTick()
  page.visible.value = false
  await page.nextTick()
  const comparison = page.createDiffComparison('分析结果', '基准', '当前')
  page.loads[0].resolve(JSON.stringify(stored))
  await comparison
  page.visible.value = true
  await tick()
  await page.flushDiffSessions()
  assert.deepEqual(page.inputs().map(el => el.props.modelValue), ['基准', '当前'])
  assert.deepEqual(page.saves[0].slots.slice(0, 2), stored.slots)
})
