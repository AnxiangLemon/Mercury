<template>
  <article
    class="note-card"
    :class="{
      'is-pinned': note.pinned,
      'is-list': layout === 'list',
      'is-dragging': isDragging,
      'is-drop-before': dropEdge === 'before',
      'is-drop-after': dropEdge === 'after',
    }"
    :draggable="draggable"
    tabindex="0"
    role="button"
    :aria-label="note.title || '无标题便签'"
    @click="emit('open', note)"
    @keyup.enter.self="emit('open', note)"
    @keydown.space.self.prevent="emit('open', note)"
    @contextmenu.prevent="openMenu"
    @dragstart="onDragStart"
    @dragend="onDragEnd"
    @dragover.prevent="onDragOver"
    @dragleave="onDragLeave"
    @drop.prevent="onDrop"
  >
    <header class="note-card-header">
      <span
        class="note-card-title"
        :class="{ 'is-empty': !note.title }"
        :title="note.title || '无标题'"><NotePreviewText :text="note.title || '无标题'" :query="query" :limit="200" :links="false" /></span>
      <div class="note-card-actions" @click.stop>
        <button
          v-if="!isTrash"
          type="button"
          class="note-card-icon-btn"
          :class="{ 'is-active': note.pinned }"
          :title="note.pinned ? '取消置顶' : '置顶'"
          @click="emit('toggle-pin', note)"
        >
          <svg class="note-pin-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M16 12V4h1V2H7v2h1v8l-2 2v2h5.2V22h1.6v-6H18v-2l-2-2z" />
          </svg>
        </button>
        <button
          type="button"
          class="note-card-icon-btn"
          title="更多"
          aria-label="便签更多操作"
          @click="openMenu($event)"
        ><el-icon><MoreFilled /></el-icon></button>
      </div>
    </header>

    <div class="note-card-preview">
      <div v-if="isProject" class="note-card-project">
        <span class="note-status-chip" :data-status="note.status">{{ projectStatusLabel(note.status) || '项目' }}</span>
        <span v-if="note.nextStep" class="note-card-next" :title="`下一步：${note.nextStep}`"><span class="note-card-next-label">下一步 </span>{{ note.nextStep }}</span>
        <span v-else-if="lastLog" class="note-card-next" :title="lastLog.text"><span class="note-card-next-label">最近 </span>{{ lastLog.text }}</span>
      </div>
      <div v-if="showExcerpt" class="note-card-body" :class="{ 'is-empty': excerpt === '暂无内容', 'has-todos': showTodos }">
        <NotePreviewText :text="excerpt" :query="query" :limit="layout === 'list' ? 180 : 240" />
      </div>
      <div v-if="showTodos" class="note-card-todos">
        <label v-for="t in cardTodos" :key="t.id" class="note-card-todo" @click.stop @keydown.stop @keyup.stop>
          <input type="checkbox" class="note-todo-checkbox" :checked="t.done" :disabled="isTrash" :aria-label="`完成待办：${t.text}`" @change="emit('toggle-todo', note.id, t.id)" />
          <span class="note-card-todo-text" :title="t.text"><NotePreviewText :text="t.text || '（空）'" :query="query" :limit="500" :links="false" /></span>
        </label>
        <span v-if="todoHiddenCount > 0" class="note-card-todo-more">还有 {{ todoHiddenCount }} 项</span>
      </div>
    </div>

    <footer class="note-card-footer">
      <span v-if="todoTotal > 0" class="note-card-meta" :class="{ 'is-complete': todoDone === todoTotal }">{{ todoDone === todoTotal ? '全部完成' : `剩余 ${todoTotal - todoDone} 项` }}</span>
      <span v-if="linkCount > 0" class="note-card-meta">{{ linkCount }} 链接</span>
      <time class="note-card-time" :datetime="timeIso" :title="fullTime">{{ formattedTime }}</time>
    </footer>

    <ContextMenu ref="menuRef" :menu-items="menuItems" @select="onMenuSelect" />
  </article>
</template>

<script setup>
import { ref, computed } from 'vue'
import { MoreFilled } from '@element-plus/icons-vue'
import ContextMenu from '../ContextMenu.vue'
import NotePreviewText from './NotePreviewText.vue'
import { normalizeNotePreview, notePreviewSource } from '@/utils/notePreview'
import { sortTodos, projectStatusLabel, latestLog } from '@/composables/useNotes'

const props = defineProps({
  note: { type: Object, required: true },
  draggable: { type: Boolean, default: true },
  isTrash: { type: Boolean, default: false },
  query: { type: String, default: '' },
  layout: { type: String, default: 'grid' },
})

const emit = defineEmits([
  'open',
  'toggle-pin',
  'toggle-todo',
  'delete',
  'restore',
  'purge',
  'copy-text',
  'drag-start',
  'drag-end',
  'drop-on',
])

const menuRef = ref(null)
const isDragging = ref(false)
const dropEdge = ref(null)

const isProject = computed(() => props.note.kind === 'project')
const lastLog = computed(() => latestLog(props.note))

const URL_RE = /\bhttps?:\/\/[^\s<>"']+/g
const excerpt = computed(() => notePreviewSource(props.note, props.query))
const showTodos = computed(() => props.layout !== 'list' && !props.query.trim() && cardTodos.value.length > 0)
const showExcerpt = computed(() => props.layout === 'list' || !!props.query.trim() || !!normalizeNotePreview(props.note.content) || !cardTodos.value.length)

const linkCount = computed(() => {
  const text = props.note.content || ''
  if (!text) return 0
  return (text.match(new RegExp(URL_RE.source, 'g')) || []).length
})

const todoTotal = computed(() => (props.note.todos || []).filter((t) => !t.archived).length)
const todoDone = computed(() => (props.note.todos || []).filter((t) => !t.archived && t.done).length)

const cardTodoLimit = computed(() => (normalizeNotePreview(props.note.content) || isProject.value) ? 2 : 3)
const cardTodos = computed(() =>
  sortTodos(props.note.todos || [], { archived: false }).filter((t) => !t.done).slice(0, cardTodoLimit.value)
)
const todoHiddenCount = computed(() =>
  Math.max(0, (props.note.todos || []).filter((t) => !t.archived && !t.done).length - cardTodoLimit.value)
)

function pad2(n) {
  return n < 10 ? `0${n}` : `${n}`
}

const formattedTime = computed(() => {
  const ts = props.note.updatedAt || props.note.createdAt || Date.now()
  const d = new Date(ts)
  const now = new Date()
  const sameYear = d.getFullYear() === now.getFullYear()
  const date = sameYear
    ? `${pad2(d.getMonth() + 1)}/${pad2(d.getDate())}`
    : `${d.getFullYear()}/${pad2(d.getMonth() + 1)}/${pad2(d.getDate())}`
  return `${date} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`
})

const timeIso = computed(() => new Date(props.note.updatedAt || props.note.createdAt).toISOString())
const fullTime = computed(() => `更新于 ${new Date(props.note.updatedAt || props.note.createdAt).toLocaleString()}`)

const menuItems = computed(() => {
  const items = []
  if (props.isTrash) {
    items.push({ label: '还原', action: 'restore' })
    items.push({ divider: true })
    items.push({ label: '彻底删除', action: 'purge' })
    return items
  }
  items.push({ label: '编辑', action: 'open' })
  items.push({ label: '复制全文', action: 'copy-text' })
  items.push({ divider: true })
  items.push({ label: props.note.pinned ? '取消置顶' : '置顶', action: 'toggle-pin' })
  items.push({ divider: true })
  items.push({ label: '移入回收站', action: 'delete' })
  return items
})

function openMenu(event) {
  menuRef.value?.open(event)
}

function onMenuSelect(action) {
  switch (action) {
    case 'open': emit('open', props.note); break
    case 'copy-text': emit('copy-text', props.note); break
    case 'toggle-pin': emit('toggle-pin', props.note); break
    case 'delete': emit('delete', props.note); break
    case 'restore': emit('restore', props.note); break
    case 'purge': emit('purge', props.note); break
  }
}

function onDragStart(event) {
  if (!props.draggable) return
  isDragging.value = true
  try {
    event.dataTransfer?.setData('text/note-id', props.note.id)
    event.dataTransfer.effectAllowed = 'move'
  } catch (e) { /* ignore */ }
  emit('drag-start', props.note)
}

function onDragEnd() {
  isDragging.value = false
  dropEdge.value = null
  emit('drag-end', props.note)
}

function onDragOver(event) {
  if (!props.draggable) return
  event.dataTransfer && (event.dataTransfer.dropEffect = 'move')
  const rect = event.currentTarget.getBoundingClientRect()
  const offset = props.layout === 'list' ? event.clientY - rect.top : event.clientX - rect.left
  const size = props.layout === 'list' ? rect.height : rect.width
  dropEdge.value = offset < size / 2 ? 'before' : 'after'
}

function onDragLeave() {
  dropEdge.value = null
}

function onDrop(event) {
  const dragId = event.dataTransfer?.getData('text/note-id')
  const edge = dropEdge.value || 'after'
  dropEdge.value = null
  if (!dragId || dragId === props.note.id) return
  emit('drop-on', { dragId, targetId: props.note.id, before: edge === 'before' })
}
</script>
