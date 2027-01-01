<template>
  <el-dialog
    v-model="commandPaletteOpen"
    width="600px"
    top="12vh"
    class="command-palette"
    append-to-body
    :show-close="false"
    @open="load"
    @opened="inputRef?.focus()"
  >
    <template #header="{ titleId }"><span :id="titleId" class="palette-title">命令面板</span></template>
    <input
      ref="inputRef"
      v-model="query"
      class="palette-input"
      placeholder="搜索模块、工具、便签、请求…"
      aria-label="搜索模块、工具、便签、请求"
      spellcheck="false"
      role="combobox"
      aria-expanded="true"
      aria-controls="command-palette-list"
      :aria-activedescendant="results.length ? `command-${active}` : undefined"
      @keydown="onKeydown"
    />
    <ul id="command-palette-list" ref="listRef" class="palette-list" role="listbox" aria-label="命令">
      <li
        v-for="(item, index) in results"
        :id="`command-${index}`"
        :key="item.key"
        role="option"
        class="palette-item"
        :class="{ active: index === active }"
        :aria-selected="index === active"
        @mousemove="active = index"
        @click="run(item)"
      >
        <span class="palette-kind">{{ item.kind }}</span>
        <span class="palette-name">{{ item.title }}</span>
        <span class="palette-hint">{{ item.hint }}</span>
      </li>
      <li v-if="!results.length" class="palette-empty">没有匹配项</li>
    </ul>
    <div class="palette-shortcuts" aria-hidden="true">
      <span><kbd>↑</kbd><kbd>↓</kbd> 选择</span>
      <span><kbd>Enter</kbd> 打开</span>
      <span><kbd>Esc</kbd> 关闭</span>
    </div>
  </el-dialog>
</template>

<script setup>
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import * as Native from '../desktop/api.js'
import { APP_MODULES, COMPONENTS } from '@/constants'
import { reportOperationError } from '@/utils/notification'
import { hasVisibleDialog } from '@/utils/desktopChrome'
import { commandPaletteOpen, requestCommandTarget } from '@/composables/useCommandPalette'
import { codecOps, loadCodecOps } from '@/composables/useCodecOps'
import { codecOpTarget } from '@/utils/codecSections'
import { initNotes, notes } from '@/composables/useNotes'
import { protoSchemaDialogOpen } from '@/composables/useProtoSchemas'
import { openProtoEditor } from '@/composables/useProtoEditor'
import { openSniffSettings } from '@/composables/useSniffSettings'
import { filterCommands } from '@/utils/commandFilter'
import { isRequestNode, walkTree } from '@/utils/requestModel'
import { runTool } from '@/utils/runTool'

const emit = defineEmits(['navigate'])
const inputRef = ref(null)
const listRef = ref(null)
const query = ref('')
const active = ref(0)
const tools = shallowRef([])
const requests = shallowRef([])

const go = (module, detail) => () => {
  if (detail) requestCommandTarget(module, detail)
  emit('navigate', module)
}

const MODULES = APP_MODULES.map(({ id, title, hint, alias }) => ({
  key: `module:${id}`, kind: '模块', title, alias, hint: alias ? `${alias} · ${hint}` : hint, run: go(id),
}))

const ACTIONS = [
  ['搜索请求记录', 'Client、Sniff 记录与离线 HAR', go(COMPONENTS.DIAGNOSTICS, { search: true })],
  ['分析抓包摘要', 'Sniff 会话耗时与收发大小', go(COMPONENTS.DIAGNOSTICS, { source: 'sniff' })],
  ['查看连接事件', 'WebSocket / SSE / gRPC', go(COMPONENTS.DIAGNOSTICS, { source: 'events' })],
  ['查看网卡用量', 'Windows 网络收发统计', go(COMPONENTS.DIAGNOSTICS, { source: 'usage' })],
  ['打开诊断文件', 'HAR / Mercury 会话 / PCAP / PCAPNG', go(COMPONENTS.DIAGNOSTICS, { openFile: true })],
  ['抓包与诊断清单', '选择记录来源和排查方式', go(COMPONENTS.DIAGNOSTICS, { guide: true })],
  ['全局搜索抓包内容', 'URL、Header、正文', go(COMPONENTS.CAPTURE, { search: true })],
  ['改包规则', '改写、断点、映射、拦截', () => openSniffSettings('rules')],
  ['上游代理', '抓包设置', () => openSniffSettings('upstream')],
  ['SSL 解密范围', '抓包设置', () => openSniffSettings('ssl')],
  ['透明抓包范围', '端口、进程、QUIC', () => openSniffSettings('redirect')],
  ['打开数据目录', '在文件管理器中查看本地数据', () => Native.OpenDataDir().catch(e => reportOperationError('打开数据目录', e))],
  ['请求历史', 'Client', go(COMPONENTS.REQUEST, { history: true })],
  ['WebSocket 客户端', 'Client', go(COMPONENTS.REQUEST, { mode: 'ws' })],
  ['gRPC 客户端', 'Client', go(COMPONENTS.REQUEST, { mode: 'grpc' })],
  ['新建 Protobuf 消息', '编辑字段并编码', () => openProtoEditor({ hex: '' })],
  ['Protobuf schema', '导入 .proto', () => { protoSchemaDialogOpen.value = true }],
].map(([title, hint, run]) => ({ key: `action:${title}`, kind: '操作', title, hint, run }))

const CODEC_TABS = [
  ['encode', 'Encode', 'Base64、URL、Hex、JSON'], ['hash', 'Hash', 'MD5、SHA、SM3'], ['hmac', 'HMAC', ''], ['crypto', 'Crypto', 'AES、SM4、ChaCha20、SM2、RSA'],
  ['jwt', 'JWT', ''], ['qr', 'QR', '二维码'], ['timestamp', 'Time', '时间戳'], ['regex', 'Regex', '正则'],
].map(([tab, title, hint]) => ({ key: `codec:${tab}`, kind: 'Codec', title, hint, run: go(COMPONENTS.CODEC, { tab }) }))

const items = computed(() => [
  ...MODULES,
  ...ACTIONS,
  ...CODEC_TABS,
  ...tools.value,
  ...requests.value,
  ...notes.value.filter((note) => !note.deletedAt).map((note) => ({
    key: `note:${note.id}`,
    kind: note.kind === 'project' ? '项目' : '便签',
    title: note.title || note.content?.trim().split('\n')[0].slice(0, 60) || '无标题',
    hint: note.nextStep || note.key || '',
    run: go(COMPONENTS.NOTE, { id: note.id }),
  })),
  ...codecOps.value.map((op) => ({ key: `op:${op.id}`, kind: 'Codec', title: op.label, hint: op.group, run: go(COMPONENTS.CODEC, codecOpTarget(op.id)) })),
])
const results = computed(() => filterCommands(items.value, query.value))
function resetSelection() {
  active.value = 0
  if (listRef.value) listRef.value.scrollTop = 0
}
watch(query, resetSelection)
watch(results, (items) => {
  if (active.value >= items.length) resetSelection()
})

async function load() {
  query.value = ''
  resetSelection()
  const quiet = (task) => task.catch((err) => console.error('命令面板加载失败:', err))
  await Promise.all([
    quiet(loadCodecOps()),
    quiet(initNotes()),
    quiet(Native.GetAppConfig().then((groups) => {
      tools.value = (groups || []).flatMap((group) => (group.buttons || []).map((tool) => ({
        key: `tool:${group.groupName}:${tool.label}`, kind: tool.isLink ? '网址' : '工具', title: tool.label, hint: group.groupName, run: () => runTool(tool, group.groupName),
      })))
    })),
    quiet(Native.LoadRequestCollection().then((raw) => {
      const found = []
      for (const project of raw ? JSON.parse(raw).projects || [] : []) {
        walkTree(project.tree, (node) => {
          if (!isRequestNode(node)) return
          found.push({
            key: `request:${project.id}:${node.id}`, kind: node.method || 'GET', title: node.name || node.url || '未命名', hint: [project.name, node.url].filter(Boolean).join(' · '),
            run: go(COMPONENTS.REQUEST, { projectId: project.id, requestId: node.id }),
          })
        })
      }
      requests.value = found
    })),
  ])
}

function run(item) {
  commandPaletteOpen.value = false
  void item.run()
}

function onKeydown(event) {
  if (event.isComposing || event.keyCode === 229) return
  const count = results.value.length
  if (event.key === 'Enter') {
    event.preventDefault()
    if (results.value[active.value] && !event.repeat) run(results.value[active.value])
    return
  }
  const step = { ArrowDown: 1, ArrowUp: -1 }[event.key]
  if (!step || !count) return
  event.preventDefault()
  active.value = (active.value + step + count) % count
  nextTick(() => listRef.value?.querySelector('.palette-item.active')?.scrollIntoView({ block: 'nearest' }))
}

function onHotkey(event) {
  if (!(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey || event.key.toLowerCase() !== 'k') return
  event.preventDefault()
  event.stopPropagation()
  if (event.repeat || event.isComposing) return
  if (commandPaletteOpen.value) commandPaletteOpen.value = false
  // 其它弹窗打开时不跳转，避免在其下方切换页面
  else if (!hasVisibleDialog()) commandPaletteOpen.value = true
}
onMounted(() => window.addEventListener('keydown', onHotkey, true))
onBeforeUnmount(() => window.removeEventListener('keydown', onHotkey, true))
</script>

<style>
.command-palette.el-dialog { max-width: calc(100vw - 32px); padding: 0; overflow: hidden; border: 1px solid var(--border-color); border-radius: 8px; background: var(--dialog-solid-bg, var(--bg-color)); }
.command-palette .el-dialog__header { position: absolute; width: 1px; height: 1px; padding: 0; overflow: hidden; clip-path: inset(50%); }
.command-palette .el-dialog__body { padding: 0; color: var(--text-color); }
.palette-input { box-sizing: border-box; width: 100%; height: 46px; padding: 0 16px; border: 0; border-bottom: 1px solid var(--divider-color); outline: none; background: transparent; color: var(--text-color); font: inherit; font-size: 15px; }
.palette-list { max-height: min(420px, 56vh); margin: 0; padding: 6px; overflow: auto; list-style: none; }
.palette-item { display: flex; align-items: center; gap: 10px; height: 34px; padding: 0 10px; border-radius: 5px; font-size: 13px; cursor: pointer; transition: background-color 0.1s ease, color 0.1s ease; }
.palette-item.active { background: var(--menu-hover-bg); color: var(--menu-hover-text); }
.palette-kind { width: 48px; flex-shrink: 0; font-size: 12px; color: var(--secondary-text); }
.palette-name { flex-shrink: 0; max-width: 60%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.palette-hint { min-width: 0; margin-left: auto; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; color: var(--secondary-text); }
.palette-empty { padding: 32px 0; text-align: center; font-size: 13px; color: var(--secondary-text); }
.palette-shortcuts { display: flex; align-items: center; justify-content: flex-end; gap: 16px; padding: 8px 14px; border-top: 1px solid var(--divider-color); font-size: 11px; color: var(--secondary-text); }
.palette-shortcuts kbd { display: inline-block; padding: 0 4px; margin-right: 2px; border: 1px solid var(--border-color); border-radius: 4px; font: 11px/16px var(--font-sans); }
</style>
