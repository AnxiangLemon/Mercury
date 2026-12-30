<template>
  <el-dialog
    :model-value="modelValue"
    width="min(820px, calc(100vw - 32px))"
    class="note-editor-dialog"
    :show-close="false"
    :close-on-press-escape="false"
    :close-on-click-modal="false"
    append-to-body
    align-center
    @close="onDialogClose"
  >
    <div v-if="form" class="note-editor" :class="{ 'note-editor--readonly': isReadonly, 'is-body-expanded': bodyExpanded }" :style="{ '--note-body-height': `${bodyHeight}px` }">
      <header class="note-editor-head">
        <input
          v-if="!isReadonly"
          ref="titleInputRef"
          v-model="form.title"
          class="note-editor-title"
          placeholder="标题（可空）"
          maxlength="200"
        />
        <span v-else class="note-editor-title is-readonly">{{ form.title || '无标题' }}</span>
        <button
          v-if="!isReadonly"
          type="button"
          class="note-kind-toggle"
          :class="{ 'is-project': form.kind === 'project' }"
          :title="form.kind === 'project' ? '转为普通便签（保留项目信息）' : '设为项目：记录状态、下一步与进度日志'"
          @click="toggleKind"
        >{{ form.kind === 'project' ? '项目' : '设为项目' }}</button>
        <span v-else-if="form.kind === 'project'" class="note-kind-toggle is-project is-static">项目</span>
        <button
          v-if="!isReadonly"
          type="button"
          class="note-card-icon-btn"
          :class="{ 'is-active': form.pinned }"
          :title="form.pinned ? '取消置顶' : '置顶'"
          @click="form.pinned = !form.pinned"
        >
          <svg class="note-pin-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M16 12V4h1V2H7v2h1v8l-2 2v2h5.2V22h1.6v-6H18v-2l-2-2z" />
          </svg>
        </button>
        <button
          type="button"
          class="note-card-icon-btn"
          :title="isReadonly ? '关闭' : '保存并关闭'"
          :aria-label="isReadonly ? '关闭便签' : '保存并关闭'"
          @click="handleDone"
        ><el-icon><Close /></el-icon></button>
      </header>

      <div class="note-editor-content">
        <section v-if="form.kind === 'project'" class="note-project-meta" aria-label="项目信息">
          <label class="note-project-field note-project-field--status">
            <span>状态</span>
            <select v-model="form.status" :disabled="isReadonly" class="note-project-select" :data-status="form.status">
              <option v-for="s in PROJECT_STATUS" :key="s.value" :value="s.value">{{ s.label }}</option>
            </select>
          </label>
          <label class="note-project-field note-project-field--next">
            <span>下一步</span>
            <input ref="nextStepRef" v-model="form.nextStep" :readonly="isReadonly" class="note-project-input" maxlength="500" placeholder="接下来要做什么" />
          </label>
          <label class="note-project-field">
            <span>标识</span>
            <input ref="keyRef" v-model="form.key" :readonly="isReadonly" class="note-project-input" maxlength="200" placeholder="如仓库名，AI 用它找到这张便签" />
          </label>
          <label class="note-project-field">
            <span>目录</span>
            <input ref="pathRef" v-model="form.path" :readonly="isReadonly" class="note-project-input" maxlength="1024" placeholder="项目本地路径（可选）" />
          </label>
        </section>

        <div class="note-editor-body">
          <div class="note-body-toolbar"><span>正文</span><button type="button" :aria-expanded="bodyExpanded" @click="bodyExpanded = !bodyExpanded">{{ bodyExpanded ? '收起正文' : '展开正文' }}</button></div>
          <textarea
            v-if="!isReadonly"
            ref="bodyRef"
            v-model="form.content"
            class="note-editor-textarea"
            placeholder="写下你的便签…"
            aria-label="便签正文"
          />
          <div v-else ref="bodyRef" class="note-editor-textarea note-editor-textarea--readonly">{{ form.content || '正文为空' }}</div>
        </div>

        <section class="note-todo-panel" v-if="noteId">
          <div class="note-todo-head">
            <div class="note-todo-tabs">
              <button
                type="button"
                class="note-todo-tab"
                :class="{ active: todoTab === 'active' }"
                @click="todoTab = 'active'"
              >待办 <span class="note-todo-tab-meta">{{ todoStats.total }}</span></button>
              <button
                type="button"
                class="note-todo-tab"
                :class="{ active: todoTab === 'archive' }"
                @click="todoTab = 'archive'"
              >归档 <span class="note-todo-tab-meta">({{ todoStats.archived }})</span></button>
            </div>
            <span v-if="todoTab === 'active' && todoStats.total" class="note-todo-summary">已完成 {{ todoStats.done }} / {{ todoStats.total }}</span>
          </div>

          <div
            v-if="todoTab === 'active' && todoStats.total"
            class="note-todo-progress"
            role="progressbar"
            aria-label="待办完成进度"
            :aria-valuemin="0"
            :aria-valuemax="todoStats.total"
            :aria-valuenow="todoStats.done"
          >
            <div class="note-todo-progress-fill" :style="{ width: todoProgressPct + '%' }" />
          </div>

          <template v-if="todoTab === 'active'">
            <ul
              class="note-todo-list"
              @dragover.prevent
              @drop.prevent="!isReadonly && onTodoListDrop($event)"
            >
              <li
                v-for="t in activeTodos"
                :key="t.id"
                class="note-todo-item"
                :class="{
                  'is-pinned': t.pinned,
                  'is-done': t.done,
                  'is-editing': !isReadonly && editingId === t.id,
                  'is-dragging': todoDragId === t.id,
                  'is-drop-before': todoDropTarget === t.id && todoDropEdge === 'before',
                  'is-drop-after': todoDropTarget === t.id && todoDropEdge === 'after',
                }"
                :draggable="!isReadonly && editingId !== t.id && !t.done"
                @dragstart="onTodoDragStart($event, t)"
                @dragend="onTodoDragEnd"
                @dragover.prevent="onTodoDragOver($event, t)"
                @dragleave="onTodoDragLeave"
                @drop.prevent="onTodoDrop(t)"
              >
                <input type="checkbox" class="note-todo-checkbox" :checked="t.done" :disabled="isReadonly" :aria-label="`${t.done ? '标为未完成' : '完成待办'}：${t.text}`" @change="onToggleDone(t)" />
                <div class="note-todo-content">
                  <textarea
                    v-if="!isReadonly && editingId === t.id"
                    ref="editInputRef"
                    v-model="editingText"
                    class="note-todo-edit"
                    rows="1"
                    maxlength="500"
                    @keydown.enter.prevent="!$event.isComposing && commitEdit(t)"
                    @keydown.escape.stop.prevent="cancelEdit"
                    @blur="commitEdit(t)"
                  />
                  <div
                    v-else
                    class="note-todo-text"
                    :class="{ 'is-done': t.done, 'is-readonly': isReadonly }"
                    :title="isReadonly ? t.text : '点击编辑'"
                    @click="!isReadonly && startEdit(t)"
                  >
                    <span v-if="todoParts(t).prio" class="note-todo-prio" :data-level="todoParts(t).level">{{ todoParts(t).prio }}</span>
                    <span class="note-todo-title">{{ todoParts(t).title || '（空）' }}</span>
                    <span v-if="todoParts(t).detail && !t.done" class="note-todo-detail">{{ todoParts(t).detail }}</span>
                  </div>
                </div>
                <div class="note-todo-side">
                  <span class="note-todo-meta">
                    <span v-if="t.by === 'ai'" class="note-todo-ai" title="由 AI 创建">AI</span>
                    <time class="note-todo-time" :datetime="String(t.done ? (t.doneAt || t.createdAt) : t.createdAt)">{{ formatTodoDisplayTime(t) }}</time>
                  </span>
                  <div v-if="!isReadonly" class="note-todo-actions">
                    <button
                      type="button"
                      class="note-todo-act note-todo-act--done"
                      :class="{ 'is-revert': t.done }"
                      :title="t.done ? '标为未完成' : '标记完成'"
                      :aria-label="t.done ? '标为未完成' : '标记完成'"
                      :aria-pressed="t.done"
                      @click="onToggleDone(t)"
                    >
                      <svg v-if="!t.done" viewBox="0 0 12 12" aria-hidden="true">
                        <path d="M2.5 6.5 5 9l4.5-6" />
                      </svg>
                      <svg v-else viewBox="0 0 12 12" aria-hidden="true">
                        <circle cx="6" cy="6" r="4.2" fill="none" stroke="currentColor" stroke-width="1.5" />
                      </svg>
                    </button>
                    <button
                      v-if="!t.done"
                      type="button"
                      class="note-todo-act note-todo-act--pin"
                      :class="{ 'is-active': t.pinned }"
                      :title="t.pinned ? '取消置顶' : '置顶'"
                      @click="onTogglePin(t)"
                    >
                      <svg v-if="!t.pinned" viewBox="0 0 12 12" aria-hidden="true">
                        <path d="M6 1.2 3.8 4.8h4.4L6 1.2z" fill="currentColor" />
                        <path d="M6 4.8v5.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
                        <path d="M4.2 10h3.6" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
                      </svg>
                      <svg v-else viewBox="0 0 12 12" aria-hidden="true">
                        <path d="M6 1.2 3.8 4.8h4.4L6 1.2z" fill="currentColor" opacity="0.55" />
                        <path d="M6 4.8v5.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" opacity="0.55" />
                        <path d="M2.2 2.2 9.8 9.8" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />
                      </svg>
                    </button>
                    <button
                      type="button"
                      class="note-todo-act note-todo-act--archive"
                      title="归档"
                      @click="onArchive(t)"
                    >
                      <svg viewBox="0 0 12 12" aria-hidden="true">
                        <path d="M2 3.5h8v1.5H2V3.5zm1 2h6v5H3v-5zm1.5 1.5v2h3v-2h-3z" fill="currentColor" />
                      </svg>
                    </button>
                  </div>
                </div>
              </li>
            </ul>

            <p v-if="!activeTodos.length" class="note-todo-empty">
              {{ isReadonly ? '没有待办' : '还没有待办，输入后按 Enter 添加' }}
            </p>

            <input
              v-if="!isReadonly"
              v-model="newTodoText"
              class="note-todo-add"
              placeholder="添加待办…（Enter）"
              maxlength="500"
              @keydown.enter.prevent="!$event.isComposing && onAddTodo()"
            />
          </template>

          <template v-else>
            <ul v-if="archivedTodos.length" class="note-todo-list note-todo-list--archive">
              <li
                v-for="t in archivedTodos"
                :key="t.id"
                class="note-todo-item is-archived"
              >
                <span class="note-todo-bullet is-archived" aria-hidden="true" />
                <div class="note-todo-content">
                  <div class="note-todo-text is-readonly" :title="t.text">
                    <span v-if="todoParts(t).prio" class="note-todo-prio" :data-level="todoParts(t).level">{{ todoParts(t).prio }}</span>
                    <span class="note-todo-title">{{ todoParts(t).title || '（空）' }}</span>
                  </div>
                </div>
                <div class="note-todo-side">
                  <span class="note-todo-meta">
                    <time class="note-todo-time" :datetime="String(t.archivedAt || t.createdAt)">{{ formatTodoDisplayTime(t) }}</time>
                  </span>
                  <div v-if="!isReadonly" class="note-todo-actions">
                    <button
                      type="button"
                      class="note-todo-act note-todo-act--restore"
                      title="取消归档"
                      @click="onUnarchive(t)"
                    >
                      <svg viewBox="0 0 12 12" aria-hidden="true">
                        <path d="M2 5.2h8v4.3H2V5.2z" fill="currentColor" />
                        <path d="M2 5.2 6 2.8l4 2.4" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" />
                        <path d="M6 1.6v2.8" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
                        <path d="M4.3 3.1 6 1.4 7.7 3.1" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" />
                      </svg>
                    </button>
                    <button
                      type="button"
                      class="note-todo-act note-todo-act--delete"
                      title="删除"
                      @click="onRemove(t)"
                    >
                      <svg viewBox="0 0 12 12" aria-hidden="true">
                        <path d="M3 3l6 6M9 3 3 9" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />
                      </svg>
                    </button>
                  </div>
                </div>
              </li>
            </ul>
            <p v-else class="note-todo-empty">归档是空的</p>
          </template>
        </section>

        <section v-if="noteId && (form.kind === 'project' || logs.length)" class="note-log-panel" aria-label="进度日志">
          <div class="note-log-head">
            <span class="note-log-title">进度日志 <span class="note-todo-tab-meta">{{ logs.length }}</span></span>
            <span class="note-log-hint">记录做到哪一步；AI 写入的会标注</span>
          </div>
          <input
            v-if="!isReadonly"
            v-model="newLogText"
            class="note-todo-add"
            placeholder="记一笔进度…（Enter）"
            maxlength="2000"
            @keydown.enter.prevent="!$event.isComposing && onAddLog()"
          />
          <ul v-if="logs.length" class="note-log-list">
            <li v-for="e in visibleLogs" :key="e.id" class="note-log-item" :class="{ 'is-ai': e.by === 'ai' }">
              <time class="note-log-time" :datetime="new Date(e.at).toISOString()">{{ formatLogTime(e.at) }}</time>
              <span v-if="e.by === 'ai'" class="note-log-badge">AI</span>
              <span class="note-log-text">{{ e.text }}</span>
              <button
                v-if="!isReadonly"
                type="button"
                class="note-todo-act note-todo-act--delete note-log-del"
                title="删除这条日志"
                aria-label="删除这条日志"
                @click="removeLog(noteId, e.id)"
              >
                <svg viewBox="0 0 12 12" aria-hidden="true">
                  <path d="M3 3l6 6M9 3 3 9" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />
                </svg>
              </button>
            </li>
          </ul>
          <button v-if="logs.length > LOG_PREVIEW && !showAllLogs" type="button" class="note-log-more" @click="showAllLogs = true">显示全部 {{ logs.length }} 条</button>
          <p v-if="!logs.length" class="note-todo-empty">还没有进度记录</p>
        </section>

      </div>
      <footer class="note-editor-foot">
        <span class="note-editor-foot-stats">
          <span>{{ chars }} 字符</span>
          <span>{{ lines }} 行</span>
          <span v-if="isReadonly">只读</span>
          <span v-else :class="{ 'note-save-error': noteSaveState === 'error' }" :title="noteSaveError" role="status">{{ savedHint }}</span>
        </span>
        <div class="note-editor-foot-actions">
          <el-button v-if="noteSaveState === 'error'" size="small" @click="flushSave">重试保存</el-button>
          <el-button size="small" type="primary" :loading="closing" @click="handleDone">关闭</el-button>
        </div>
      </footer>
    </div>
  </el-dialog>
</template>

<script setup>
import { ref, reactive, computed, watch, nextTick, onBeforeUnmount } from 'vue'
import { ElDialog, ElButton, ElIcon } from 'element-plus'
import { Close } from '@element-plus/icons-vue'
import {
  notes,
  noteSaveState,
  noteSaveError,
  flushSave,
  sortTodos,
  addTodo,
  updateTodo,
  toggleTodoDone,
  toggleTodoPin,
  archiveTodo,
  unarchiveTodo,
  removeTodo,
  reorderTodo,
  todoProgress,
  formatTodoDisplayTime,
  sortLogs,
  addLog,
  removeLog,
  setNoteKind,
  PROJECT_STATUS,
} from '@/composables/useNotes'

const props = defineProps({
  modelValue: { type: Boolean, default: false },
  note: { type: Object, default: null },
})

const emit = defineEmits(['update:modelValue', 'patch', 'close'])

const form = ref(null)
const titleInputRef = ref(null)
const bodyRef = ref(null)
const bodyExpanded = ref(false)
const bodyHeight = ref(80)
let bodyObserver
function measureBody() {
  const el = bodyRef.value
  if (!el) return
  const previous = el.style.height
  el.style.height = '0px'
  bodyHeight.value = Math.max(80, el.scrollHeight)
  el.style.height = previous
}
watch(bodyRef, el => {
  bodyObserver?.disconnect()
  if (!el) return
  let width = -1
  bodyObserver = new ResizeObserver(entries => {
    const nextWidth = entries[0].contentRect.width
    if (nextWidth !== width) { width = nextWidth; measureBody() }
  })
  bodyObserver.observe(el)
  measureBody()
}, { flush: 'post' })
watch(() => form.value?.content, () => nextTick(measureBody))
onBeforeUnmount(() => bodyObserver?.disconnect())
const editInputRef = ref(null)
const nextStepRef = ref(null)
const keyRef = ref(null)
const pathRef = ref(null)
const newLogText = ref('')
const showAllLogs = ref(false)
const LOG_PREVIEW = 8
const FORM_FIELDS = ['title', 'content', 'pinned', 'kind', 'status', 'nextStep', 'key', 'path']
const closing = ref(false)
const todoTab = ref('active')
const newTodoText = ref('')
const editingId = ref(null)
const editingText = ref('')
const todoDragId = ref(null)
const todoDropTarget = ref(null)
const todoDropEdge = ref(null)

let suppressDirty = false

const noteId = computed(() => form.value?.id || props.note?.id || null)

const liveNote = computed(() => {
  const id = noteId.value
  if (!id) return null
  return notes.value.find((n) => n.id === id) || props.note
})

const isReadonly = computed(() => !!liveNote.value?.deletedAt)

const activeTodos = computed(() => sortTodos(liveNote.value?.todos || [], { archived: false }))
const archivedTodos = computed(() => sortTodos(liveNote.value?.todos || [], { archived: true }))
const todoStats = computed(() => todoProgress(liveNote.value))
const logs = computed(() => sortLogs(liveNote.value?.log))
const visibleLogs = computed(() => (showAllLogs.value ? logs.value : logs.value.slice(0, LOG_PREVIEW)))
const todoProgressPct = computed(() =>
  todoStats.value.total ? Math.round((todoStats.value.done / todoStats.value.total) * 100) : 0
)

watch(
  () => props.modelValue,
  (open) => {
    if (open && props.note) {
      suppressDirty = true
      bodyExpanded.value = false
      todoTab.value = 'active'
      newTodoText.value = ''
      editingId.value = null
      editingText.value = ''
      newLogText.value = ''
      showAllLogs.value = false
      form.value = reactive({ id: props.note.id, ...pickForm(props.note) })
      lastSynced = pickForm(props.note)
      nextTick(() => {
        suppressDirty = false
        if (isReadonly.value) return
        if (!form.value.title) {
          bodyRef.value?.focus()
        } else {
          titleInputRef.value?.focus()
        }
      })
    } else {
      form.value = null
      editingId.value = null
    }
  }
)

function pickForm(n) {
  return {
    title: n?.title || '',
    content: n?.content || '',
    pinned: !!n?.pinned,
    kind: n?.kind === 'project' ? 'project' : 'note',
    status: n?.status || (n?.kind === 'project' ? 'active' : ''),
    nextStep: n?.nextStep || '',
    key: n?.key || '',
    path: n?.path || '',
  }
}

/** 上次与 liveNote 对齐时的字段值：用于区分「用户改了」与「AI 改了」 */
let lastSynced = null

watch(
  () => form.value,
  () => {
    if (!form.value || suppressDirty || isReadonly.value) return
    // 只提交用户真正改动的字段，避免把 AI 刚写入的其它字段覆盖回旧值
    const patch = {}
    for (const f of FORM_FIELDS) {
      if (lastSynced && form.value[f] !== lastSynced[f]) patch[f] = form.value[f]
    }
    if (!Object.keys(patch).length) return
    Object.assign(lastSynced, patch)
    emit('patch', form.value.id, patch)
  },
  { deep: true, flush: 'sync' }
)

// AI（MCP）修改了正在编辑的便签：未被用户聚焦编辑的字段直接跟随
const fieldEls = { title: titleInputRef, content: bodyRef, nextStep: nextStepRef, key: keyRef, path: pathRef }
watch(liveNote, (n) => {
  if (!form.value || !n || !lastSynced) return
  const live = pickForm(n)
  const updates = {}
  for (const f of FORM_FIELDS) {
    if (live[f] === lastSynced[f]) continue
    const el = fieldEls[f]?.value
    // 用户正在该输入框里编辑时以用户为准，下次输入会把用户的值提交上去
    if (!(el && document.activeElement === el)) updates[f] = live[f]
  }
  if (!Object.keys(updates).length) return
  suppressDirty = true
  Object.assign(form.value, updates)
  Object.assign(lastSynced, updates)
  nextTick(() => { suppressDirty = false })
})

function toggleKind() {
  if (!form.value || isReadonly.value) return
  const next = form.value.kind === 'project' ? 'note' : 'project'
  suppressDirty = true
  setNoteKind(form.value.id, next)
  const n = notes.value.find((x) => x.id === form.value.id)
  Object.assign(form.value, { kind: next, status: n?.status || form.value.status })
  Object.assign(lastSynced, { kind: next, status: n?.status || form.value.status })
  nextTick(() => { suppressDirty = false })
}

function onAddLog() {
  if (isReadonly.value || !noteId.value) return
  if (addLog(noteId.value, newLogText.value)) newLogText.value = ''
}

// AI 常写「[高] 标题 — 细节」：拆成优先级标签 + 标题 + 细节两行显示
const PRIO_RE = /^\s*[[【(（]\s*(高|中|低|P[0-3])\s*[\]】)）]\s*/i
const DETAIL_SEP = /\s+(?:—{1,2}|–|--)\s+/
const PRIO_LEVEL = { 高: 'high', P0: 'high', P1: 'high', 中: 'mid', P2: 'mid', 低: 'low', P3: 'low' }
const partsCache = new Map()
function todoParts(t) {
  const text = t?.text || ''
  let hit = partsCache.get(text)
  if (hit) return hit
  let rest = text
  let prio = ''
  const m = rest.match(PRIO_RE)
  if (m) { prio = m[1].toUpperCase(); rest = rest.slice(m[0].length) }
  const sep = rest.match(DETAIL_SEP)
  const title = sep ? rest.slice(0, sep.index) : rest
  const detail = sep ? rest.slice(sep.index + sep[0].length) : ''
  hit = { prio, level: PRIO_LEVEL[prio] || '', title: title.trim(), detail: detail.trim() }
  if (partsCache.size > 500) partsCache.clear()
  partsCache.set(text, hit)
  return hit
}

function pad2(n) { return n < 10 ? `0${n}` : `${n}` }
function formatLogTime(ts) {
  const d = new Date(ts)
  const now = new Date()
  const date = d.getFullYear() === now.getFullYear()
    ? `${pad2(d.getMonth() + 1)}/${pad2(d.getDate())}`
    : `${d.getFullYear()}/${pad2(d.getMonth() + 1)}/${pad2(d.getDate())}`
  return `${date} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`
}

const chars = computed(() => (form.value?.content || '').length)
const lines = computed(() => (form.value?.content ? form.value.content.split('\n').length : 0))

const savedHint = computed(() => ({ pending: '等待保存…', saving: '保存中…', saved: '已自动保存', error: '保存失败 · 请重试' })[noteSaveState.value])

function onAddTodo() {
  if (isReadonly.value) return
  const text = newTodoText.value.trim()
  if (!text || !noteId.value) return
  addTodo(noteId.value, text)
  newTodoText.value = ''
}

function onToggleDone(t) {
  if (isReadonly.value || !noteId.value) return
  toggleTodoDone(noteId.value, t.id)
}

function onTogglePin(t) {
  if (isReadonly.value || !noteId.value) return
  toggleTodoPin(noteId.value, t.id)
}

function onArchive(t) {
  if (isReadonly.value || !noteId.value) return
  if (editingId.value === t.id) cancelEdit()
  archiveTodo(noteId.value, t.id)
}

function onUnarchive(t) {
  if (isReadonly.value || !noteId.value) return
  unarchiveTodo(noteId.value, t.id)
  todoTab.value = 'active'
}

function onRemove(t) {
  if (isReadonly.value || !noteId.value) return
  if (editingId.value === t.id) cancelEdit()
  removeTodo(noteId.value, t.id)
}

function startEdit(t) {
  if (isReadonly.value || t.archived) return
  editingId.value = t.id
  editingText.value = t.text || ''
  nextTick(() => {
    const el = Array.isArray(editInputRef.value) ? editInputRef.value[0] : editInputRef.value
    el?.focus?.()
    el?.select?.()
  })
}

function cancelEdit() {
  editingId.value = null
  editingText.value = ''
}

function commitEdit(t) {
  if (isReadonly.value || editingId.value !== t.id) return
  const text = editingText.value.trim()
  if (text !== (t.text || '')) {
    updateTodo(noteId.value, t.id, { text })
  }
  cancelEdit()
}

function onTodoDragStart(event, t) {
  if (isReadonly.value || t.done) return
  todoDragId.value = t.id
  todoDropTarget.value = null
  todoDropEdge.value = null
  try {
    event.dataTransfer?.setData('text/plain', t.id)
    event.dataTransfer.effectAllowed = 'move'
  } catch (e) { /* ignore */ }
}

function onTodoDragEnd() {
  todoDragId.value = null
  todoDropTarget.value = null
  todoDropEdge.value = null
}

function onTodoDragOver(event, t) {
  if (isReadonly.value || !todoDragId.value || todoDragId.value === t.id || t.done) return
  event.dataTransfer && (event.dataTransfer.dropEffect = 'move')
  const rect = event.currentTarget.getBoundingClientRect()
  const offset = event.clientY - rect.top
  todoDropTarget.value = t.id
  todoDropEdge.value = offset < rect.height / 2 ? 'before' : 'after'
}

function onTodoDragLeave() {
  todoDropTarget.value = null
  todoDropEdge.value = null
}

function onTodoDrop(t) {
  if (isReadonly.value) return
  const dragId = todoDragId.value
  const edge = todoDropEdge.value || 'after'
  todoDragId.value = null
  todoDropTarget.value = null
  todoDropEdge.value = null
  if (!dragId || dragId === t.id || !noteId.value || t.done) return
  reorderTodo(noteId.value, dragId, t.id, edge === 'before')
}

function onTodoListDrop(event) {
  if (isReadonly.value) return
  if (event.target !== event.currentTarget) return
  const dragId = todoDragId.value
  todoDragId.value = null
  todoDropTarget.value = null
  todoDropEdge.value = null
  if (!dragId || !noteId.value) return
  const list = activeTodos.value.filter((t) => !t.done)
  if (!list.length) return
  const last = list[list.length - 1]
  if (last.id === dragId) return
  reorderTodo(noteId.value, dragId, last.id, false)
}

async function handleDone() {
  if (closing.value) return
  closing.value = true
  try {
    const editedTodo = activeTodos.value.find(todo => todo.id === editingId.value)
    if (editedTodo) commitEdit(editedTodo)
    if (isReadonly.value || await flushSave()) emit('update:modelValue', false)
  } finally { closing.value = false }
}

function onDialogClose() {
  emit('close')
}

defineExpose({ focusBody: () => bodyRef.value?.focus(), close: handleDone })
</script>
