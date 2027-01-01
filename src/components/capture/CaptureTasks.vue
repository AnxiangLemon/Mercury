<template>
  <div class="capture-task-tools">
    <el-button size="small" aria-label="临时任务" :icon="Timer"
      :title="active ? active.name + ' · ' + phaseLabel(active) + ' ' + timeLeft(active) : '临时抓包任务'"
      :type="active ? 'success' : 'default'" plain @click="setOpen(true)">
      <span :class="{ 'active-label': active }">临时任务</span>
      <span v-if="active" class="remaining">{{ timeLeft(active) || phaseLabel(active) }}</span>
    </el-button>
    <el-button v-if="active" size="small" type="danger" plain :icon="VideoPause" aria-label="停止临时任务"
      title="停止临时任务" :disabled="!!action || active.phase !== 'running'" @click="stop" />
    <el-dialog :model-value="open" title="临时抓包任务" width="940px"
      class="workbench-dialog capture-tasks-dialog" append-to-body destroy-on-close @close="setOpen(false)">
      <div class="task-layout">
        <aside>
          <div class="task-bar">
            <el-button size="small" :icon="Plus" :disabled="!!action || !!active || !selected"
              @click="select('')">新建任务</el-button>
            <el-button size="small" :icon="Refresh" aria-label="刷新任务" title="刷新任务"
              :disabled="!!action" @click="reload" />
          </div>
          <p v-if="!opening && !tasks.length" class="hint">暂无临时任务。填写名称并启动独立代理，调试请求将只显示在这里。</p>
          <div v-else class="task-list">
            <button v-for="task in tasks" :key="task.id" class="capture-task-item" type="button"
              :aria-pressed="selected?.id === task.id" :disabled="!!action" @click="select(task.id)">
              <strong :title="task.name">{{ task.name }}</strong>
              <span :class="{ live: task.phase === 'running' }">{{ phaseLabel(task) }} · {{ task.count }} 条</span>
              <span>{{ formatClock(task.startedAt) }} · 端口 {{ task.port }}</span>
            </button>
          </div>
        </aside>

        <section>
          <p v-if="listError || notice" class="task-error" role="alert">{{ listError || notice }}</p>
          <p v-else-if="cleared" class="hint" role="status">该任务已清理。</p>
          <p v-if="opening" class="hint">{{ listError ? '请刷新任务列表。' : '正在读取任务列表…' }}</p>
          <template v-else-if="selected">
            <div class="task-bar">
              <strong class="task-title">{{ selected.name }}</strong>
              <el-button v-if="selected.phase === 'finished'" type="danger" size="small" plain
                :loading="action === 'delete'" @click="deleteTask(selected.id)">删除任务</el-button>
              <el-button v-else type="danger" size="small" :disabled="selected.phase !== 'running'"
                :loading="action === 'stop'" @click="stop">停止任务</el-button>
            </div>
            <div class="task-stats">
              <b :class="{ live: selected.phase === 'running' }">{{ phaseLabel(selected) }}</b>
              <span>{{ selected.count }} / {{ selected.maxSessions }} 条</span>
              <span>占用约 {{ formatBytes(selected.bytes) }}</span>
              <span>{{ formatClock(selected.startedAt) }} 开始</span>
              <span v-if="selected.endedAt">{{ formatClock(selected.endedAt) }} 结束</span>
            </div>
            <p class="hint">
              <template v-if="canPreview">将调试客户端的代理设为 </template>
              <code>127.0.0.1:{{ selected.port }}</code> · {{ selected.hostFilter || '所有域名' }} ·
              {{ selected.enableMitm ? '已启用 HTTPS 解密' : 'HTTPS 仅建隧道' }}
            </p>
            <div class="task-deadline">
              <template v-if="canPreview">
                <strong v-if="selected.expiresAt">剩余 {{ timeLeft(selected) }}</strong>
                <span>{{ selected.cleanupSeconds ? '结束后保留摘要 ' + selected.cleanupSeconds + ' 秒' : '结束后立即清理' }}</span>
              </template>
              <span v-else-if="selected.awaitingStatus">已停止，正在确认摘要保留时间。</span>
              <strong v-else-if="selected.cleanupAt">{{ timeLeft(selected) }} 后清理摘要</strong>
              <span v-else-if="selected.phase === 'finished'">仅保留摘要。</span>
              <span v-else>正在结束任务…</span>
            </div>
            <p class="hint">{{ canPreview
              ? '正文可能包含敏感信息。仅手动预览，请求和响应各最多 16 KiB。'
              : '正文预览已清除。' }}</p>
            <div v-if="preview && canPreview" class="task-preview">
              <div class="task-bar">
                <strong>#{{ preview.seq }} 正文预览</strong>
                <el-button link size="small" @click="hidePreview">收起预览</el-button>
              </div>
              <div class="preview-pair">
                <div><span>请求{{ preview.requestTruncated ? '（已截断）' : '' }}</span><pre>{{ preview.request || '无文本' }}</pre></div>
                <div><span>响应{{ preview.responseTruncated ? '（已截断）' : '' }}</span><pre>{{ preview.response || '无文本' }}</pre></div>
              </div>
            </div>
            <div v-if="rows.length" :key="cursors.length" class="task-rows">
              <div v-for="row in rows" :key="row.id" class="capture-task-row">
                <div>
                  <div class="row-meta">
                    <span>#{{ row.seq }} · {{ formatClock(row.timestamp) }}</span>
                    <b>{{ row.method }}</b>
                    <span :class="{ failed: row.failed || row.status >= 400 }">{{ row.status || '—' }}{{ row.failed ? ' 失败' : row.streaming ? ' 传输中' : '' }}</span>
                    <span>{{ row.transport }} {{ row.protocol }}</span>
                    <span v-if="row.wsMessageCount">{{ row.wsMessageCount }} 条消息</span>
                    <span>{{ formatDuration(row.ms) }} · {{ formatBytes(row.bytes) }}</span>
                  </div>
                  <div class="task-url" :title="row.url">{{ row.url || '无可用地址' }}</div>
                </div>
                <el-button v-if="canPreview" type="primary" link size="small"
                  :disabled="previewBusy || !!action || !!listError" @click="showPreview(row)">预览正文</el-button>
              </div>
            </div>
            <p v-else-if="!canReadPage" class="empty-rows">等待确认任务状态，已清空本地摘要。</p>
            <p v-else class="empty-rows">{{ pageBusy ? '正在读取摘要…' : '暂无会话摘要' }}</p>
            <div v-if="cursors.length > 1 || nextBefore" class="task-bar paging">
              <span>第 {{ cursors.length }} 页</span>
              <el-button size="small" :disabled="pageBusy || cursors.length === 1"
                @click="loadPage(cursors.slice(0, -1))">上一页</el-button>
              <el-button size="small" :disabled="pageBusy || !nextBefore"
                @click="loadPage([...cursors, nextBefore])">下一页</el-button>
            </div>
          </template>

          <form v-else-if="!active" :id="formId" class="task-form" @submit.prevent="start(trusted)">
            <strong>新建临时任务</strong>
            <p class="hint">只监听 127.0.0.1，请在调试客户端指定代理。端口须与普通抓包不同。</p>
            <div class="form-pair">
              <label>任务名称<el-input v-model="draft.name" aria-label="任务名称" placeholder="例如，登录接口调试" /></label>
              <label>监听端口<el-input v-model="draft.port" aria-label="监听端口" inputmode="numeric" /></label>
            </div>
            <label>精确域名（可选）<el-input v-model="draft.hostFilter" aria-label="精确域名"
              placeholder="例如 api.example.com，留空记录所有域名" /></label>
            <div class="task-limits">
              <label>运行时长（秒）<el-input v-model="draft.durationSeconds" aria-label="限时秒数" placeholder="1–86400" inputmode="numeric" /></label>
              <label>会话上限（条）<el-input v-model="draft.maxSessions" aria-label="会话上限" placeholder="1–5000" inputmode="numeric" /></label>
              <label>结束后保留摘要（秒）<el-input v-model="draft.cleanupSeconds" aria-label="清理秒数" placeholder="0–86400" inputmode="numeric" /></label>
            </div>
            <p class="hint">达到时长、条数或 128 MiB 摘要与预览额度时自动停止。保留时长设为 0 时，任务结束即删除。</p>
            <div class="task-tls">
              <el-checkbox v-model="draft.enableMitm" :disabled="!trusted">解密 HTTPS</el-checkbox>
              <p class="hint">{{ trusted ? '仅在获得授权的调试环境中启用。' : '需已受信任的根证书，临时任务不会安装证书。' }}</p>
            </div>
            <p v-if="draft.hostFilter.trim()" class="hint">只记录指定域名，其他域名的 HTTPS 流量仅通过隧道转发。</p>
            <p class="hint">一次限一个任务。沿用已有上游，不改系统代理，不执行规则、断点或自动解析。</p>
          </form>
          <p v-else class="hint">请从列表选择任务查看摘要。</p>
        </section>
      </div>
      <template #footer>
        <span class="retention">关窗后仍按时停止和清理。内存中最多保留 8 份摘要，退出应用即清除。</span>
        <el-button @click="setOpen(false)">关闭</el-button>
        <button v-if="!opening && !selected && !active" class="el-button el-button--primary" :form="formId"
          type="submit" :disabled="!!listError || !!action" :aria-busy="action === 'start'">
          {{ action === 'start' ? '正在启动…' : '开始任务' }}
        </button>
      </template>
    </el-dialog>
  </div>
</template>

<script setup>
import { onActivated, onDeactivated, onMounted, useId, watch } from 'vue'
import { Plus, Refresh, Timer, VideoPause } from '@element-plus/icons-vue'
import { taskCountdown, useCaptureTasks } from '@/composables/sniff/useCaptureTasks'
import { formatBytes, formatClock, formatDuration } from '@/utils/sniff'
import { confirmDelete } from '@/utils/confirm'
import { toastError } from '@/utils/notification'

const props = defineProps({ trusted: Boolean })
const formId = useId()
const {
  open, tasks, draft, selected, active, rows, cursors, nextBefore, preview, previewBusy, pageBusy,
  action, notice, listError, setVisible, setOpen, refresh, select, loadPage, hidePreview, showPreview,
  start, stop, remove, now, canPreview, canReadPage, cleared, opening,
} = useCaptureTasks()

onMounted(() => setVisible(true))
onActivated(() => setVisible(true))
onDeactivated(() => setVisible(false))
watch(() => props.trusted, trusted => { if (!trusted) draft.value.enableMitm = false })
watch(notice, message => { if (message && !open.value) toastError(message) })

function timeLeft(task) {
  if (task.phase === 'running' && task.count >= task.maxSessions) return ''
  return taskCountdown(task.phase === 'running' ? task.expiresAt : task.cleanupAt, now.value)
}

function phaseLabel(task) {
  if (task.phase === 'running') return task.expiresAt && !timeLeft(task) ? '停止中' : '运行中'
  if (task.phase === 'stopping') return '停止中'
  return { manual: '手动停止', timeout: '已到时限', limit: '已达条数上限', storage: '已达容量上限', error: '异常结束' }[task.reason] || '已结束'
}

function reload() {
  notice.value = ''
  if (selected.value) select(selected.value.id)
  void refresh()
}

async function deleteTask(id) {
  try {
    await confirmDelete('删除后无法恢复这份任务摘要。', '删除临时任务')
  } catch { return }
  await remove(id)
}
</script>

<style scoped>
.capture-task-tools, .task-bar, .task-stats, .row-meta { display: flex; align-items: center; gap: 8px; }
.capture-task-tools { gap: 4px; }
.remaining { margin-left: 5px; font-variant-numeric: tabular-nums; }
.capture-task-tools .el-button, .task-bar .el-button { margin: 0; }
.task-layout { display: grid; grid-template-columns: 184px minmax(0, 1fr); gap: 20px; color: var(--text-color); font-size: 13px; line-height: 1.5; overflow-wrap: anywhere; }
aside { border-right: 1px solid var(--divider-color); padding-right: 14px; }
.task-bar { justify-content: space-between; }
.task-list { margin-top: 10px; max-height: 56vh; overflow: auto; }
.capture-task-item { display: grid; gap: 3px; width: 100%; text-align: left; font: inherit; color: var(--secondary-text); background: transparent; border: 0; border-radius: 6px; cursor: pointer; padding: 9px; }
.capture-task-item:hover { background: var(--tree-hover); }
.capture-task-item[aria-pressed="true"] { background: var(--primary-muted-bg); box-shadow: inset 3px 0 var(--primary-color); }
.capture-task-item:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: -2px; }
.capture-task-item strong, .task-url { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--text-color); }
.capture-task-item span, .hint, .row-meta, .retention { color: var(--secondary-text); font-size: 12px; }
.task-title { min-width: 0; font-size: 15px; }
.hint { margin: 8px 0; }
.task-stats, .row-meta { flex-wrap: wrap; font-variant-numeric: tabular-nums; }
.task-stats { margin: 10px 0; gap: 4px 14px; }
.task-deadline { display: flex; flex-wrap: wrap; gap: 4px 12px; padding: 7px 10px; background: var(--primary-muted-bg); border-radius: 5px; font-variant-numeric: tabular-nums; }
.live, .capture-task-item .live { color: var(--status-success-fg); }
.task-error, .failed { color: var(--status-error-fg); }
.task-error { padding: 8px; background: var(--status-error-bg); margin: 0 0 10px; border-radius: 6px; }
.task-form { display: grid; gap: 14px; }
.task-tls { display: flex; align-items: center; flex-wrap: wrap; gap: 0 14px; }
.task-tls .el-checkbox { margin: 0; }
.task-form .hint { margin: 0; }
.task-form label:not(.el-checkbox) { display: grid; gap: 5px; }
.form-pair, .preview-pair { display: grid; grid-template-columns: minmax(0, 1fr) 130px; gap: 12px; }
.task-limits { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 12px; }
.task-rows, .task-preview { border: 1px solid var(--divider-color); border-radius: 6px; }
.task-rows { max-height: 36vh; overflow: auto; }
.capture-task-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 10px; padding: 8px 10px; }
.capture-task-row + .capture-task-row { border-top: 1px solid var(--divider-color); }
.task-preview { padding: 10px; margin: 10px 0; }
.preview-pair { grid-template-columns: repeat(2, minmax(0, 1fr)); margin-top: 8px; }
pre, code { font-family: var(--font-mono); }
pre { white-space: pre-wrap; overflow: auto; max-height: 15vh; margin: 4px 0 0; padding: 8px; background: var(--input-bg); user-select: text; }
.task-url, code { user-select: text; }
.empty-rows { padding: 32px 0; color: var(--secondary-text); text-align: center; }
.paging { margin-top: 10px; }
.paging span, .retention { margin-right: auto; }
.retention { flex: 1 1 200px; align-self: center; text-align: left; }
@media (max-height: 700px) {
  .task-form { gap: 8px; }
  .task-form label:not(.el-checkbox) { gap: 3px; }
}
@media (max-width: 880px) {
  .active-label { display: none; }
  .remaining { margin-left: 0; }
}
@media (max-width: 720px) {
  .task-layout, .preview-pair { grid-template-columns: minmax(0, 1fr); gap: 12px; }
  aside { border-right: 0; border-bottom: 1px solid var(--divider-color); padding: 0 0 10px; }
  .task-list { display: flex; overflow-x: auto; }
  .capture-task-item { flex: 0 0 155px; }
}
@media (max-width: 480px) {
  .form-pair, .task-limits { grid-template-columns: minmax(0, 1fr); }
}
</style>
