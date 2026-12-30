<template>
  <el-dialog
    append-to-body
    v-model="visible"
    :title="title"
    width="560px"
    class="workbench-dialog request-bulk-dialog"
    destroy-on-close
    @closed="emit('update:modelValue', false)"
  >
    <div class="bulk-toolbar">
      <el-radio-group v-model="mode" size="small">
        <el-radio-button value="equal">key=value</el-radio-button>
        <el-radio-button value="colon">key:value</el-radio-button>
      </el-radio-group>
      <span class="bulk-hint">
        Format: {{ mode === 'colon' ? 'Key:Value' : 'Key=Value' }} (one per line)
      </span>
    </div>
    <textarea
      v-model="text"
      class="bulk-textarea"
      rows="12"
      spellcheck="false"
      :placeholder="mode === 'colon' ? 'Content-Type:application/json\nAccept:*/*' : 'Content-Type=application/json\nAccept=*/*'"
    />
    <p class="bulk-footer-hint">Enable/disable rows in the table; this editor only changes keys and values</p>
    <template #footer>
      <el-button @click="visible = false">Cancel</el-button>
      <el-button type="primary" @click="confirm">Apply</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { ref, watch, computed } from 'vue'
import { kvRowsToBulkText, bulkTextToKvRows } from '@/utils/requestModel'

const props = defineProps({
  modelValue: Boolean,
  rows: { type: Array, default: () => [] },
  title: { type: String, default: '批量编辑' },
})

const emit = defineEmits(['update:modelValue', 'apply'])

const mode = ref('equal')
const text = ref('')

const visible = computed({
  get: () => props.modelValue,
  set: (v) => emit('update:modelValue', v),
})

watch(
  () => props.modelValue,
  (open) => {
    if (open) {
      text.value = kvRowsToBulkText(props.rows, mode.value)
    }
  },
)

watch(mode, () => {
  if (props.modelValue) {
    text.value = kvRowsToBulkText(props.rows, mode.value)
  }
})

function confirm() {
  emit('apply', bulkTextToKvRows(text.value, mode.value, props.rows))
  visible.value = false
}
</script>

<style>
.request-bulk-dialog.el-dialog {
  background: var(--bg-color);
  border: 1px solid var(--border-color);
}

.request-bulk-dialog .el-dialog__header {
  border-bottom: 1px solid var(--border-color);
  margin-right: 0;
  padding-bottom: 12px;
}

.request-bulk-dialog .el-dialog__title {
  color: var(--editor-text-color);
  font-size: 15px;
}

.request-bulk-dialog .el-dialog__body {
  padding-top: 12px;
}

.bulk-toolbar {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 10px;
}

.bulk-hint {
  font-size: 12px;
  color: var(--secondary-text);
}

.bulk-textarea {
  width: 100%;
  box-sizing: border-box;
  font-family: var(--font-mono);
  font-size: 12px;
  line-height: 1.5;
  padding: 10px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
  color: var(--editor-text-color);
  resize: vertical;
}

.bulk-footer-hint {
  margin: 8px 0 0;
  font-size: 11px;
  color: var(--secondary-text);
}
</style>
