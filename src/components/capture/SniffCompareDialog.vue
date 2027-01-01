<template>
  <CompareRequests :model-value="true" :rows="comparison.rows" capture
    @update:model-value="emit('close')" @swap="emit('swap')">
    <template #default="{ reverse }">
      <section v-for="section in comparison.sections" :key="section.label" class="capture-diff">
        <strong>{{ section.label }}正文</strong>
        <span>{{ section.body }}</span>
        <strong>{{ section.label }}头<small v-if="section.headers.changes.length">值已隐藏</small></strong>
        <div class="header-changes">
          <span v-if="!section.headers.changes.length">无变化</span>
          <span v-for="(change, index) in section.headers.changes" :key="index" class="header-change">
            {{ label(change.kind, reverse) }} <code>{{ change.name }}</code>
          </span>
          <span v-if="section.headers.omitted">另有 {{ section.headers.omitted }} 项变化</span>
        </div>
      </section>
      <p>地址已去除用户信息、查询参数和片段。正文只比较已有预览，不加载完整大文件。</p>
    </template>
  </CompareRequests>
</template>

<script setup>
import CompareRequests from '../diagnostics/CompareRequests.vue'

defineProps({
  comparison: { type: /** @type {import('vue').PropType<ReturnType<typeof import('@/utils/sniffTraffic').compareSniffDetails>>} */ (Object), required: true },
})
const emit = defineEmits(['close', 'swap'])

function label(kind, reverse) {
  if (kind === 'changed') return '修改'
  return (kind === 'added') !== reverse ? '新增' : '移除'
}
</script>

<style scoped>
.capture-diff { display: grid; grid-template-columns: 4.5em 1fr; align-items: baseline; gap: 8px 12px; }
.header-changes { display: flex; flex-wrap: wrap; gap: 5px; min-width: 0; }
.header-change { padding: 2px 6px; border-radius: 4px; background: var(--tree-hover); overflow-wrap: anywhere; }
small { display: block; color: var(--secondary-text); font-weight: normal; }
code { font-family: var(--font-mono); }
p { color: var(--secondary-text); font-size: 12px; line-height: 1.6; margin: 0; }
</style>
