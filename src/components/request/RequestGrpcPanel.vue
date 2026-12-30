<template>
  <div class="grpc-panel">
    <section class="grpc-col">
      <div class="grpc-line">
        <el-input v-model="form.target" placeholder="https://host:443 或 http://127.0.0.1:50051" class="mono" aria-label="目标地址" @keydown.enter="send" />
        <el-button v-if="sending" type="danger" plain @click="cancel">取消</el-button>
        <el-button v-else type="primary" @click="send">发送</el-button>
      </div>
      <div class="grpc-line">
        <el-select v-model="form.method" filterable allow-create default-first-option placeholder="/pkg.Service/Method" class="grpc-method mono" aria-label="方法">
          <el-option v-for="item in protoSchemas.methods" :key="item.path" :label="item.path" :value="item.path">
            <span>{{ item.path }}</span><span class="grpc-kind">{{ methodKind(item) }}</span>
          </el-option>
        </el-select>
        <el-button @click="protoSchemaDialogOpen = true">Schema</el-button>
      </div>
      <div class="grpc-line">
        <span class="grpc-label">消息</span>
        <el-radio-group :model-value="form.messageKind" size="small" @change="setMessageKind">
          <el-radio-button value="json">JSON</el-radio-button>
          <el-radio-button value="hex">Hex</el-radio-button>
        </el-radio-group>
        <span class="grpc-note">{{ messageHint }}</span>
      </div>
      <el-input v-model="form.message" type="textarea" resize="none" class="grpc-message mono" aria-label="请求消息" />
      <span class="grpc-label">Metadata</span>
      <el-input v-model="form.metadata" type="textarea" :rows="3" resize="none" placeholder="authorization: Bearer …" class="mono" aria-label="Metadata" />
      <div class="grpc-line">
        <span class="grpc-label">代理</span>
        <el-select v-model="form.proxyMode" size="small" class="grpc-proxy" aria-label="代理">
          <el-option v-for="item in PROXY_MODES" :key="item.value" :label="item.label" :value="item.value" />
        </el-select>
        <span class="grpc-label">超时（秒）</span>
        <el-input-number v-model="form.timeout" :min="1" :max="3600" :precision="0" :controls="false" size="small" class="grpc-timeout" aria-label="超时秒数" />
      </div>
      <el-input v-if="form.proxyMode === 'custom'" v-model="form.proxyUrl" size="small" placeholder="socks5://host:port" class="mono" aria-label="自定义代理" />
    </section>
    <section class="grpc-col grpc-result" aria-live="polite">
      <div class="grpc-line grpc-status">
        <strong v-if="result" :class="result.grpcStatus === 0 ? 'grpc-ok' : 'grpc-failed'">{{ statusText }}</strong>
        <span v-else-if="sending">{{ messages.length ? '接收中 · ' + messages.length + ' 条消息' : '等待响应…' }}</span>
        <span v-else class="grpc-note">响应</span>
        <span v-if="result" class="grpc-note">{{ result.durationMs == null ? '' : result.durationMs + ' ms · ' }}{{ messages.length }} 条消息{{ result.truncated ? '（已截断）' : '' }}</span>
      </div>
      <p v-if="result?.error || result?.grpcMessage" class="grpc-error">{{ result.error || result.grpcMessage }}</p>
      <div class="grpc-messages">
        <article v-for="(message, index) in messages" :key="index" class="grpc-item">
          <header>
            <span>#{{ index + 1 }}</span>
            <span v-if="message.size != null">{{ message.size }} B</span>
            <el-button size="small" text @click="copy(message.text)">复制</el-button>
            <el-button v-if="message.hex" size="small" text @click="copy(message.hex)">复制 Hex</el-button>
          </header>
          <pre class="selectable">{{ message.text }}</pre>
        </article>
        <details v-if="result?.timings" class="grpc-item">
          <summary>Timing · 请求耗时</summary>
          <ResponseTimings :response="result" />
        </details>
        <details v-if="headerText" class="grpc-item">
          <summary>Headers / Trailers</summary>
          <pre class="selectable">{{ headerText }}</pre>
        </details>
      </div>
    </section>
  </div>
</template>

<script setup>
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { Events } from '../../desktop/runtime.js'
import * as Native from '../../desktop/api.js'
import { loadProtoSchemas, protoSchemaDialogOpen, protoSchemas } from '@/composables/useProtoSchemas'
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore'
import { normalizeGrpcSettings, PROXY_MODES } from '@/utils/requestSettings'
import { streamActivity } from '@/utils/clientActivity'
import ResponseTimings from './ResponseTimings.vue'
import { copyText } from '@/utils/cryptUtils'
import { toastSuccess, toastWarning } from '@/utils/notification'

const form = ref(normalizeGrpcSettings(getPrefSection('request')?.grpc))
watch(form, (value) => patchPrefSection('request', { grpc: { ...value } }), { deep: true })

// 两种格式的内容互不兼容，各留一份草稿
const drafts = { json: '{}', hex: '' }
function setMessageKind(kind) {
  drafts[form.value.messageKind] = form.value.message
  form.value.message = drafts[kind]
  form.value.messageKind = kind
}

const sending = ref(false)
const result = shallowRef(null)
const messages = ref([])
let requestId = ''
let activity = null

const method = computed(() => protoSchemas.value.methods.find((item) => item.path === form.value.method))
const methodKind = (item) => (item.clientStream && item.serverStream ? '双向流' : item.clientStream ? '客户端流' : item.serverStream ? '服务端流' : '')
const messageHint = computed(() => {
  if (form.value.messageKind === 'hex') return '不含 5 字节帧头'
  if (!method.value) return 'JSON 需要先导入 schema'
  return method.value.clientStream ? `${method.value.input}，多条用 JSON 数组` : method.value.input
})
const statusText = computed(() => {
  const { grpcStatus, statusName, httpStatus } = result.value
  if (grpcStatus >= 0) return `${grpcStatus} ${statusName || ''}`
  return httpStatus ? `HTTP ${httpStatus}` : '失败'
})
const headerText = computed(() => {
  const block = (title, values) => (Object.keys(values || {}).length ? [`[${title}]`, ...Object.entries(values).map(([key, value]) => `${key}: ${value}`)] : [])
  return [...block('Headers', result.value?.headers), ...block('Trailers', result.value?.trailers)].join('\n')
})

async function send() {
  if (sending.value) return
  if (!form.value.target.trim() || !form.value.method) {
    toastWarning('请填写目标地址和方法')
    return
  }
  const metadata = {}
  for (const line of form.value.metadata.split('\n')) {
    const at = line.indexOf(':', 1)
    if (at > 0) metadata[line.slice(0, at).trim()] = line.slice(at + 1).trim()
  }
  requestId = crypto.randomUUID()
  sending.value = true
  activity = streamActivity('gRPC')
  result.value = null
  messages.value = []
  try {
    const options = normalizeGrpcSettings(form.value)
    if (options.proxyMode !== 'custom') options.proxyUrl = ''
    const value = await Native.SendGRPCRequest({ ...options, metadata, requestId })
    result.value = value
    messages.value = value.messages || []
  } catch (e) {
    result.value = { grpcStatus: -1, error: e?.message || String(e), messages: [] }
  } finally {
    activity.finish(result.value)
    sending.value = false
  }
}
const cancel = () => Native.CancelHTTPRequest(requestId)

async function copy(text) {
  if (await copyText(text)) toastSuccess('已复制')
}

let off
onMounted(() => {
  loadProtoSchemas()
  off = Events.On('request-stream', ({ data }) => {
    if (!sending.value || data.requestId !== requestId) return
    if (data.type === 'grpc-open') activity.open(data)
    if (data.type === 'message') {
      activity.receive(data)
      if (messages.value.length < 1000) messages.value.push({ text: data.data, size: data.bytes })
    }
  })
})
onBeforeUnmount(() => {
  off?.()
  if (sending.value) {
    activity.finish({ streamCancelled: true })
    void cancel()
  }
})
</script>

<style scoped>
.grpc-panel { flex: 1; min-height: 0; display: grid; grid-template-columns: 1fr 1fr; }
.grpc-col { min-width: 0; min-height: 0; display: flex; flex-direction: column; gap: 10px; padding: 14px; overflow: auto; }
.grpc-result { border-left: 1px solid var(--divider-color); }
.grpc-line { display: flex; align-items: center; gap: 8px; flex-shrink: 0; min-width: 0; }
.grpc-line .el-button { margin: 0; }
.grpc-method { flex: 1; min-width: 0; }
.grpc-kind { float: right; margin-left: 16px; font-size: 12px; color: var(--secondary-text); }
.grpc-label { flex-shrink: 0; font-size: 13px; color: var(--secondary-text); }
.grpc-note { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; color: var(--secondary-text); }
.grpc-proxy { flex: 1; min-width: 70px; max-width: 150px; }
.grpc-timeout { width: 64px; }
.grpc-message { flex: 1; min-height: 120px; }
.grpc-message :deep(textarea) { height: 100%; }
.mono :deep(input), .mono :deep(textarea) { font-family: var(--font-mono); font-size: 12px; }
.grpc-status { min-height: 32px; font-size: 13px; }
.grpc-ok { color: var(--status-success-fg); }
.grpc-failed { color: var(--status-error-fg); }
.grpc-error { margin: 0; font-size: 13px; white-space: pre-wrap; overflow-wrap: anywhere; color: var(--status-error-fg); }
.grpc-messages { flex: 1; min-height: 0; overflow: auto; }
.grpc-item { border-top: 1px solid var(--divider-color); padding: 6px 0; content-visibility: auto; contain-intrinsic-size: auto 80px; }
.grpc-item header { display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--secondary-text); }
.grpc-item header .el-button { margin: 0; }
.grpc-item header .el-button:first-of-type { margin-left: auto; }
.grpc-item summary { font-size: 12px; color: var(--secondary-text); cursor: pointer; }
.grpc-item pre { margin: 4px 0; font-family: var(--font-mono); font-size: 12px; line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; }
@media (max-width: 860px) { .grpc-panel { grid-template-columns: 1fr; grid-template-rows: 1fr 1fr; } .grpc-result { border-left: 0; border-top: 1px solid var(--divider-color); } }
</style>
