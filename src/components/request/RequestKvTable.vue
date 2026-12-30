<template>
  <div class="kv-editor">
    <table ref="tableRef" class="request-kv-table">
      <thead>
        <tr>
          <th class="col-check">
            <el-checkbox
              v-if="rows.length"
              :model-value="allEnabled"
              :indeterminate="someEnabled && !allEnabled"
              :aria-label="allEnabled ? '全部停用' : '全部启用'"
              @change="toggleAll"
            />
          </th>
          <th>Key</th>
          <th>Value</th>
          <th class="col-actions" />
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="(row, idx) in rows"
          :key="idx"
          :class="{ 'kv-row-disabled': row.enabled === false }"
        >
          <td class="col-check"><el-checkbox v-model="row.enabled" :aria-label="`启用第 ${idx + 1} 行`" /></td>
          <td><RequestVarField v-model="row.key" placeholder="Key" :variables="variables" /></td>
          <td><RequestVarField v-model="row.value" placeholder="Value" :variables="variables" /></td>
          <td class="col-actions">
            <el-button
              link
              type="danger"
              size="small"
              :icon="Delete"
              :aria-label="`删除第 ${idx + 1} 行`"
              @click="$emit('remove', idx)"
            />
          </td>
        </tr>
        <tr v-if="!rows.length" class="kv-empty-row">
          <td colspan="4">{{ emptyText }}</td>
        </tr>
      </tbody>
    </table>
    <div class="kv-editor-foot">
      <button type="button" class="kv-add-btn" @click="onAdd">+ Add</button>
      <button v-if="bulkEdit" type="button" class="kv-bulk-btn" @click="$emit('bulk-edit')">Bulk Edit</button>
    </div>
  </div>
</template>

<script setup>
import { computed, nextTick, ref } from 'vue'
import { Delete } from '@element-plus/icons-vue'
import RequestVarField from './RequestVarField.vue'

const props = defineProps({
  rows: { type: /** @type {import('vue').PropType<import('@/utils/requestModel').KVRow[]>} */ (Array), required: true },
  variables: { type: /** @type {import('vue').PropType<import('@/utils/requestModel').Environment['variables']>} */ (Array), default: () => [] },
  emptyText: { type: String, default: '暂无数据' },
  bulkEdit: { type: Boolean, default: true },
})

const emit = defineEmits(['add', 'remove', 'bulk-edit'])

const tableRef = ref(null)

const allEnabled = computed(() => props.rows.length > 0 && props.rows.every((r) => r.enabled !== false))
const someEnabled = computed(() => props.rows.some((r) => r.enabled !== false))

function toggleAll(on) {
  for (const row of props.rows) row.enabled = Boolean(on)
}

/** 新增后直接聚焦新行的 Key，省一次点击 */
async function onAdd() {
  emit('add')
  await nextTick()
  const inputs = tableRef.value?.querySelectorAll('tbody tr:not(.kv-empty-row) .request-var-input')
  inputs?.[inputs.length - 2]?.focus()
}
</script>
