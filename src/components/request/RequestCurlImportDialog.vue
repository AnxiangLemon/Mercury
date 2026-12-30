<template>
  <el-dialog
    append-to-body
    v-model="visible"
    title="导入 cURL"
    width="640px"
    class="workbench-dialog request-curl-import-dialog"
    destroy-on-close
  >
    <p class="curl-import-hint">粘贴从浏览器或终端复制的 cURL 命令</p>
    <textarea
      v-model="text"
      class="curl-import-textarea"
      placeholder="curl 'https://api.example.com/users' -H 'Authorization: Bearer ...'"
      rows="12"
    />
    <template #footer>
      <el-button @click="visible = false">取消</el-button>
      <el-button type="primary" :disabled="!text.trim()" @click="onImport">导入</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { ref, computed } from 'vue'

const props = defineProps({
  modelValue: Boolean,
})

const emit = defineEmits(['update:modelValue', 'import'])

const text = ref('')

const visible = computed({
  get: () => props.modelValue,
  set: (v) => {
    if (!v) text.value = ''
    emit('update:modelValue', v)
  },
})

function onImport() {
  emit('import', text.value)
  visible.value = false
}
</script>

<style>
.request-curl-import-dialog.el-dialog {
  background: var(--bg-color);
  border: 1px solid var(--border-color);
}

.request-curl-import-dialog .el-dialog__header {
  border-bottom: 1px solid var(--border-color);
  margin-right: 0;
}

.curl-import-hint {
  margin: 0 0 10px;
  font-size: 13px;
  color: var(--secondary-text);
}

.curl-import-textarea {
  width: 100%;
  box-sizing: border-box;
  padding: 10px 12px;
  border: 1px solid var(--border-color);
  border-radius: 6px;
  background: var(--input-bg);
  color: var(--editor-text-color);
  font-family: var(--font-mono);
  font-size: 13px;
  line-height: 1.5;
  resize: vertical;
}
</style>
