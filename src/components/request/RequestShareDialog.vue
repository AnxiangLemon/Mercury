<template>
  <el-dialog
    v-model="open"
    append-to-body
    title="脱敏分享"
    width="740px"
    class="workbench-dialog"
    :close-on-click-modal="false"
    @closed="emit('closed')"
  >
    <div class="share-toolbar">
      <el-radio-group v-model="format" size="small" aria-label="分享格式" :disabled="busy">
        <el-radio-button value="curl">cURL</el-radio-button>
        <el-radio-button value="json">请求文件 · JSON</el-radio-button>
      </el-radio-group>
      <span v-if="preview.text" class="share-size">完整预览 · {{ formatBytes(preview.bytes) }}</span>
    </div>
    <p class="share-hint">已隐藏 Cookie、认证信息和常见敏感字段。环境变量保留为模板，二进制和无法识别的正文会被省略。</p>
    <label class="share-fields">
      <span>额外脱敏字段</span>
      <el-input
        v-model="fields"
        clearable
        maxlength="512"
        :disabled="busy"
        aria-label="额外脱敏字段"
        placeholder="填写字段名，用逗号分隔，例如 X-Employee, email"
      />
    </label>
    <div v-if="preview.error" class="share-error" role="alert">{{ preview.error }}</div>
    <textarea
      v-else
      :value="preview.text"
      class="share-preview themed-textarea"
      readonly
      aria-label="脱敏内容预览"
      spellcheck="false"
    />
    <p class="share-review">
      <el-icon aria-hidden="true"><InfoFilled /></el-icon>
      分享前请检查域名、路径和业务数据。复制与导出只包含上方预览内容。
    </p>
    <template #footer>
      <el-button :disabled="busy" @click="open = false">关闭</el-button>
      <el-button :icon="Download" :disabled="busy || !preview.text" @click="savePreview">导出脱敏文件</el-button>
      <el-button type="primary" :icon="CopyDocument" :disabled="busy || !preview.text" @click="copyPreview">复制脱敏内容</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, ref } from 'vue'
import { CopyDocument, Download, InfoFilled } from '@element-plus/icons-vue'
import * as Native from '../../desktop/api.js'
import { copyText } from '@/utils/cryptUtils'
import { toastError, toastSuccess } from '@/utils/notification'
import { requestSharePreview } from '@/utils/requestShare'
import { formatBytes } from '@/utils/swagger'

const props = defineProps({
  request: { type: Object, required: true },
  initialFormat: { type: String, required: true },
})
const fields = defineModel('fields', { type: String, required: true })
const emit = defineEmits(['closed'])
const open = ref(true)
const format = ref(props.initialFormat)
const busy = ref(false)
const preview = computed(() => requestSharePreview(props.request, format.value, fields.value))

async function copyPreview() {
  const { text } = preview.value
  if (busy.value || !text) return
  busy.value = true
  try {
    if (!await copyText(text)) throw new Error()
    toastSuccess('已复制脱敏内容')
  } catch {
    toastError('复制失败，请在预览中手动复制')
  } finally {
    busy.value = false
  }
}

async function savePreview() {
  const { text, filename } = preview.value
  if (busy.value || !text) return
  busy.value = true
  try {
    const path = await Native.SelectExportFile(filename)
    if (!path) return
    await Native.WriteExportFile(path, text)
    toastSuccess('已导出脱敏文件')
  } catch {
    toastError('导出失败，请检查保存路径和写入权限')
  } finally {
    busy.value = false
  }
}
</script>

<style scoped>
.share-toolbar, .share-fields, .share-review { display: flex; align-items: center; gap: 10px; }
.share-toolbar { justify-content: space-between; flex-wrap: wrap; }
.share-size, .share-hint, .share-review { color: var(--secondary-text); font-size: 12px; line-height: 1.6; }
.share-hint { margin: 10px 0 14px; }
.share-fields { margin-bottom: 12px; font-size: 13px; color: var(--text-color); }
.share-fields > span { flex: none; }
.share-preview, .share-error {
  display: block;
  width: 100%;
  box-sizing: border-box;
  height: clamp(160px, 39vh, 440px);
  padding: 12px;
  border: 1px solid var(--border-color);
  border-radius: var(--ui-radius);
  background: var(--input-bg);
  color: var(--editor-text-color);
  font: 12px/1.6 var(--font-mono);
  resize: none;
}
.share-error { display: grid; place-items: center; color: var(--danger-text); font-family: inherit; }
.share-preview:focus-visible { outline: 2px solid var(--focus-ring); }
.share-review { margin: 10px 0 0; gap: 6px; }
.share-review .el-icon { flex-shrink: 0; color: var(--primary-color); font-size: 14px; }
@media (max-width: 500px) {
  .share-fields { flex-direction: column; align-items: stretch; gap: 6px; }
}
</style>
