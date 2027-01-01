<template>
  <div class="history-row">
    <span class="history-loaded" title="上方筛选及其计数只作用于已加载的会话">已加载 {{ sniffSessions.length }} 条</span>
    <el-input v-model="host" size="small" clearable class="history-host" placeholder="按完整域名查历史" aria-label="历史会话域名"
      :disabled="historyLoading" @keyup.enter="filterHost" @clear="filterHost">
      <template #suffix><button type="button" title="查询" aria-label="查询域名" class="history-search" :disabled="historyLoading" @click="filterHost"><el-icon><Search /></el-icon></button></template>
    </el-input>
    <template v-if="historyHasMore">
      <el-button size="small" text :disabled="historyLoading" @click="loadSniffSessionsFromBackend({ earlier: true })">加载更早</el-button>
      <el-button size="small" text :disabled="historyLoading" @click="loadSniffSessionsFromBackend({ earlier: true, all: true })">加载全部</el-button>
    </template>
    <span v-if="historyLoading" role="status">读取中…</span>
    <span v-if="historyError" role="alert" class="history-error" :title="historyError">恢复失败，历史写入已暂停</span>
    <el-button size="small" text class="history-policy" :disabled="!!historyError" @click="showPolicy">保留设置</el-button>
    <slot />
    <el-dialog v-model="open" title="会话保留设置" width="420px" append-to-body>
      <el-switch v-model="automatic" active-text="自动清理较早的历史会话" />
      <p v-if="automatic">最多保留 <el-input-number v-model="limit" :min="1" :max="49999" :precision="0" size="small" /> 条</p>
      <p>自动清理会永久删除较早的已保存会话和正文。活跃会话和等待保存的记录可能暂时超出设置。达到 5 万条或 512 MiB 硬上限时仍会停止新增。</p>
      <template #footer>
        <el-button @click="open = false">取消</el-button>
        <el-button type="primary" :loading="saving" @click="savePolicy">保存</el-button>
      </template>
    </el-dialog>
  </div>
</template>
<script setup>
import { onMounted, onUnmounted, ref, watch } from 'vue'
import { Search } from '@element-plus/icons-vue'
import { Events } from '@/desktop/runtime'
import * as GoApp from '@/desktop/api'
import { confirmDelete } from '@/utils/confirm'
import { toastError, toastSuccess } from '@/utils/notification'
import { sniffSessions, historyLoading, historyHost, historyHasMore, loadSniffSessionsFromBackend, removePrunedSessions } from '@/composables/useSniffSessions'

const host = ref(historyHost.value)
defineExpose({ host })
const historyError = ref('')
const open = ref(false)
const automatic = ref(false)
const saving = ref(false)
const limit = ref(10000)
let previous = 0
let unsubscribe
watch(historyHost, value => { host.value = value })
onMounted(() => {
  GoApp.HistoryLoadError().then(message => { historyError.value = message }).catch(error => toastError(String(error)))
  unsubscribe = Events.On('sniff-history-pruned', ({ data }) => removePrunedSessions(data))
})
onUnmounted(() => unsubscribe?.())

async function filterHost() {
  if (historyLoading.value) return
  await loadSniffSessionsFromBackend({ host: host.value })
  host.value = historyHost.value
}

async function showPolicy() {
  try {
    previous = await GoApp.GetHistoryLimit()
    automatic.value = previous > 0
    limit.value = previous || 10000
    open.value = true
  } catch (e) { toastError(e?.message || String(e)) }
}

async function savePolicy() {
  const count = automatic.value ? limit.value : 0
  if (automatic.value && (!Number.isInteger(count) || count < 1 || count > 49999)) {
    toastError('请输入 1 到 49999 之间的整数')
    return
  }
  if (count && (!previous || count < previous)) {
    try {
      await confirmDelete('超出 ' + count + ' 条的较早历史及正文会被自动删除，无法恢复。请先导出需要保留的记录。', '开启历史清理', { confirmButtonText: '确认并保存' })
    } catch { return }
  }
  saving.value = true
  try {
    await GoApp.SetHistoryLimit(count)
    open.value = false
    toastSuccess('已保存会话保留设置')
  } catch (e) { toastError(e?.message || String(e)) }
  finally { saving.value = false }
}
</script>
<style scoped>
.history-row { display: flex; flex: 0 0 auto; flex-wrap: wrap; min-height: 32px; align-items: center; gap: 4px 8px; padding: 3px 10px; border-bottom: 1px solid var(--border-color); font-size: 12px; color: var(--secondary-text); }
.history-error { color: var(--el-color-danger); }
.history-loaded { font-variant-numeric: tabular-nums; }
.history-host { width: 184px; }
.history-search { display: flex; align-items: center; padding: 0; color: inherit; background: none; border: 0; cursor: pointer; }
.history-row .el-button { margin: 0; padding-inline: 5px; }
.history-row .history-policy { margin-left: auto; }
</style>
