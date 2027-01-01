<template>
  <el-dialog :model-value="visible" title="会话工作区" class="workbench-dialog sniff-workspaces" width="980px"
    append-to-body destroy-on-close @update:model-value="close" @opened="restoreScroll">
    <div v-if="!available" role="alert">本机偏好未能正常加载，暂时无法使用工作区。</div>
    <div v-else class="workspaces">
      <aside>
        <el-button size="small" :icon="Plus" @click="editName()">新建工作区</el-button>
        <nav aria-label="我的工作区">
          <button v-for="group in groups" :key="group.name" type="button" :aria-pressed="group === active"
            :title="group.name" @click="select(group)">
            <span class="ellipsis">{{ group.name }}</span><small>{{ group.keys.length }}</small>
          </button>
        </nav>
      </aside>
      <section>
        <header v-if="active">
          <strong class="ellipsis" :title="active.name">{{ active.name }}</strong>
          <el-button text size="small" @click="editName(active)">重命名</el-button>
          <el-button text type="danger" size="small" @click="deleteGroup">删除工作区</el-button>
        </header>
        <strong v-else>将相关会话整理到同一个工作区</strong>
        <div class="actions">
          <el-button v-if="picked" type="primary" size="small" @click="include([picked])">加入会话 #{{ picked.seq }}</el-button>
          <el-button size="small" :disabled="!source.length" title="以打开面板时 Sniff 列表显示的会话为准"
            @click="include(source)">加入已加载的筛选结果（{{ source.length }} 条）</el-button>
          <span role="status">{{ notice }}</span>
        </div>
        <template v-if="active">
          <div class="filters">
            <el-input v-model="active.query" :prefix-icon="Search" clearable size="small" aria-label="搜索工作区摘要"
              placeholder="搜索编号、方法、URL、状态码或类型" @input="resetPage" />
            <el-select v-model="active.filter" size="small" aria-label="工作区会话筛选" @change="resetPage">
              <el-option label="全部会话" value="all" />
              <el-option label="有效会话" value="valid" />
              <el-option label="异常会话" value="error" />
              <el-option label="传输中" value="streaming" />
              <el-option label="已失效" value="expired" />
            </el-select>
            <el-button size="small" :loading="loading" @click="refresh()">刷新摘要</el-button>
            <el-button v-if="onExportRedacted" size="small" :disabled="!exportCount" @click="exportFiltered">
              {{ updating && !exportCount ? '正在核对摘要…' : '导出脱敏 HAR（' + exportCount + ' 条）' }}
            </el-button>
          </div>
          <p v-if="loading" class="empty" role="status">正在核对会话摘要… 已读取 {{ readCount }} 条</p>
          <p v-else-if="error" class="empty" role="alert">{{ error }}<el-button size="small" @click="refresh()">重试</el-button></p>
          <template v-else>
            <div class="summary">
              <span>显示 {{ filtered.length }} / {{ active.keys.length }} 条</span>
              <template v-if="expired.length">
                <span class="warning">原会话已清理或替换</span>
                <el-button link size="small" type="warning" :disabled="updating" @click="cleanExpired">清理全部失效引用（{{ expired.length }} 条）</el-button>
              </template>
            </div>
            <div v-if="!pageRows.length" class="empty">
              <template v-if="!active.keys.length">工作区为空，可从上方加入会话，也可在 Sniff 列表中右键加入。</template>
              <template v-else>没有符合条件的会话。<el-button link type="primary" @click="resetFilters">重置筛选</el-button></template>
            </div>
            <div v-else ref="list" class="list" @scroll="rememberScroll">
              <div v-for="{ key, row } in pageRows" :key="JSON.stringify(key)" class="entry">
                <div class="identity">
                  <b>#{{ key.seq }}</b>
                  <time :title="formatDateTime(new Date(key.timestamp))">{{ formatClock(key.timestamp) }}</time>
                </div>
                <div v-if="row" class="record">
                  <div class="metadata">
                    <b>{{ row.method }}</b>
                    <b :class="{ warning: row.failed || row.statusCode >= 400 }">{{ row.statusCode || '—' }}</b>
                    <span v-if="row.failed" class="warning">失败</span>
                    <span v-if="row.streaming">传输中</span>
                    <span>{{ formatDuration(row.duration) }}</span><span>{{ formatBytes(row.totalSize) }}</span>
                    <span class="ellipsis">{{ row.contentType || row.httpVersion }}</span>
                  </div>
                  <div class="ellipsis address" :title="row.url">{{ row.url || '无有效 URL' }}</div>
                </div>
                <span v-else class="record warning">已失效</span>
                <el-button v-if="row" size="small" type="primary" link :aria-label="'在 Sniff 中定位会话 #' + key.seq"
                  @click="locate(key)">定位</el-button>
                <el-button size="small" text :aria-label="'移出会话 #' + key.seq" @click="remove([key])">移出</el-button>
              </div>
            </div>
            <el-pagination v-if="filtered.length > workspacePageSize" v-model:current-page="active.page"
              size="small" layout="prev, pager, next" :page-size="workspacePageSize" :total="filtered.length"
              @current-change="scrollTop" />
          </template>
        </template>
        <div v-else class="empty">加入会话时会提示新建工作区，也可以先创建空白工作区。</div>
      </section>
    </div>
    <p v-if="saveError" role="alert">工作区更改未能保存到本机。<el-button size="small" @click="save">重试保存</el-button></p>
    <p class="hint">本机只保存工作区名和会话引用。摘要省略查询参数、请求头和正文。移出或删除工作区不会删除原会话。</p>
  </el-dialog>
</template>

<script setup>
import { nextTick, ref, watch } from 'vue'
import { Plus, Search } from '@element-plus/icons-vue'
import { formatBytes, formatClock, formatDuration } from '@/utils/sniff'
import { formatDateTime } from '@/utils/cryptUtils'
import { promptDialog, confirmDelete } from '@/utils/confirm'
import { useSniffWorkspaces, workspacePageSize } from '@/composables/sniff/useSniffWorkspaces'

defineProps({ onExportRedacted: Function })
const emit = defineEmits(['locate', 'export-redacted'])
const {
  visible, available, groups, active, source, picked, loading, updating, readCount, error, saveError, save,
  expired, filtered, pageRows, exportCount, exportKeys, open, close, select, refresh, create, nameError, rename, removeGroup, add, remove,
} = useSniffWorkspaces()
defineExpose({ open, close, visible })

const notice = ref('')
const list = ref(null)
watch([active, visible], () => { notice.value = '' }, { flush: 'sync' })
watch([list, active], restoreScroll, { flush: 'post' })

function rememberScroll(event) {
  if (active.value && !loading.value) active.value.scroll = event.currentTarget.scrollTop
}

function restoreScroll() {
  if (list.value && active.value) list.value.scrollTop = active.value.scroll
}

function scrollTop() {
  active.value.scroll = 0
  restoreScroll()
}

function resetPage() {
  active.value.page = 1
  scrollTop()
}

function resetFilters() {
  active.value.filter = 'all'
  active.value.query = ''
  resetPage()
}

async function editName(group = null) {
  try {
    const { value } = await promptDialog('工作区名称（最多 48 个字符）', group ? '重命名工作区' : '新建工作区', {
      inputValue: group?.name || '',
      inputValidator: value => nameError(value, group) || true,
    })
    if (!visible.value || (group && group !== active.value)) return
    if (group) rename(value)
    else create(value)
  } catch { /* 已取消 */ }
}

async function include(keys) {
  if (!active.value) await editName()
  if (!visible.value || !active.value) return
  const count = add(keys)
  notice.value = count ? '已加入 ' + count + ' 条' : '会话已在工作区中'
  if (count) {
    await nextTick()
    resetPage()
  }
}

async function deleteGroup() {
  const group = active.value
  try {
    await confirmDelete('删除工作区“' + group.name + '”和其中的 ' + group.keys.length + ' 条引用？原抓包会话将保留。', '删除工作区')
  } catch { return }
  if (visible.value && active.value === group) removeGroup()
}

async function cleanExpired() {
  const keys = expired.value
  try {
    await confirmDelete('将移出这个工作区中全部 ' + keys.length + ' 条失效引用，包括筛选未显示的项。', '清理失效引用', { confirmButtonText: '清理' })
  } catch { return }
  if (visible.value && !updating.value) {
    const stillExpired = new Set(expired.value)
    remove(keys.filter(key => stillExpired.has(key)))
  }
}

function locate(key) {
  close()
  emit('locate', key)
}

function exportFiltered() {
  if (exportKeys.value.length) emit('export-redacted', exportKeys.value)
}
</script>

<style scoped>
.workspaces { display: grid; grid-template-columns: minmax(150px, 21%) minmax(0, 1fr); gap: 16px; color: var(--text-color); }
aside, section { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
aside { padding-right: 14px; border-right: 1px solid var(--divider-color); }
nav { max-height: 52vh; overflow: auto; }
nav button { display: flex; align-items: center; gap: 6px; padding: 9px 8px; width: 100%; color: inherit; background: none; border: none; border-radius: 5px; cursor: pointer; }
nav button:hover { background: var(--tree-hover); }
nav button[aria-pressed="true"] { background: var(--primary-muted-bg); color: var(--primary-text-color); font-weight: 600; }
nav small, header .el-button:first-of-type { margin-left: auto; }
.ellipsis { min-width: 0; text-overflow: ellipsis; overflow: hidden; white-space: nowrap; }
header, .actions, .summary, .filters, .entry, .metadata { display: flex; align-items: center; gap: 6px 10px; }
.actions, .summary, .filters { flex-wrap: wrap; font-size: 12px; color: var(--secondary-text); }
.filters .el-input { flex: 1 1 170px; }
.filters .el-select { width: 110px; }
section .el-button + .el-button { margin: 0; }
.empty, .list { height: min(42vh, 440px); border-block: 1px solid var(--divider-color); }
.empty { display: flex; align-items: center; justify-content: center; gap: 8px; text-align: center; margin: 0; color: var(--secondary-text); }
.list { overflow: auto; }
.entry { padding: 8px 4px; font-size: 12px; font-variant-numeric: tabular-nums; }
.entry + .entry { border-top: 1px solid var(--divider-color); }
.entry:hover { background: var(--tree-hover); }
.identity { display: grid; gap: 4px; color: var(--secondary-text); }
.record { min-width: 0; flex: 1; }
.metadata { white-space: nowrap; overflow: hidden; color: var(--secondary-text); }
.metadata b { color: var(--text-color); }
.address { margin-top: 4px; font-family: var(--font-mono); user-select: text; }
.warning, .metadata .warning, p[role="alert"] { color: var(--status-warning-fg); }
.hint { margin: 14px 0 0; font-size: 12px; line-height: 1.6; color: var(--secondary-text); }
@media (max-height: 700px) {
  .empty, .list { height: clamp(140px, 100dvh - 408px, 40vh); }
  aside, section { gap: 9px; }
}
@media (max-width: 680px) {
  .workspaces { grid-template-columns: minmax(0, 1fr); }
  aside { border: 0; padding: 0; gap: 6px; }
  nav { display: flex; }
  nav button { width: auto; max-width: 180px; flex-shrink: 0; }
}
</style>
