<template>
  <el-dialog
    append-to-body
    destroy-on-close
    :modelValue="modelValue"
    :title="title"
    width="min(520px, calc(100vw - 32px))"
    class="workbench-dialog toolbox-edit-dialog"
    @closed="showErrors = false"
    @close="emit('update:modelValue', false)"
  >
    <el-form :model="form" label-width="88px">
      <el-form-item label="分组" :error="showErrors ? errors.groupName : ''">
        <el-select ref="groupInput" v-model="form.groupName" filterable allow-create default-first-option placeholder="选择分组，或输入新分组名后按回车">
          <el-option
            v-for="category in categories"
            :key="category.groupName"
            :label="category.groupName"
            :value="category.groupName"
          />
        </el-select>
      </el-form-item>
      <el-form-item label="名称" :error="showErrors ? errors.label : ''">
        <el-input ref="labelInput" v-model="form.label" :aria-invalid="showErrors && !!errors.label" @keydown.enter="onEnter" />
      </el-form-item>
      <el-form-item label="路径 / 网址" :error="showErrors ? errors.path : ''">
        <el-input ref="pathInput" v-model="form.path" :aria-invalid="showErrors && !!errors.path" @keydown.enter="onEnter" />
      </el-form-item>
      <el-form-item label="是否为链接">
        <el-switch v-model="form.isLink" />
      </el-form-item>
    </el-form>
    <template #footer>
      <el-button @click="emit('update:modelValue', false)">取消</el-button>
      <el-button type="primary" :loading="saving" @click="emitSave">保存</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { ref } from 'vue'

const props = defineProps({
  modelValue: Boolean,
  form: Object,
  errors: { type: Object, required: true },
  categories: /** @type {import('vue').PropType<{groupName: string}[]>} */ (Array),
  title: { type: String, default: '编辑工具' },
  saving: Boolean
});

const emit = defineEmits(['update:modelValue', 'save']);
const showErrors = ref(false)
const groupInput = ref(null)
const labelInput = ref(null)
const pathInput = ref(null)

const emitSave = () => {
  if (props.saving) return
  const { groupName, label, path } = props.errors
  showErrors.value = !!(groupName || label || path)
  if (groupName) return groupInput.value?.focus()
  if (label) return labelInput.value?.focus()
  if (path) return pathInput.value?.focus()
  emit('save', props.form)
}

function onEnter(event) {
  if (event.isComposing || event.keyCode === 229) return
  event.preventDefault()
  if (!event.repeat) emitSave()
}
</script>

<style>
.toolbox-edit-dialog.el-dialog {
  background-color: var(--bg-color);
  border: 1px solid var(--border-color);
}

.toolbox-edit-dialog .el-dialog__header {
  border-bottom: 1px solid var(--border-color);
  margin-right: 0;
  padding-bottom: 12px;
}

.toolbox-edit-dialog .el-dialog__title {
  color: var(--editor-text-color);
}

.toolbox-edit-dialog .el-dialog__headerbtn .el-dialog__close {
  color: var(--secondary-text);
}

.toolbox-edit-dialog .el-dialog__headerbtn:hover .el-dialog__close {
  color: var(--editor-text-color);
}

.toolbox-edit-dialog .el-dialog__body {
  color: var(--editor-text-color);
}

.toolbox-edit-dialog .el-form-item__label {
  color: var(--secondary-text);
}

.toolbox-edit-dialog .el-input__wrapper,
.toolbox-edit-dialog .el-select__wrapper {
  background-color: var(--input-bg);
  box-shadow: 0 0 0 1px var(--border-color) inset;
}

.toolbox-edit-dialog .el-input__wrapper:hover,
.toolbox-edit-dialog .el-select__wrapper:hover,
.toolbox-edit-dialog .el-input__wrapper.is-focus,
.toolbox-edit-dialog .el-select__wrapper.is-focused {
  box-shadow: 0 0 0 1px var(--primary-muted-border) inset;
}

.toolbox-edit-dialog .el-form-item {
  --el-color-danger: var(--danger-text);
  --el-form-item-margin-bottom: 24px;
}

.toolbox-edit-dialog .el-form-item.is-error {
  --focus-ring: var(--danger-muted-border);
}

.toolbox-edit-dialog .el-form-item__error {
  padding-top: 6px;
}

.toolbox-edit-dialog .el-dialog__footer {
  border-top: 1px solid var(--border-color);
}

</style>
