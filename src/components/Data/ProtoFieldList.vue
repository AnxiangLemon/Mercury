<template>
  <ul class="proto-fields">
    <li v-for="(field, index) in fields" :key="index">
      <div class="proto-field">
        <button v-if="field.type === 'message'" type="button" class="proto-toggle" :aria-expanded="isOpen(field)" aria-label="展开嵌套消息" @click="toggle(field)">{{ isOpen(field) ? '▾' : '▸' }}</button>
        <span v-else class="proto-toggle" />
        <input v-model.number="field.number" type="number" min="1" class="proto-number" aria-label="字段号" />
        <select :value="field.type" class="proto-type" aria-label="类型" @change="convert(index, $event)">
          <option v-for="type in FIELD_TYPES" :key="type" :value="type">{{ type }}</option>
        </select>
        <span v-if="field.type === 'message'" class="proto-value proto-count">{{ field.fields?.length || 0 }} 个字段</span>
        <textarea v-else-if="String(field.value || '').includes('\n')" v-model="field.value" rows="3" class="proto-value" aria-label="值" spellcheck="false" />
        <input v-else v-model="field.value" class="proto-value" aria-label="值" spellcheck="false" />
        <button type="button" class="proto-remove" aria-label="删除字段" title="删除字段" @click="fields.splice(index, 1)">×</button>
      </div>
      <ProtoFieldList v-if="field.type === 'message' && isOpen(field)" :fields="nested(field)" :depth="depth + 1" @converting="emit('converting', $event)" />
    </li>
    <li><button type="button" class="proto-add" @click="add">+ 字段</button></li>
  </ul>
</template>

<script setup>
import { ref, toRaw } from 'vue'
import * as Native from '../../desktop/api.js'
import { toastError } from '@/utils/notification'
import { convertEditorField } from '@/utils/protoEditor'

const emit = defineEmits(['converting'])

/** @typedef {import('../../desktop/types').Field} Field */
const props = defineProps({
  fields: { type: /** @type {import('vue').PropType<Field[]>} */ (Array), required: true },
  depth: { type: Number, default: 0 },
})
const FIELD_TYPES = ['varint', 'sint', 'fixed32', 'fixed64', 'float', 'double', 'string', 'bytes', 'message']

// 深层嵌套默认收起，避免大消息一次渲染过多输入框
const toggled = ref(new Map())
const isOpen = (field) => toggled.value.get(toRaw(field)) ?? props.depth < 2
const toggle = (field) => toggled.value.set(toRaw(field), !isOpen(field))

function nested(field) {
  if (!field.fields) field.fields = []
  return field.fields
}
function add() {
  const number = Math.max(0, ...props.fields.map((field) => field.number || 0)) + 1
  props.fields.push({ number, type: 'string', value: '', fields: undefined })
}
/** @param {number} index @param {Event} event */
async function convert(index, event) {
  if (!(event.target instanceof HTMLSelectElement)) return
  const field = props.fields[index]
  const select = event.target
  emit('converting', true)
  try {
    const changed = await convertEditorField(props.fields, index, select.value, Native.ConvertProtoField)
    if (!changed && props.fields[index] === field) select.value = field.type
  } catch (e) {
    toastError(e?.message || String(e))
    if (props.fields[index] === field) select.value = field.type
  } finally {
    emit('converting', false)
  }
}
</script>

<style scoped>
.proto-fields { margin: 0; padding: 0; list-style: none; font: 12px var(--font-mono); }
.proto-fields .proto-fields { margin-left: 18px; padding-left: 8px; border-left: 1px solid var(--divider-color); }
.proto-field { display: flex; align-items: center; gap: 6px; min-height: 30px; }
.proto-field input, .proto-field select, .proto-field textarea { box-sizing: border-box; min-height: 26px; padding: 2px 6px; border: 1px solid transparent; border-radius: 4px; background: transparent; color: var(--text-color); font: inherit; }
.proto-field select { background: var(--input-bg); }
.proto-field input:hover, .proto-field select:hover, .proto-field textarea:hover { border-color: var(--border-color); }
.proto-field input:focus, .proto-field select:focus, .proto-field textarea:focus { border-color: var(--primary-color); outline: none; }
.proto-number { width: 64px; }
.proto-type { width: 86px; }
.proto-value { flex: 1; min-width: 0; }
.proto-count { color: var(--secondary-text); }
.proto-toggle { width: 16px; flex-shrink: 0; padding: 0; border: 0; background: none; color: var(--secondary-text); cursor: pointer; }
.proto-remove, .proto-add { border: 0; background: none; color: var(--secondary-text); font: inherit; cursor: pointer; }
.proto-remove { width: 24px; height: 24px; font-size: 15px; }
.proto-remove:hover, .proto-add:hover { color: var(--text-color); }
.proto-add { margin-left: 22px; height: 26px; }
</style>
