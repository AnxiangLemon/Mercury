<template>
  <el-dialog
    :model-value="modelValue"
    title="MCP 服务"
    width="min(460px, calc(100vw - 32px))"
    class="mcp-dialog"
    align-center
    append-to-body
    @open="refresh"
    @close="emit('update:modelValue', false)"
  >
    <div v-if="status" class="mcp-body">
      <div class="mcp-row">
        <span class="mcp-label">启用</span>
        <el-switch :model-value="enabledDraft" :disabled="busy" @change="onToggle" />
        <span class="mcp-state" :class="stateClass">{{ stateText }}</span>
      </div>
      <p v-if="status.error" class="mcp-error" role="alert">{{ status.error }}</p>

      <div class="mcp-row">
        <span class="mcp-label">端口</span>
        <el-input-number v-model="portDraft" aria-label="MCP 端口" :min="1024" :max="65535" :controls="false" size="small" class="mcp-port" />
        <el-button v-if="portDraft !== status.port" size="small" type="primary" :disabled="busy || !Number.isInteger(portDraft)" @click="applyPort">应用</el-button>
        <span v-else class="mcp-muted">仅监听 127.0.0.1</span>
      </div>

      <div class="mcp-row">
        <span class="mcp-label">令牌</span>
        <code class="mcp-code">{{ maskedToken }}</code>
        <el-button size="small" text @click="copy(status.token, '令牌')">复制</el-button>
        <el-button size="small" text type="danger" :disabled="busy" @click="onResetToken">重置</el-button>
      </div>

      <div class="mcp-row">
        <span class="mcp-label">敏感头</span>
        <el-switch :model-value="!secretsDraft" :disabled="busy" @change="v => onShowSecrets(!v)" />
        <span class="mcp-muted">{{ secretsDraft ? 'Cookie / Authorization 原文提供给 AI' : 'Cookie / Authorization 打码后提供给 AI' }}</span>
      </div>

      <div class="mcp-row">
        <span class="mcp-label">发包</span>
        <el-switch :model-value="sendDraft" :disabled="busy" aria-label="允许 AI 发包" @change="onAllowSend" />
        <span class="mcp-muted">{{ sendDraft ? 'AI 可以发出真实 HTTP 请求' : '不允许 AI 发出 HTTP 请求' }}</span>
      </div>

      <p class="mcp-muted">持有令牌的本机客户端可读取抓包、网卡连接与便签，执行对比、编解码、加解密、解压和 Protobuf 解析。配置含令牌，请妥善保管。</p>

      <section class="mcp-connect">
        <div class="mcp-connect-head">
          <div class="mcp-tabs" role="tablist" aria-label="接入客户端">
            <button
              v-for="c in clients"
              :key="c.key"
              type="button"
              role="tab"
              :aria-selected="client === c.key"
              :class="{ active: client === c.key }"
              @click="client = c.key"
            >{{ c.label }}</button>
          </div>
          <el-button size="small" @click="copy(snippet.text, '接入配置')">复制</el-button>
        </div>
        <p class="mcp-muted">{{ snippet.hint }}</p>
        <pre class="mcp-pre">{{ maskToken(snippet.text) }}</pre>
      </section>
    </div>
  </el-dialog>
</template>

<script setup>
import { ref, computed, watch } from 'vue'
import * as Native from '../desktop/api.js'
import { copyText } from '@/utils/cryptUtils'
import { toastError, toastSuccess } from '@/utils/notification'
import { confirmDialog } from '@/utils/confirm'
import { mcpStatus, refreshMcpStatus } from '@/composables/useMcpStatus'

defineProps({ modelValue: { type: Boolean, default: false } })
const emit = defineEmits(['update:modelValue'])

const status = mcpStatus
const busy = ref(false)
const portDraft = ref(47821)
const client = ref('claude')
// 开关先在本地切换，避免等待后端时开关回弹、状态文字来回跳
const enabledDraft = ref(false)
const secretsDraft = ref(false)
const sendDraft = ref(false)
// 轮询会替换整个状态对象。只有实际端口变化时才更新输入框，保留未应用的草稿。
watch(() => status.value?.port, port => {
  if (port != null) portDraft.value = port
}, { immediate: true })
watch(status, s => {
  if (!busy.value && s) {
    enabledDraft.value = !!s.enabled
    secretsDraft.value = !!s.showSecrets
    sendDraft.value = !!s.allowSend
  }
}, { immediate: true })

const clients = [
  { key: 'claude', label: 'Claude Code' },
  { key: 'codex', label: 'Codex' },
  { key: 'json', label: '其他' },
]

const snippet = computed(() => {
  const url = status.value?.url || ''
  const token = status.value?.token || ''
  switch (client.value) {
    case 'codex':
      return {
        hint: '追加到 ~/.codex/config.toml',
        text: `[mcp_servers.mercury]\nurl = "${url}"\nhttp_headers = { "Authorization" = "Bearer ${token}" }`,
      }
    case 'json':
      return {
        hint: 'Cursor 等支持 HTTP MCP 的客户端，填入 mcpServers 配置',
        text: JSON.stringify({ mercury: { type: 'http', url, headers: { Authorization: `Bearer ${token}` } } }, null, 2),
      }
    default:
      return {
        hint: '在终端执行一次',
        text: `claude mcp add --transport http --scope user mercury ${url} --header "Authorization: Bearer ${token}"`,
      }
  }
})

const maskedToken = computed(() => {
  const t = status.value?.token || ''
  return t ? `${t.slice(0, 4)}••••••••${t.slice(-4)}` : ''
})
const stateText = computed(() => {
  const s = status.value
  if (busy.value) return enabledDraft.value ? '启动中…' : '关闭中…'
  if (!s?.enabled) return '已关闭'
  if (!s.running) return '未运行'
  return s.calls ? `运行中 · 已调用 ${s.calls} 次` : '运行中'
})
const stateClass = computed(() => {
  const s = status.value
  if (busy.value || !s?.enabled) return 'is-off'
  return s.running ? 'is-on' : 'is-error'
})

function maskToken(text) {
  const t = status.value?.token
  return t && text ? text.split(t).join(maskedToken.value) : text
}

async function refresh() {
  if (status.value) portDraft.value = status.value.port
  await refreshMcpStatus()
}

async function run(fn, okMsg) {
  busy.value = true
  try {
    status.value = await fn()
    if (okMsg) toastSuccess(okMsg)
  } catch (e) {
    toastError(e?.message || String(e))
    await refreshMcpStatus()
  } finally {
    busy.value = false
    enabledDraft.value = !!status.value?.enabled
    secretsDraft.value = !!status.value?.showSecrets
    sendDraft.value = !!status.value?.allowSend
  }
}

function onToggle(v) {
  enabledDraft.value = !!v
  return run(() => Native.SetMcpEnabled(!!v))
}
function onShowSecrets(v) {
  secretsDraft.value = !!v
  return run(() => Native.SetMcpShowSecrets(!!v))
}
function onAllowSend(v) {
  sendDraft.value = !!v
  return run(() => Native.SetMcpAllowSend(!!v))
}
function applyPort() { return run(() => Native.SetMcpPort(portDraft.value), '端口已更新，请同步修改客户端配置') }
async function onResetToken() {
  try {
    await confirmDialog('重置后，已接入的客户端需要更新令牌。', '重置令牌')
  } catch {
    return
  }
  await run(() => Native.ResetMcpToken(), '令牌已重置')
}

async function copy(text, label) {
  if (await copyText(text)) toastSuccess(`${label}已复制`)
  else toastError('复制失败')
}
</script>

<style scoped>
.mcp-body { display: flex; flex-direction: column; gap: 10px; font-size: 13px; color: var(--text-color); }
.mcp-row { display: flex; align-items: center; gap: 8px; min-width: 0; min-height: 28px; }
.mcp-label { width: 44px; flex-shrink: 0; color: var(--secondary-text); }
.mcp-state { font-size: 12px; white-space: nowrap; }
.mcp-state.is-on { color: var(--status-success-fg); }
.mcp-state.is-off { color: var(--secondary-text); }
.mcp-state.is-error { color: var(--status-error-fg); }
.mcp-error { margin: 0; padding: 6px 10px; border-radius: 4px; border: 1px solid var(--status-error-border); background: var(--status-error-bg); color: var(--status-error-fg); font-size: 12px; }
.mcp-port { width: 90px; }
.mcp-code { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font: 12px var(--font-mono, monospace); color: var(--text-color); }
.mcp-muted { margin: 0; color: var(--secondary-text); font-size: 12px; line-height: 1.5; }
.mcp-connect { display: flex; flex-direction: column; gap: 6px; margin-top: 4px; padding-top: 12px; border-top: 1px solid var(--divider-color); }
.mcp-connect-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
.mcp-tabs { display: inline-flex; padding: 2px; gap: 2px; border-radius: 6px; background: var(--input-bg); }
.mcp-tabs button { height: 24px; padding: 0 10px; border: 0; border-radius: 4px; background: transparent; color: var(--secondary-text); font-size: 12px; cursor: pointer; }
.mcp-tabs button:hover { color: var(--text-color); }
.mcp-tabs button.active { background: var(--surface-card, var(--bg-color)); color: var(--text-color); box-shadow: 0 1px 2px rgb(0 0 0 / 0.08); }
.mcp-pre { margin: 0; padding: 8px 10px; max-height: 120px; overflow: auto; border-radius: 4px; background: var(--input-bg); font: 12px/1.5 var(--font-mono, monospace); white-space: pre-wrap; word-break: break-all; user-select: text; -webkit-user-select: text; }
</style>
