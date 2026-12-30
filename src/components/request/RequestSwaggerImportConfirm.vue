<template>
  <el-dialog
    append-to-body
    v-model="visible"
    :title="`导入 ${sourceLabel}`"
    width="440px"
    class="workbench-dialog request-swagger-import-confirm"
    :close-on-click-modal="false"
    destroy-on-close
    @close="onCancel"
  >
    <p class="swagger-import-lead">
      当前项目已有 <strong>{{ existingCount }}</strong> 个接口，本次 {{ sourceLabel }} 含
      <strong>{{ importCount }}</strong> 个接口。
    </p>
    <ul class="swagger-import-options">
      <li>
        <strong>合并到现有目录</strong>：按文件夹名称合并，同名目录下的接口会追加在一起。
      </li>
      <li>
        <strong>替换并导入</strong>：删除当前项目下全部接口与目录，再导入 {{ sourceLabel }} 内容。
      </li>
    </ul>
    <template #footer>
      <el-button @click="onCancel">取消</el-button>
      <el-button type="danger" plain @click="onReplace">替换并导入</el-button>
      <el-button type="primary" @click="onMerge">合并到现有目录</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({
  modelValue: Boolean,
  existingCount: { type: Number, default: 0 },
  importCount: { type: Number, default: 0 },
  sourceLabel: { type: String, default: 'Swagger' },
})

const emit = defineEmits(['update:modelValue', 'merge', 'replace', 'cancel'])

const visible = computed({
  get: () => props.modelValue,
  set: (v) => emit('update:modelValue', v),
})

function onMerge() {
  visible.value = false
  emit('merge')
}

function onReplace() {
  visible.value = false
  emit('replace')
}

function onCancel() {
  visible.value = false
  emit('cancel')
}
</script>

<style>
.request-swagger-import-confirm.el-dialog {
  background: var(--bg-color);
  border: 1px solid var(--border-color);
}

.request-swagger-import-confirm .el-dialog__header {
  border-bottom: 1px solid var(--border-color);
  margin-right: 0;
  padding: 16px 20px 12px;
}

.request-swagger-import-confirm .el-dialog__body {
  padding: 16px 20px 8px;
}

.request-swagger-import-confirm .el-dialog__footer {
  padding: 12px 20px 16px;
}

.swagger-import-lead {
  margin: 0 0 12px;
  font-size: 14px;
  line-height: 1.6;
  color: var(--editor-text-color);
}

.swagger-import-lead strong {
  color: var(--primary-color);
  font-weight: 600;
}

.swagger-import-options {
  margin: 0;
  padding-left: 18px;
  font-size: 13px;
  line-height: 1.65;
  color: var(--secondary-text);
}

.swagger-import-options li {
  margin-bottom: 8px;
}

.swagger-import-options li:last-child {
  margin-bottom: 0;
}

.swagger-import-options strong {
  color: var(--editor-text-color);
  font-weight: 600;
}
</style>
