<template>
  <el-dialog v-model="open" title="请求历史" width="820px" class="workbench-dialog" append-to-body @open="load">
    <div class="history-bar">
      <el-input v-model="filter" size="small" placeholder="筛选 URL、方法或状态码" clearable />
      <el-button size="small" :disabled="!entries.length" @click="clear">清空</el-button>
    </div>
    <div class="history-list">
      <button v-for="entry in visible" :key="entry.id" type="button" class="history-item" title="打开为新请求" @click="pick(entry)">
        <span class="history-time">{{ formatTime(entry.at) }}</span>
        <span class="history-method" :class="methodClass(entry.method)">{{ entry.method }}</span>
        <span class="history-status" :class="statusClass(entry.statusCode)" :title="entry.error">{{ entry.statusCode || '失败' }}</span>
        <span class="history-url" :title="entry.url">{{ entry.url }}</span>
        <span class="history-time">{{ entry.durationMs }} ms</span>
      </button>
      <p v-if="!visible.length" class="history-empty">{{ entries.length ? '没有匹配的记录' : '还没有请求记录' }}</p>
    </div>
  </el-dialog>
</template>

<script setup>
import { computed, ref } from 'vue'
import * as Native from '../../desktop/api.js'
import { confirmDelete } from '@/utils/confirm'
import { toastError, toastWarning } from '@/utils/notification'

defineProps({
  methodClass: { type: Function, required: true },
  statusClass: { type: Function, required: true },
})
const open = defineModel({ type: Boolean, default: false })
const emit = defineEmits(['select'])
const entries = ref([])
const filter = ref('')

const visible = computed(() => {
  const words = filter.value.toLowerCase().split(/\s+/).filter(Boolean)
  return entries.value.filter((entry) => {
    const text = `${entry.method} ${entry.statusCode || ''} ${entry.url}`.toLowerCase()
    return words.every((word) => text.includes(word))
  })
})

const formatTime = (at) => new Date(at).toLocaleString('zh-CN', { hour12: false, month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit' })

async function load() {
  try {
    entries.value = (await Native.ListRequestHistory()) || []
  } catch (e) {
    toastError(e?.message || String(e))
  }
}

async function clear() {
  try {
    await confirmDelete('确定清空全部请求历史？', '清空历史')
  } catch {
    return
  }
  try {
    await Native.ClearRequestHistory()
    entries.value = []
  } catch (e) {
    toastError(e?.message || String(e))
  }
}

async function pick(entry) {
  try {
    const detail = await Native.GetRequestHistory(entry.id)
    if (detail.redacted) toastWarning('历史已省略认证信息或敏感参数，请重新填写')
    if (detail.bodyOmitted) toastWarning('正文过大未存入历史，请重新填写')
    emit('select', detail.request)
    open.value = false
  } catch (e) {
    toastError(e?.message || String(e))
  }
}
</script>

<style scoped>
.history-bar { display: flex; gap: 8px; padding-bottom: 10px; }
.history-list { height: min(460px, 56vh); overflow: auto; border-top: 1px solid var(--divider-color); }
.history-item { width: 100%; display: flex; align-items: center; gap: 10px; height: 32px; padding: 0 6px; border: 0; border-bottom: 1px solid var(--divider-color); background: none; color: var(--text-color); font-size: 12px; text-align: left; cursor: pointer; content-visibility: auto; contain-intrinsic-size: auto 32px; }
.history-item:hover, .history-item:focus-visible { background: var(--tree-hover); }
.history-time { flex-shrink: 0; color: var(--secondary-text); font-variant-numeric: tabular-nums; }
.history-method { width: 56px; flex-shrink: 0; font-weight: 600; }
.history-status { width: 32px; flex-shrink: 0; background: none; }
.history-url { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--font-mono); }
.history-empty { margin: 0; padding: 48px 0; text-align: center; color: var(--secondary-text); }
</style>
