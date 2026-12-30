<template>
  <el-dialog v-model="state.open" :title="state.title ? `编辑 Protobuf · ${state.title}` : '编辑 Protobuf'" width="780px" class="workbench-dialog" append-to-body :close-on-click-modal="false" @open="start">
    <div class="pb-edit-bar">
      <el-select v-model="message" :disabled="busy" size="small" filterable clearable placeholder="无 schema，按字段编辑" class="pb-edit-message" aria-label="消息类型" value-on-clear="" @change="decode">
        <el-option v-for="name in protoSchemas.messages" :key="name" :label="name" :value="name" />
      </el-select>
      <el-button size="small" :disabled="busy" @click="protoSchemaDialogOpen = true">Schema</el-button>
      <template v-if="frames > 1">
        <span class="pb-edit-note">第</span>
        <el-input-number v-model="frame" :disabled="busy" size="small" :min="1" :max="frames" :precision="0" :value-on-clear="1" controls-position="right" class="pb-edit-frame" aria-label="gRPC 消息序号" @change="decode" />
        <span class="pb-edit-note">/ {{ frames }} 条</span>
      </template>
      <el-checkbox v-model="grpcFrame" size="small" :disabled="busy || frames > 1" class="pb-edit-grpc">gRPC 帧头</el-checkbox>
    </div>
    <p v-if="error" class="pb-edit-error" role="alert">{{ error }}</p>
    <p v-if="unknown" class="pb-edit-error">schema 未覆盖 {{ unknown }} 字节，重新编码会丢失这部分内容；可清除消息类型改按字段编辑。</p>
    <fieldset v-if="decoded" class="pb-edit-body" :disabled="busy">
      <el-input v-if="message" v-model="json" type="textarea" resize="none" class="pb-edit-json" aria-label="JSON" spellcheck="false" />
      <ProtoFieldList v-else :key="decodeCount" :fields="fields" @converting="busy = $event" />
    </fieldset>
    <template #footer>
      <el-button :disabled="busy || !decoded" @click="copyHex">复制 Hex</el-button>
      <el-button v-if="state.onApply" :disabled="busy || !decoded" @click="apply">写回</el-button>
      <el-button type="primary" :disabled="busy || !decoded" @click="newClientDraft">新建 Client 草稿</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, ref } from 'vue'
import * as Native from '../../desktop/api.js'
import ProtoFieldList from './ProtoFieldList.vue'
import { protoEditor } from '@/composables/useProtoEditor'
import { loadProtoSchemas, protoSchemaDialogOpen, protoSchemas } from '@/composables/useProtoSchemas'
import { openDraftInRequest } from '@/composables/useRequestNavigation'
import { COMPONENTS } from '@/constants'
import { formatHexBytes, parseHexInput } from '@/utils/codecBytes'
import { applyProtoEdit, protoFrameIndex, replaceProtoMessage } from '@/utils/protoEditor'
import { confirmDialog } from '@/utils/confirm'
import { bytesToBase64 } from '@/utils/responseFormat'
import { copyText } from '@/utils/cryptUtils'
import { toastSuccess } from '@/utils/notification'

const emit = defineEmits(['navigate'])
const state = computed(() => protoEditor.value)
const message = ref('')
const json = ref('')
const fields = ref([])
const frames = ref(0)
const frame = ref(1)
const grpcFrame = ref(false)
const unknown = ref(0)
const error = ref('')
const decodeCount = ref(0)
const decoded = ref(false)
const busy = ref(false)
let decodedIndex = 0

async function start() {
  loadProtoSchemas()
  message.value = ''
  frame.value = 1
  frames.value = 0
  grpcFrame.value = false
  await decode()
}

async function decode() {
  const ticket = ++decodeCount.value
  decoded.value = false
  error.value = ''
  unknown.value = 0
  try {
    const index = protoFrameIndex(frame.value, frames.value)
    const doc = !state.value.hex && !message.value ? {} : await Native.DecodeProto(state.value.hex, message.value || '', index)
    if (ticket !== decodeCount.value) return
    decodedIndex = index
    if (doc.frames && (!frames.value || doc.frames > 1)) grpcFrame.value = true
    decoded.value = true
    json.value = doc.json || ''
    fields.value = doc.fields || []
    frames.value = doc.frames || 0
    unknown.value = doc.unknown || 0
  } catch (e) {
    if (ticket !== decodeCount.value) return
    json.value = message.value ? '{}' : ''
    fields.value = []
    error.value = e?.message || String(e)
  }
}

/** @returns {Promise<Uint8Array | null>} */
async function encode() {
  if (!decoded.value || busy.value) return null
  const ticket = decodeCount.value
  const active = state.value
  error.value = ''
  busy.value = true
  try {
    if (protoFrameIndex(frame.value, frames.value) !== decodedIndex) throw new Error('请等待消息加载后再写回')
    const hex = await Native.EncodeProto({ message: message.value || '', json: json.value, fields: fields.value, unknown: 0, frames: 0 }, grpcFrame.value)
    if (ticket !== decodeCount.value || active !== state.value || !active.open) return null
    const bytes = hex ? parseHexInput(hex) : new Uint8Array()
    return frames.value > 1 ? replaceProtoMessage(parseHexInput(active.hex), frames.value, frame.value, bytes) : bytes
  } catch (e) {
    if (ticket === decodeCount.value && active === state.value) error.value = e?.message || String(e)
    return null
  } finally {
    busy.value = false
  }
}

async function copyHex() {
  const bytes = await encode()
  if (bytes && await copyText(formatHexBytes(bytes))) toastSuccess(`已复制 ${bytes.length} 字节`)
}

async function apply() {
  const active = state.value
  const ticket = decodeCount.value
  const bytes = await encode()
  if (!bytes) return
  busy.value = true
  try {
    const current = () => active === state.value && active.open && ticket === decodeCount.value
    const applied = await applyProtoEdit(unknown.value, confirmDialog, current, () => active.onApply(formatHexBytes(bytes)))
    if (applied) active.open = false
  } finally {
    busy.value = false
  }
}

async function newClientDraft() {
  const bytes = await encode()
  if (!bytes) return
  const source = { method: 'POST', url: '', headers: { 'Content-Type': grpcFrame.value ? 'application/grpc-web+proto' : 'application/x-protobuf' } }
  state.value.open = false
  openDraftInRequest({ ...source, requestBody: '', bodyBase64: bytesToBase64(bytes) })
  emit('navigate', COMPONENTS.REQUEST)
}
</script>

<style scoped>
.pb-edit-bar { display: flex; align-items: center; gap: 8px; padding-bottom: 10px; }
.pb-edit-bar .el-button { margin: 0; }
.pb-edit-message { flex: 1; min-width: 0; max-width: 360px; }
.pb-edit-frame { width: 84px; }
.pb-edit-note { font-size: 12px; color: var(--secondary-text); }
.pb-edit-grpc { margin-left: auto; }
.pb-edit-error { margin: 0 0 8px; font-size: 12px; color: var(--status-error-fg); overflow-wrap: anywhere; }
.pb-edit-body { height: min(460px, 54vh); overflow: auto; margin: 0; padding: 6px 0 0; min-width: 0; border: 0; border-top: 1px solid var(--divider-color); }
.pb-edit-json, .pb-edit-json :deep(textarea) { height: 100%; font-family: var(--font-mono); font-size: 12px; }
</style>
