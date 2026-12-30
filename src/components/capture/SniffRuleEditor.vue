<template>
  <div class="rule-editor">
    <div class="rule-line">
      <el-select v-model="rule.action" size="small" class="rule-action" aria-label="动作">
        <el-option v-for="item in RULE_ACTIONS" :key="item.value" :label="item.label" :value="item.value" />
      </el-select>
      <el-input v-model="rule.name" size="small" placeholder="名称（可选）" />
    </div>
    <div class="rule-line">
      <el-select v-model="rule.method" size="small" :empty-values="[null, undefined]" class="rule-action" aria-label="方法">
        <el-option label="全部方法" value="" />
        <el-option v-for="m in METHODS" :key="m" :label="m" :value="m" />
      </el-select>
      <el-input v-model="rule.match" size="small" :placeholder="rule.regex ? '匹配 URL 的正则' : 'URL 片段，或 https://host/path/*'" class="mono" aria-label="匹配 URL" />
      <el-checkbox v-model="rule.regex" size="small">正则</el-checkbox>
    </div>

    <template v-if="rule.action === 'rewrite'">
      <div v-for="(edit, index) in rule.edits" :key="index" class="rule-line">
        <el-select v-model="edit.target" size="small" class="edit-target" aria-label="修改对象" @change="fixOp(edit)">
          <el-option v-for="item in EDIT_TARGETS" :key="item.value" :label="item.label" :value="item.value" />
        </el-select>
        <el-select v-if="edit.target !== 'status'" v-model="edit.op" size="small" class="edit-op" aria-label="修改方式">
          <el-option v-for="op in editOps(edit)" :key="op.value" :label="op.label" :value="op.value" />
        </el-select>
        <el-input v-if="isHeader(edit)" v-model="edit.name" size="small" placeholder="Header 名" class="mono" />
        <template v-if="edit.op === 'replace'">
          <el-input v-model="edit.find" size="small" :placeholder="edit.regex ? '查找正则' : '查找'" class="mono" />
          <el-checkbox v-model="edit.regex" size="small">正则</el-checkbox>
        </template>
        <el-input v-if="edit.op !== 'remove'" v-model="edit.value" size="small" :placeholder="edit.target === 'status' ? '状态码' : edit.op === 'replace' ? '替换为' : '新值'" class="mono" />
        <el-button size="small" text :icon="Delete" aria-label="删除修改" @click="rule.edits.splice(index, 1)" />
      </div>
      <el-button size="small" text type="primary" class="rule-add" @click="addEdit">+ 添加修改</el-button>
    </template>

    <div v-else-if="rule.action === 'mapRemote'" class="rule-line">
      <span class="rule-label">转发到</span>
      <el-input v-model="rule.target" size="small" placeholder="http://127.0.0.1:3000/*" class="mono" />
    </div>

    <template v-else-if="rule.action === 'mapLocal'">
      <div class="rule-line">
        <span class="rule-label">文件</span>
        <el-input v-model="rule.file" size="small" placeholder="文件或目录；留空则返回下方内容" class="mono" clearable />
        <el-button size="small" @click="pick(false)">文件</el-button>
        <el-button size="small" @click="pick(true)">目录</el-button>
      </div>
      <el-input v-if="!rule.file" v-model="rule.body" type="textarea" :rows="4" placeholder="响应正文" class="mono" />
      <div class="rule-line">
        <span class="rule-label">状态码</span>
        <el-input-number v-model="rule.status" size="small" :min="200" :max="599" :controls="false" class="rule-status" />
        <el-input v-model="rule.contentType" size="small" placeholder="Content-Type，留空自动" class="mono" />
      </div>
    </template>

    <div v-else-if="rule.action === 'breakpoint'" class="rule-line">
      <el-checkbox v-model="rule.onRequest" size="small">请求发出前</el-checkbox>
      <el-checkbox v-model="rule.onResponse" size="small">响应返回前</el-checkbox>
      <span class="sniff-hint">5 分钟未处理自动放行</span>
    </div>
  </div>
</template>

<script setup>
import { Delete } from '@element-plus/icons-vue'
import * as GoApp from '@/desktop/api'
import { toastError } from '@/utils/notification'
import { RULE_ACTIONS, EDIT_TARGETS } from '@/utils/sniffRules'

const rule = defineModel({ type: Object, required: true })
const METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS']

const isHeader = (edit) => edit.target.endsWith('Header')
const editOps = (edit) => [
  { value: 'set', label: '设为' },
  { value: 'replace', label: '替换' },
  ...(isHeader(edit) ? [{ value: 'remove', label: '删除' }] : []),
]
function fixOp(edit) {
  if (edit.target === 'status' || !editOps(edit).some((op) => op.value === edit.op)) edit.op = 'set'
}
function addEdit() {
  rule.value.edits.push({ target: 'responseBody', op: 'replace', name: '', find: '', regex: false, value: '' })
}
async function pick(directory) {
  try {
    const path = await GoApp.SelectMapLocalPath(directory)
    if (path) rule.value.file = path
  } catch (e) {
    toastError(e?.message || String(e))
  }
}
</script>

<style scoped>
.rule-editor { display: flex; flex-direction: column; gap: 8px; padding: 10px 12px 12px; border-top: 1px solid var(--divider-color); }
.rule-line { display: flex; align-items: center; gap: 8px; min-width: 0; }
.rule-line > .el-input { flex: 1; min-width: 60px; }
.rule-line :deep(.el-checkbox) { margin-right: 0; }
.rule-line .el-button + .el-button { margin-left: 0; }
.rule-action { width: 120px; flex-shrink: 0; }
.rule-label { width: 48px; flex-shrink: 0; font-size: 12px; color: var(--secondary-text); }
.rule-status { width: 80px; flex-shrink: 0; }
.rule-add { align-self: flex-start; }
.edit-target { width: 100px; flex-shrink: 0; }
.edit-op { width: 76px; flex-shrink: 0; }
.mono :deep(input), .mono :deep(textarea) { font-family: var(--font-mono); }
@media (max-width: 640px) { .rule-line { flex-wrap: wrap; } }
</style>
