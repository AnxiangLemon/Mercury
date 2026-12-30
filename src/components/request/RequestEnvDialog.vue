<template>
  <el-dialog
    append-to-body
    v-model="visible"
    title="环境管理"
    width="640px"
    class="workbench-dialog request-env-dialog"
    destroy-on-close
  >
    <div class="env-layout">
      <aside class="env-sidebar">
        <div class="env-sidebar-section">环境列表</div>
        <div
          v-for="env in project?.environments"
          :key="env.id"
          class="env-item"
          :class="{ active: env.id === project?.activeEnvId }"
          @click="selectEnv(env.id)"
        >
          <span class="env-badge">{{ env.name.slice(0, 1) }}</span>
          <span class="env-item-name">{{ env.name }}</span>
          <el-button
            v-if="project.environments.length > 1"
            link
            type="danger"
            size="small"
            :icon="Delete"
            @click.stop="removeEnvironment(env.id)"
          />
        </div>
        <el-button size="small" class="env-add-btn" @click="onAddEnv">+ 新建环境</el-button>
      </aside>
      <main v-if="editingEnv" class="env-main">
        <el-form label-width="88px" size="small">
          <el-form-item label="环境名称">
            <el-input v-model="editingEnv.name" />
          </el-form-item>
          <el-form-item label="前置 URL">
            <el-input v-model="editingEnv.baseUrl" placeholder="https://api.example.com" />
          </el-form-item>
        </el-form>
        <div class="env-vars-head">
          <span>环境变量</span>
          <el-button size="small" link type="primary" @click="addVar">+ 添加变量</el-button>
        </div>
        <table class="request-kv-table">
          <thead>
            <tr>
              <th>变量名</th>
              <th>值</th>
              <th class="col-actions" />
            </tr>
          </thead>
          <tbody>
            <tr v-for="(v, idx) in editingEnv.variables" :key="idx">
              <td>
                <el-input v-model="v.key" size="small" placeholder="token" />
              </td>
              <td>
                <el-input v-model="v.value" size="small" placeholder="值，请求中用 {{token}}" />
              </td>
              <td class="col-actions">
                <el-button link type="danger" size="small" :icon="Delete" @click="removeVar(idx)" />
              </td>
            </tr>
          </tbody>
        </table>
        <p class="env-var-hint">在 URL、Header、Body 中使用 <code v-pre>{{变量名}}</code> 引用</p>
      </main>
    </div>
    <template #footer>
      <el-button type="primary" @click="visible = false">完成</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed } from 'vue'
import { Delete } from '@element-plus/icons-vue'
import '../request/request.css'

const props = defineProps({
  modelValue: Boolean,
  project: { type: Object, default: null },
})

const emit = defineEmits([
  'update:modelValue',
  'select-env',
  'add-env',
  'remove-env',
])

const visible = computed({
  get: () => props.modelValue,
  set: (v) => emit('update:modelValue', v),
})

const editingEnv = computed(() => {
  if (!props.project) return null
  return (
    props.project.environments.find((e) => e.id === props.project.activeEnvId) ||
    props.project.environments[0]
  )
})

function selectEnv(id) {
  emit('select-env', id)
}

function onAddEnv() {
  emit('add-env')
}

function removeEnvironment(id) {
  emit('remove-env', id)
}

function addVar() {
  if (!editingEnv.value) return
  if (!editingEnv.value.variables) editingEnv.value.variables = []
  editingEnv.value.variables.push({ key: '', value: '' })
}

function removeVar(idx) {
  editingEnv.value?.variables?.splice(idx, 1)
}
</script>

<style>
.request-env-dialog.el-dialog {
  background: var(--bg-color);
  border: 1px solid var(--border-color);
}

.request-env-dialog .el-dialog__header {
  border-bottom: 1px solid var(--border-color);
  margin-right: 0;
  padding: 18px 20px 14px;
}

.request-env-dialog .el-dialog__title {
  font-size: 16px;
  font-weight: 600;
  line-height: 1.4;
}

.request-env-dialog .el-dialog__headerbtn {
  top: 16px;
  right: 16px;
}

.request-env-dialog .el-dialog__body {
  padding: 16px 20px 8px;
}

.request-env-dialog .el-dialog__footer {
  padding: 12px 20px 18px;
}

.env-layout {
  display: flex;
  gap: 16px;
  min-height: 280px;
}

.env-sidebar {
  width: 180px;
  flex-shrink: 0;
  border-right: 1px solid var(--border-color);
  padding-right: 12px;
}

.env-sidebar-section {
  font-size: 11px;
  color: var(--secondary-text);
  margin-bottom: 8px;
  text-transform: uppercase;
}

.env-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 6px;
  cursor: pointer;
  margin-bottom: 4px;
}

.env-item:hover {
  background: var(--tree-hover);
}

.env-item.active {
  background: var(--primary-muted-bg);
}

.env-badge {
  width: 22px;
  height: 22px;
  border-radius: 4px;
  background: var(--primary-muted-bg-strong);
  color: var(--primary-color);
  font-size: 11px;
  font-weight: 700;
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.env-item-name {
  flex: 1;
  font-size: 13px;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}

.env-add-btn {
  margin-top: 8px;
  width: 100%;
}

.env-main {
  flex: 1;
  min-width: 0;
}

.env-vars-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin: 12px 0 8px;
  font-size: 13px;
  color: var(--editor-text-color);
}

.env-var-hint {
  margin-top: 8px;
  font-size: 11px;
  color: var(--secondary-text);
}

.env-var-hint code {
  font-size: 11px;
  color: var(--primary-color);
}
</style>
