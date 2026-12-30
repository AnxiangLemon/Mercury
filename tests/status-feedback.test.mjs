import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { compileScript, parse } from 'vue/compiler-sfc'
import { loadModule } from './load-module.mjs'
import { APP_NAME, APP_VERSION } from '../src/appInfo.js'
import { anonymousHar } from '../src/utils/traffic.js'
import {
  appStatus, clearLoadingIfStuck, clearRecentMessages, clearSelectionHint,
  dismissStatus, pauseStatus, recentMessages, setAppStatus, setLoadingProgress, setSelectionHint,
} from '../src/composables/appStatus.js'

function fixture(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] })
  t.after(() => {
    pauseStatus(false)
    clearLoadingIfStuck('结束')
    clearRecentMessages()
    clearSelectionHint()
  })
  return ms => t.mock.timers.tick(ms)
}

test('窗口、启动页、底栏和摘要使用同一产品名和版本', async () => {
  const html = await readFile(new URL('../index.html', import.meta.url), 'utf8')
  const pkg = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8'))
  assert.equal(APP_NAME, 'Mercury')
  assert.equal(APP_VERSION, pkg.version)
  assert.ok(html.includes(`<title>${APP_NAME}</title>`))
  assert.ok(html.includes(`<div class="name">${APP_NAME}</div>`))
  assert.equal(appStatus.message, 'v' + APP_VERSION)
  assert.deepEqual(anonymousHar([]).log.creator, { name: APP_NAME, version: APP_VERSION })
})

test('关于页复制公开仓库地址，剪贴板不可用时保留地址供手动复制', async t => {
  const file = 'components/AboutDialog.vue'
  const source = await readFile(new URL('../src/' + file, import.meta.url), 'utf8')
  const { descriptor } = parse(source, { filename: file })
  const script = compileScript(descriptor, { id: 'about', genDefaultAs: 'About' })
  const { About, clipboard } = await loadModule([file], {
    [file]: script.content + '\nexport { About }; export const clipboard = {}; const navigator = { clipboard }',
    'desktop/api.js': 'export const OpenDataDir = () => {}',
    'utils/notification.js': 'export const reportOperationError = () => {}',
  })
  const tick = fixture(t)
  const dialog = About.setup({}, { emit() {}, expose() {} })
  let copied
  clipboard.writeText = text => { copied = text }
  await dialog.copyRepository()
  assert.equal(copied, 'https://github.com/AnxiangLemon/Mercury')
  assert.equal(dialog.copyState.value, 'copied')
  tick(2500)
  assert.equal(dialog.copyState.value, '')
  delete clipboard.writeText
  await dialog.copyRepository()
  assert.equal(dialog.copyState.value, 'failed')
  assert.equal(dialog.repositoryUrl, copied)
})

test('相同提示延时并合并，旧计时器不会清掉新提示或右侧选区', t => {
  const tick = fixture(t)
  setSelectionHint(' 选中  2 字节 ')
  setAppStatus({ message: '已保存', type: 'success' })
  const first = appStatus.id
  tick(2400)
  setAppStatus({ message: ' 已保存 ', type: 'success' })
  assert.equal(appStatus.id, first)
  assert.equal(recentMessages.length, 1)
  assert.equal(recentMessages[0].count, 2)
  tick(1000)
  assert.equal(appStatus.message, '已保存')
  setAppStatus({ message: '缺少名称', type: 'warning' })
  tick(4500)
  assert.equal(appStatus.message, '缺少名称')
  tick(1500)
  assert.equal(appStatus.type, 'idle')
  assert.equal(appStatus.message, 'v' + APP_VERSION)
  assert.equal(appStatus.selection, '选中 2 字节')
  assert.equal(recentMessages.length, 2)
})

test('阅读时暂停，移开后按剩余时间收起，暂停中更换文案也能正确恢复', t => {
  const tick = fixture(t)
  setAppStatus({ message: '查看详情' })
  tick(3000)
  pauseStatus(true)
  tick(30000)
  assert.equal(appStatus.type, 'info')
  pauseStatus(false)
  tick(999)
  assert.equal(appStatus.type, 'info')
  tick(1)
  assert.equal(appStatus.type, 'idle')
  pauseStatus(true)
  setAppStatus({ message: '不完整', type: 'warning' })
  setAppStatus({ message: '已修复', type: 'success' })
  tick(12000)
  assert.equal(appStatus.message, '已修复')
  pauseStatus(false)
  tick(3000)
  assert.equal(appStatus.type, 'idle')
})

test('进度无超时，无历史噪声，手动清空不打断进度', t => {
  const tick = fixture(t)
  setAppStatus({ message: '上一步完成', type: 'success' })
  setLoadingProgress('处理中 1%')
  const id = appStatus.id
  setLoadingProgress('处理中 20%')
  assert.equal(appStatus.id, id)
  assert.equal(recentMessages.length, 1)
  clearRecentMessages()
  dismissStatus()
  tick(90000)
  assert.equal(appStatus.message, '处理中 20%')
  assert.equal(recentMessages.length, 0)
  clearLoadingIfStuck('任务未完成', 'error')
  tick(6000)
  assert.equal(appStatus.type, 'error')
  dismissStatus()
  assert.equal(appStatus.type, 'idle')
  assert.equal(recentMessages[0].message, '任务未完成')
})

test('最近消息保留长文本的换行和末尾，只保留最新 20 条', t => {
  const tick = fixture(t)
  const text = '保存失败\n' + '文件名'.repeat(200) + ' END'
  for (let i = 1; i <= 24; i++) setAppStatus({ message: String(i) })
  setAppStatus({ message: text, type: 'error' })
  setAppStatus({ message: '  ' })
  assert.equal(appStatus.message, text)
  tick(8000)
  assert.equal(appStatus.type, 'idle')
  assert.equal(recentMessages.length, 20)
  assert.equal(recentMessages[0].message, text)
  assert.equal(recentMessages.at(-1).message, '6')
  clearRecentMessages()
  assert.equal(recentMessages.length, 0)
})
