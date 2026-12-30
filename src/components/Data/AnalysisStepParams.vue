<template>
  <div class="step-params">
    <label v-if="step.op === 'extension'" class="step-param">
      <span>操作</span>
      <el-select :model-value="currentAction?.key || ''" class="analysis-select" size="small" aria-label="本地扩展操作" placeholder="选择操作" :disabled="disabled" popper-class="analysis-select-popper" :show-arrow="false" @change="pickAction">
        <el-option v-for="action in actions" :key="action.key" :value="action.key" :label="action.label" />
      </el-select>
    </label>
    <label v-else-if="step.op.startsWith('protobuf')" class="step-param">
      <span>消息类型</span>
      <el-select :model-value="step.params?.message || ''" class="analysis-select" size="small" aria-label="Protobuf 消息类型" filterable clearable :placeholder="step.op === 'protobuf' ? '无 schema' : '选择消息'" :disabled="disabled" popper-class="analysis-select-popper" :show-arrow="false" @change="step.params = { message: $event || '' }">
        <el-option v-for="name in protoSchemas.messages" :key="name" :value="name" :label="name" />
      </el-select>
      <el-button size="small" text :disabled="disabled" @click="protoSchemaDialogOpen = true">Schema</el-button>
    </label>
    <CodecOpParams v-if="params.length" :model-value="step.params || {}" :params="params" :disabled="disabled" @update:model-value="step.params = $event" />
  </div>
</template>

<script setup>
import { computed, ref } from 'vue'
import CodecOpParams from '../crypt/CodecOpParams.vue'
import { localExtensions } from '@/services/localExtensions'
import { protoSchemaDialogOpen, protoSchemas } from '@/composables/useProtoSchemas'
import { extensionActions, extensionParams } from '@/utils/analysisScheme'

const props = defineProps({ spec: { type: Object, default: null }, disabled: Boolean })
const step = defineModel({ type: Object, required: true })

const actions = computed(() => extensionActions(localExtensions.value))
const selectedKey = ref('')
const currentAction = computed(() => {
  const { extension, action, ...options } = step.value.params || {}
  const candidates = actions.value.filter((item) => item.extension === extension && item.action === action)
  // 调整下拉值时保持用户选择的工具，重新加载方案时再匹配固定预设。
  return candidates.find(item => item.key === selectedKey.value) || candidates.find((item) => Object.entries(item.options).every(([key, value]) => options[key] === value)) || candidates[0]
})
const params = computed(() => (step.value.op === 'extension' ? currentAction.value?.params || [] : props.spec?.params || []))

function pickAction(key) {
  const action = actions.value.find((item) => item.key === key)
  if (!action) return
  selectedKey.value = action.key
  step.value.params = extensionParams(action)
}
</script>

<style scoped>
.step-params { display: flex; flex-direction: column; gap: 8px; }
.step-params:empty { display: none; }
.step-param { display: flex; align-items: center; gap: 8px; font-size: 12px; }
.step-param > span:first-child { width: 72px; flex-shrink: 0; color: var(--secondary-text); }
.step-param > .el-select { flex: 1; min-width: 0; }
</style>
