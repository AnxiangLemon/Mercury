<template>
  <el-dialog
    append-to-body
    v-model="visible"
    title="导入数据"
    width="520px"
    class="workbench-dialog request-import-dialog"
    destroy-on-close
  >
    <p class="import-section-title">导入 API 数据</p>
    <p class="import-section-hint">请选择对应的数据源格式</p>
    <div class="import-format-grid">
      <button
        v-for="item in formats"
        :key="item.key"
        type="button"
        class="import-format-card"
        :class="{ disabled: !item.enabled }"
        @click="onPick(item)"
      >
        <span class="import-format-icon" :class="`icon-${item.key}`">{{ item.icon }}</span>
        <span class="import-format-label">{{ item.label }}</span>
      </button>
    </div>
  </el-dialog>
</template>

<script setup>
import { computed } from 'vue'
import { showNotification } from '@/utils/notification'

const props = defineProps({
  modelValue: Boolean,
})

const emit = defineEmits(['update:modelValue', 'import-swagger', 'import-backup', 'import-postman', 'import-curl'])

const formats = [
  { key: 'swagger', label: 'OpenAPI/Swagger', icon: '◎', enabled: true },
  { key: 'mercury', label: 'Mercury 备份', icon: 'Hg', enabled: true },
  { key: 'postman', label: 'Postman', icon: 'P', enabled: true },
  { key: 'curl', label: 'cURL', icon: 'cURL', enabled: true },
]

const visible = computed({
  get: () => props.modelValue,
  set: (v) => emit('update:modelValue', v),
})

function onPick(item) {
  if (!item.enabled) {
    showNotification({ message: `${item.label} 导入即将支持`, type: 'info' })
    return
  }
  visible.value = false
  if (item.key === 'swagger') {
    emit('import-swagger')
  } else if (item.key === 'mercury') {
    emit('import-backup')
  } else if (item.key === 'postman') {
    emit('import-postman')
  } else if (item.key === 'curl') {
    emit('import-curl')
  }
}
</script>

<style>
.request-import-dialog.el-dialog {
  background: var(--bg-color);
  border: 1px solid var(--border-color);
}

.request-import-dialog .el-dialog__header {
  border-bottom: 1px solid var(--border-color);
  margin-right: 0;
  padding-bottom: 12px;
}

.request-import-dialog .el-dialog__title {
  color: var(--editor-text-color);
  font-size: 16px;
  font-weight: 600;
}

.request-import-dialog .el-dialog__body {
  padding-top: 8px;
}

.import-section-title {
  margin: 0 0 6px;
  font-size: 14px;
  font-weight: 600;
  color: var(--editor-text-color);
}

.import-section-hint {
  margin: 0 0 16px;
  font-size: 12px;
  color: var(--secondary-text);
}

.import-format-grid {
  display: flex;
  gap: 12px;
  flex-wrap: wrap;
}

.import-format-card {
  flex: 1;
  min-width: 120px;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  padding: 16px 12px;
  border: 1px solid var(--border-color);
  border-radius: 8px;
  background: var(--input-bg);
  cursor: pointer;
  transition: border-color 0.15s, background 0.15s;
}

.import-format-card:hover:not(.disabled) {
  border-color: var(--primary-color);
  background: var(--primary-muted-bg);
}

.import-format-card.disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.import-format-icon {
  width: 40px;
  height: 40px;
  border-radius: 50%;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 14px;
  font-weight: 700;
  color: #fff;
}

.icon-swagger {
  background: #49cc90;
  font-size: 18px;
}

.icon-postman {
  background: #ff6c37;
  border-radius: 8px;
}

.icon-mercury {
  background: #6366f1;
  border-radius: 8px;
  font-size: 12px;
}

.icon-curl {
  background: #268bd2;
  border-radius: 8px;
  font-size: 11px;
}

.import-format-label {
  font-size: 13px;
  color: var(--text-color);
}
</style>
