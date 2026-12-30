<template>
  <div
    ref="dropRoot"
    class="tab-pane-body-fill"
    :class="{ 'body-dragover': dragOver }"
    @dragover.prevent="dragOver = true"
    @dragleave.prevent="dragOver = false"
    @drop.prevent="onRootDrop"
  >
    <div class="request-body-type-row">
      <div class="request-segment" role="tablist" aria-label="Body type">
        <button
          v-for="item in bodyTypes"
          :key="item.value"
          type="button"
          role="tab"
          class="request-segment-btn"
          :class="{ active: request.bodyType === item.value }"
          :aria-selected="request.bodyType === item.value"
          @click="onBodyTypeChange(item.value)"
        >
          {{ item.label }}
        </button>
      </div>
      <div v-if="request.bodyType === 'json'" class="body-json-actions">
        <el-button size="small" text :disabled="!bodyText.trim()" @click="formatBody(false)">格式化</el-button>
        <el-button size="small" text :disabled="!bodyText.trim()" @click="formatBody(true)">压缩</el-button>
      </div>
      <el-button
        v-if="request.bodyType === 'form'"
        size="small"
        link
        type="primary"
        class="body-bulk-edit-btn"
        @click="$emit('bulk-edit-form')"
      >
        Bulk Edit
      </el-button>
    </div>

    <template v-if="request.bodyType === 'form'">
      <div class="tab-pane-inner tab-pane-inner-scroll">
        <RequestKvTable
          :rows="formRows"
          :variables="variables"
          empty-text="还没有表单字段"
          :bulk-edit="false"
          @add="$emit('add-form-row')"
          @remove="(idx) => $emit('remove-form-row', idx)"
        />
      </div>
    </template>

    <div
      v-else-if="request.bodyType === 'binary'"
      class="request-body-binary-zone"
      :class="{ dragover: dragOver }"
      @dragover.prevent="dragOver = true"
      @dragleave.prevent="dragOver = false"
      @drop.stop.prevent="onDrop"
    >
      <template v-if="request.bodyBase64">
        <p class="binary-file-name">{{ request.bodyFileName || 'binary.dat' }}</p>
        <p class="binary-file-meta">{{ formatBytes(request.bodySize || 0) }}</p>
        <el-button size="small" @click="clearBinary">清除文件</el-button>
      </template>
      <template v-else>
        <p class="binary-drop-hint">拖拽文件到此处，或</p>
        <el-button size="small" type="primary" @click="pickFile">选择文件</el-button>
      </template>
      <input ref="fileInputRef" type="file" class="binary-file-input" @change="onFilePick" />
    </div>

    <RequestVarField
      v-else-if="request.bodyType !== 'none'"
      v-model="bodyText"
      multiline
      code
      :json="request.bodyType === 'json'"
      :variables="variables"
      input-class="request-body-editor request-body-editor-fill"
      placeholder="请求体内容，支持拖拽文件到 Binary 模式..."
      @update:model-value="onBodyText"
    />

    <p v-else class="request-body-empty">此请求不发送请求体</p>
    <div v-if="request.bodyType === 'json' && bodyText.trim()" class="body-json-status" :class="{ 'is-error': jsonStatus.error }" role="status">{{ jsonStatus.text }}</div>
  </div>
</template>

<script setup>
import { ref, computed, onUnmounted } from 'vue'
import { ReadBodyFile } from '../../desktop/api.js'
import { registerFileDropHandler } from '@/composables/useAppFileDrop'
import RequestKvTable from './RequestKvTable.vue'
import RequestVarField from './RequestVarField.vue'
import { readFileAsBase64 } from '@/utils/responseDisplay'
import { formatBytes } from '@/utils/swagger'
import { showNotification, reportOperationError } from '@/utils/notification'
import { formatJsonText } from '@/utils/jsonEditor'

const props = defineProps({
  request: { type: Object, required: true },
  formRows: { type: /** @type {import('vue').PropType<import('@/utils/requestModel').KVRow[]>} */ (Array), default: () => [] },
  variables: { type: /** @type {import('vue').PropType<import('@/utils/requestModel').Environment['variables']>} */ (Array), default: () => [] },
})

const emit = defineEmits(['bulk-edit-form', 'add-form-row', 'remove-form-row'])

const bodyTypes = [
  { value: 'none', label: 'None' },
  { value: 'json', label: 'JSON' },
  { value: 'form', label: 'Form' },
  { value: 'raw', label: 'Raw' },
  { value: 'binary', label: 'Binary' },
]

const dragOver = ref(false)
const fileInputRef = ref(null)

const bodyText = computed({
  get: () => props.request.body ?? '',
  set: (v) => {
    props.request.body = v
  },
})

const jsonStatus = computed(() => {
  if (bodyText.value.length > 200000) return { text: '大文本模式 · 点击格式化时校验' }
  try { JSON.parse(bodyText.value); return { text: 'JSON 有效' } }
  catch (error) {
    if (/\{\{[^}]+\}\}/.test(bodyText.value)) return { text: '包含环境变量 · 发送时替换变量' }
    return { text: `JSON 格式错误：${error.message}`, error: true }
  }
})
function formatBody(compact) {
  try { bodyText.value = formatJsonText(bodyText.value, compact) }
  catch (error) { reportOperationError('格式化 JSON', error, { fallback: '请先修正 JSON 格式或补全变量' }) }
}

function onBodyText(v) {
  props.request.body = v
}

function onBodyTypeChange(type) {
  props.request.bodyType = type
}

const dropRoot = ref(null)
const stopDrop = registerFileDropHandler((x, y, paths) => {
  if (!dropRoot.value?.contains(document.elementFromPoint(x,y))) return false
  void applyFile(null, paths[0])
  return true
})
onUnmounted(stopDrop)

async function applyFile(file, path = "") {
  if (!file && !path) return
  const request = props.request
  try {
    if (file?.size > 64 * 1024 * 1024) throw new Error('二进制文件超过 64 MiB 上限')
    const data = path ? await ReadBodyFile(path) : { name: file.name, size: file.size, base64: await readFileAsBase64(file) }
    request.bodyType = 'binary'
    request.bodyBase64 = data.base64
    request.bodyFileName = data.name
    request.bodySize = data.size
    showNotification({ message: '已加载文件 ' + data.name, type: 'success' })
  } catch (e) {
    reportOperationError('读取文件', e, { fallback: '读取文件失败' })
  }
}

function onDrop(e) {
  dragOver.value = false
  applyFile(e.dataTransfer?.files?.[0])
}

function onRootDrop(e) {
  dragOver.value = false
  applyFile(e.dataTransfer?.files?.[0])
}

function pickFile() {
  fileInputRef.value?.click()
}

function onFilePick(e) {
  applyFile(e.target.files?.[0])
  e.target.value = ''
}

function clearBinary() {
  props.request.bodyBase64 = ''
  props.request.bodyFileName = ''
  props.request.bodySize = 0
}
</script>

<style scoped>
.body-json-actions { display: flex; gap: 4px; margin-left: auto; }
.body-json-actions .el-button + .el-button { margin-left: 0; }
.body-json-status { flex-shrink: 0; color: var(--secondary-text); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.body-json-status.is-error { color: var(--status-error-fg); }
.request-body-binary-zone {
  flex: 1;
  min-height: 160px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  border: 2px dashed var(--border-color);
  border-radius: 8px;
  background: var(--input-bg);
  transition: border-color 0.15s, background 0.15s;
}

.request-body-binary-zone.dragover {
  border-color: var(--primary-color);
  background: var(--primary-muted-bg);
}

.binary-drop-hint {
  margin: 0;
  font-size: 13px;
  color: var(--secondary-text);
}

.binary-file-name {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  color: var(--editor-text-color);
}

.binary-file-meta {
  margin: 0;
  font-size: 12px;
  color: var(--secondary-text);
}

.binary-file-input {
  display: none;
}

.tab-pane-body-fill.body-dragover {
  outline: 2px dashed var(--primary-color);
  outline-offset: -2px;
  background: color-mix(in srgb, var(--primary-color) 6%, transparent);
}
</style>
