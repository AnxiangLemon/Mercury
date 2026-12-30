<template>
  <el-dialog
    append-to-body
    v-model="visible"
    :title="kind === 'collection' ? '导入工作区备份' : '导入项目备份'"
    width="480px"
    class="workbench-dialog request-backup-import-confirm"
    :close-on-click-modal="false"
    destroy-on-close
    @close="onCancel"
  >
    <p class="backup-import-lead">
      <template v-if="kind === 'collection'">
        当前工作区有 <strong>{{ existingCount }}</strong> 个项目，备份含
        <strong>{{ importCount }}</strong> 个项目。
      </template>
      <template v-else>
        当前项目已有 <strong>{{ existingCount }}</strong> 个接口，备份含
        <strong>{{ importCount }}</strong> 个接口。
      </template>
    </p>
    <ul class="backup-import-options">
      <template v-if="kind === 'collection'">
        <li>
          <strong>合并到工作区</strong>：保留现有项目，将备份中的项目追加进来（同名项目会自动重命名）。
        </li>
        <li>
          <strong>替换工作区</strong>：删除当前全部项目，使用备份内容。
        </li>
      </template>
      <template v-else>
        <li>
          <strong>合并到当前项目</strong> 会按目录名和环境名合并，保留已有地址和同名变量的值。
        </li>
        <li>
          <strong>替换当前项目</strong>：用备份覆盖当前项目的接口、环境与标签页状态。
        </li>
        <li v-if="showNewProject">
          <strong>作为新项目导入</strong>：保留当前项目，将备份导入为独立新项目。
        </li>
      </template>
    </ul>
    <template #footer>
      <div class="backup-import-footer">
        <div class="backup-import-actions">
          <el-button type="primary" class="backup-import-action-btn" @click="onMerge">
            {{ kind === 'collection' ? '合并到工作区' : '合并到当前项目' }}
          </el-button>
          <el-button type="danger" plain class="backup-import-action-btn" @click="onReplace">
            {{ kind === 'collection' ? '替换工作区' : '替换并导入' }}
          </el-button>
          <el-button
            v-if="showNewProject && kind === 'project'"
            class="backup-import-action-btn"
            @click="onNewProject"
          >
            作为新项目导入
          </el-button>
        </div>
        <el-button class="backup-import-cancel" @click="onCancel">取消</el-button>
      </div>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({
  modelValue: Boolean,
  kind: { type: String, default: 'project' },
  existingCount: { type: Number, default: 0 },
  importCount: { type: Number, default: 0 },
  showNewProject: { type: Boolean, default: true },
})

const emit = defineEmits(['update:modelValue', 'merge', 'replace', 'new-project', 'cancel'])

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

function onNewProject() {
  visible.value = false
  emit('new-project')
}

function onCancel() {
  visible.value = false
  emit('cancel')
}
</script>

<style>
.request-backup-import-confirm.el-dialog {
  background: var(--bg-color);
  border: 1px solid var(--border-color);
}

.request-backup-import-confirm .el-dialog__header {
  border-bottom: 1px solid var(--border-color);
  margin-right: 0;
  padding: 16px 20px 12px;
}

.request-backup-import-confirm .el-dialog__body {
  padding: 16px 20px 8px;
}

.request-backup-import-confirm .el-dialog__footer {
  padding: 12px 20px 16px;
}

.backup-import-footer {
  width: 100%;
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 12px;
}

.backup-import-actions {
  display: flex;
  flex-direction: column;
  gap: 8px;
  width: 100%;
}

.backup-import-action-btn {
  width: 100%;
  margin: 0 !important;
}

.backup-import-cancel {
  align-self: center;
  margin: 0 !important;
}

.backup-import-lead {
  margin: 0 0 12px;
  font-size: 14px;
  line-height: 1.6;
  color: var(--editor-text-color);
}

.backup-import-lead strong {
  color: var(--primary-color);
  font-weight: 600;
}

.backup-import-options {
  margin: 0;
  padding-left: 18px;
  font-size: 13px;
  line-height: 1.65;
  color: var(--secondary-text);
}

.backup-import-options li {
  margin-bottom: 8px;
}

.backup-import-options li:last-child {
  margin-bottom: 0;
}

.backup-import-options strong {
  color: var(--editor-text-color);
  font-weight: 600;
}
</style>
