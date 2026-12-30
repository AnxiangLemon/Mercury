<template>
  <el-dialog v-model="open" title="Cookie Jar" width="760px" class="workbench-dialog" append-to-body @open="load">
    <p class="cookie-hint">仅供勾选了「使用 Cookie Jar」的请求读写。</p>
    <div class="cookie-list">
      <section v-for="[domain, cookies] in groups" :key="domain">
        <header class="cookie-domain">
          <span>{{ domain }}</span>
          <el-button size="small" text @click="remove(domain, '', '')">删除域名</el-button>
        </header>
        <div v-for="cookie in cookies" :key="`${cookie.path}|${cookie.name}`" class="cookie-row">
          <span class="cookie-name" :title="cookie.name">{{ cookie.name }}</span>
          <span class="cookie-value" :title="cookie.value">{{ cookie.value }}</span>
          <span class="cookie-meta">{{ cookie.path }}{{ cookie.secure ? ' · Secure' : '' }} · {{ expiry(cookie) }}</span>
          <el-button size="small" text :icon="Delete" :aria-label="`删除 ${cookie.name}`" @click="remove(domain, cookie.path, cookie.name)" />
        </div>
      </section>
      <p v-if="!groups.length" class="cookie-empty">还没有 Cookie</p>
    </div>
    <template #footer>
      <el-button :disabled="!groups.length" @click="clear">全部清空</el-button>
      <el-button type="primary" @click="open = false">完成</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, ref } from 'vue'
import { Delete } from '@element-plus/icons-vue'
import * as Native from '../../desktop/api.js'
import { confirmDelete } from '@/utils/confirm'
import { toastError } from '@/utils/notification'

const open = defineModel({ type: Boolean, default: false })
const records = ref([])
const groups = computed(() => {
  const map = new Map()
  for (const record of records.value) map.set(record.domain, [...(map.get(record.domain) || []), record])
  return [...map]
})
const expiry = (cookie) => (cookie.expires ? new Date(cookie.expires * 1000).toLocaleDateString('zh-CN') : '会话')

async function load() {
  try {
    records.value = (await Native.ListRequestCookies()) || []
  } catch (e) {
    toastError(e?.message || String(e))
  }
}
async function remove(domain, path, name) {
  try {
    await Native.DeleteRequestCookie(domain, path, name)
  } catch (e) {
    toastError(e?.message || String(e))
  }
  await load()
}
async function clear() {
  try {
    await confirmDelete('确定清空 Cookie Jar？', '清空 Cookie')
  } catch {
    return
  }
  await remove('', '', '')
}
</script>

<style scoped>
.cookie-hint { margin: 0 0 8px; font-size: 12px; color: var(--secondary-text); }
.cookie-list { height: min(420px, 52vh); overflow: auto; }
.cookie-domain { display: flex; align-items: center; justify-content: space-between; height: 32px; border-bottom: 1px solid var(--divider-color); font-size: 13px; font-weight: 600; }
.cookie-row { display: flex; align-items: center; gap: 10px; height: 30px; font-size: 12px; }
.cookie-name, .cookie-value { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--font-mono); }
.cookie-name { width: 160px; flex-shrink: 0; }
.cookie-value { flex: 1; color: var(--secondary-text); }
.cookie-meta { flex-shrink: 0; color: var(--secondary-text); }
.cookie-empty { margin: 0; padding: 48px 0; text-align: center; color: var(--secondary-text); }
</style>
