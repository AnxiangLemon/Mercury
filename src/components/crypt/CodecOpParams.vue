<template>
  <div v-if="rows.length" class="op-params">
    <label v-for="{ param, kind } in rows" :key="param.key" class="op-param" :class="{ wide: param.type === 'multiline' }">
      <span>{{ param.label }}{{ param.required ? ' *' : '' }}</span>
      <el-select v-if="param.type === 'select'" :model-value="valueOf(param)" size="small" :disabled="disabled" :aria-label="param.label" :empty-values="[null, undefined]" @change="set(param.key, $event)">
        <el-option v-for="option in param.options" :key="option" :label="option || '默认'" :value="option" />
      </el-select>
      <el-input
        v-else
        :model-value="valueOf(param)"
        :type="param.type === 'multiline' ? 'textarea' : 'text'"
        :rows="3"
        size="small"
        :placeholder="param.hint"
        :disabled="disabled"
        spellcheck="false"
        class="op-param-text"
        @update:model-value="set(param.key, $event)"
      />
      <el-select v-if="kind" :model-value="valueOf(kind)" size="small" :disabled="disabled" class="op-param-kind" :aria-label="kind.label" @change="set(kind.key, $event)">
        <el-option v-for="option in kind.options" :key="option" :label="option" :value="option" />
      </el-select>
    </label>
  </div>
</template>

<script setup>
import { computed } from 'vue'

/** @typedef {import('../../desktop/types').OpParam} OpParam */
const props = defineProps({
  params: { type: /** @type {import('vue').PropType<OpParam[]>} */ (Array), default: () => [] },
  modelValue: { type: Object, default: () => ({}) },
  disabled: Boolean,
})
const emit = defineEmits(['update:modelValue'])

// 「密钥」与「密钥编码」合成一行
const rows = computed(() => {
  const kinds = new Map(props.params.filter((param) => props.params.some((item) => `${item.key}Kind` === param.key)).map((param) => [param.key, param]))
  return props.params.filter((param) => !kinds.has(param.key)).map((param) => ({ param, kind: kinds.get(`${param.key}Kind`) }))
})
const valueOf = (param) => props.modelValue?.[param.key] ?? param.default ?? ''
const set = (key, value) => emit('update:modelValue', { ...props.modelValue, [key]: value })
</script>

<style scoped>
.op-params { display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 8px 14px; }
.op-param { display: flex; align-items: center; gap: 8px; min-width: 0; font-size: 12px; }
.op-param.wide { grid-column: 1 / -1; align-items: flex-start; }
.op-param > span:first-child { width: 72px; flex-shrink: 0; color: var(--secondary-text); }
.op-param > .el-select, .op-param-text { flex: 1; min-width: 0; }
.op-param > .op-param-kind { flex: 0 0 84px; }
.op-param-text :deep(input), .op-param-text :deep(textarea) { font-family: var(--font-mono); }
</style>
