<template>
  <div class="note-page" :class="{ 'is-list-view': layout === 'list' }">
    <!-- 工具栏 -->
    <div class="note-toolbar">
      <ModuleSubNav keyboard-navigation
        :model-value="filter.view"
        :items="noteViewItems"
        variant="segmented"
        aria-label="便签视图"
        @update:model-value="setView"
      >
        <template #item-suffix="{ item }">
          <span class="note-view-count">{{ item.key === NOTE_VIEW.ACTIVE ? counts.active : item.key === NOTE_VIEW.PROJECTS ? counts.projects : counts.trash }}</span>
        </template>
      </ModuleSubNav>

      <span class="note-toolbar-spacer" />
      <el-button v-if="ready && noteSaveState === 'error'" size="small" type="danger" plain :title="noteSaveError" @click="flushSave">保存失败 · 重试</el-button>
      <el-input v-model="search" class="note-search" placeholder="搜索标题、正文、待办、进度" :prefix-icon="Search" clearable aria-label="搜索便签" />
      <div class="note-layout-switch" aria-label="便签布局">
        <button type="button" :aria-pressed="layout === 'grid'" title="卡片视图" @click="setLayout('grid')"><el-icon><Grid /></el-icon></button>
        <button type="button" :aria-pressed="layout === 'list'" title="列表视图" @click="setLayout('list')"><el-icon><List /></el-icon></button>
      </div>

      <button
        v-if="isTrash && counts.trash > 0"
        type="button"
        class="note-toolbar-btn note-toolbar-btn--danger"
        @click="onEmptyTrash"
      >
        清空回收站
      </button>
      <button
        v-if="!isTrash"
        type="button"
        class="note-toolbar-btn note-toolbar-btn--primary"
        :disabled="!ready"
        @click="onNewNote"
      >
        <el-icon><Plus /></el-icon>{{ isProjects ? '新建项目' : '新建便签' }}
      </button>
    </div>

    <!-- 内容区 -->
    <div class="note-scroll">
      <template v-if="!ready">
        <EmptyState v-if="noteSaveError" title="便签读取失败" :hint="noteSaveError" size="page">
          <template #actions><el-button @click="initNotes">重新读取</el-button></template>
        </EmptyState>
        <EmptyState v-else title="正在加载便签…" hint="请稍候" icon="…" size="page" />
      </template>
      <template v-else-if="pinnedList.length === 0 && normalList.length === 0">
        <EmptyState
          :title="search.trim() ? '没有匹配的便签' : isTrash ? '回收站是空的' : isProjects ? '还没有项目' : '还没有便签'"
          :hint="search.trim() ? '试试标题、正文或待办中的其他关键词' : isTrash ? '可还原或彻底删除，不会自动清除' : isProjects ? '每个项目一张便签：记录状态、下一步、待办和进度日志；AI 可通过 MCP 读取和更新' : '按 Ctrl+N 新建第一条便签，内容会自动保存'"
          :icon="isTrash ? '⌫' : '＋'"
          size="page"
        >
          <template #actions>
            <el-button v-if="search.trim()" size="small" @click="search = ''">清除搜索</el-button>
            <el-button v-else-if="!isTrash" size="small" type="primary" :icon="Plus" @click="onNewNote">{{ isProjects ? '创建第一个项目' : '创建第一条便签' }}</el-button>
          </template>
        </EmptyState>
      </template>
      <template v-else>
        <section v-if="pinnedList.length" class="note-section">
          <div class="note-section-title">
            置顶
            <span class="note-section-count">{{ pinnedList.length }}</span>
          </div>
          <div class="note-grid" @dragover.prevent @drop.prevent="onPinnedGridDrop">
            <NoteCard
              v-for="n in pinnedList"
              :key="n.id"
              :note="n"
              :query="search"
              :layout="layout"
              @toggle-todo="toggleTodoDone"
              @open="openEditor"
              @toggle-pin="(note) => togglePin(note.id)"
              @delete="(note) => deleteWithFeedback(note)"
              @copy-text="onCopyText"
              @drop-on="onDropOn"
            />
          </div>
        </section>

        <section v-if="normalList.length" class="note-section">
          <div v-if="pinnedList.length" class="note-section-title">
            其它
            <span class="note-section-count">{{ normalList.length }}</span>
          </div>
          <div class="note-grid" @dragover.prevent @drop.prevent="onGridDrop">
            <NoteCard
              v-for="n in normalList"
              :key="n.id"
              :note="n"
              :query="search"
              :layout="layout"
              @toggle-todo="toggleTodoDone"
              :is-trash="isTrash"
              :draggable="!isTrash"
              @open="openEditor"
              @toggle-pin="(note) => togglePin(note.id)"
              @delete="(note) => deleteWithFeedback(note)"
              @restore="(note) => restoreWithFeedback(note)"
              @purge="(note) => purgeWithFeedback(note)"
              @copy-text="onCopyText"
              @drop-on="onDropOn"
            />
          </div>
        </section>
      </template>
    </div>

    <!-- 编辑器对话框 -->
    <NoteEditor
      ref="editorRef"
      v-model="editorOpen"
      :note="editingNote"
      @patch="onPatch"
      @close="onEditorClose"
    />
  </div>
</template>

<script setup>
import { ref, computed, onMounted, onActivated, onDeactivated, onBeforeUnmount } from 'vue'
import { Search, Grid, List, Plus } from '@element-plus/icons-vue'
import NoteCard from './note/NoteCard.vue'
import NoteEditor from './note/NoteEditor.vue'
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
import EmptyState from '@/components/ui/EmptyState.vue'
import './note/note.css'
import {
  initNotes,
  flushSave,
  notes,
  ready,
  noteSaveState,
  noteSaveError,
  filter,
  pinnedList as allPinnedList,
  normalList as allNormalList,
  counts,
  NOTE_VIEW,
  createNote,
  updateNote,
  deleteNote,
  restoreNote,
  togglePin,
  toggleTodoDone,
  purgeNote,
  emptyTrash,
  reorderNote,
  reorderPinnedNote,
} from '@/composables/useNotes'

const noteViewItems = [
  { key: NOTE_VIEW.ACTIVE, label: '全部' },
  { key: NOTE_VIEW.PROJECTS, label: '项目' },
  { key: NOTE_VIEW.TRASH, label: '回收站' },
]
import { isPreferencesReady, getPrefSection, patchPrefSection } from '@/utils/preferencesStore'
import { setAppStatus, STATUS_TYPE } from '@/composables/appStatus'
import { toastError, toastWarning, toastSuccess } from '@/utils/notification'
import { confirmDelete } from '@/utils/confirm'
import { hasVisibleDialog } from '@/utils/desktopChrome'
import { copyText } from '@/utils/cryptUtils'
import { useCommandTarget } from '@/composables/useCommandPalette'
import { COMPONENTS } from '@/constants'

const isTrash = computed(() => filter.view === NOTE_VIEW.TRASH)
const isProjects = computed(() => filter.view === NOTE_VIEW.PROJECTS)
const search = ref('')
const layout = ref('grid')
const editorRef = ref(null)
function matchesSearch(note) {
  const query = search.value.trim().toLocaleLowerCase()
  return !query || [note.title, note.content, note.key, note.nextStep, ...(note.todos || []).map(todo => todo.text), ...(note.log || []).map(e => e.text)].join('\n').toLocaleLowerCase().includes(query)
}
const pinnedList = computed(() => allPinnedList.value.filter(matchesSearch))
const normalList = computed(() => allNormalList.value.filter(matchesSearch))
function setLayout(value) {
  layout.value = value
  patchPrefSection('notes', { layout: value })
}

const editorOpen = ref(false)
const editingId = ref(null)
const editingIsFresh = ref(false)
const editingNote = computed(() => (editingId.value ? findNote(editingId.value) : null))

function findNote(id) {
  return notes.value.find((n) => n.id === id) || null
}

function openEditor(note, { fresh = false } = {}) {
  editingId.value = note.id
  editingIsFresh.value = fresh
  editorOpen.value = true
}

useCommandTarget(COMPONENTS.NOTE, async ({ id }) => {
  await initNotes()
  if (editorOpen.value) await editorRef.value?.close()
  const note = findNote(id)
  if (note) openEditor(note)
})

function onNewNote() {
  if (!ready.value) return
  if (isTrash.value) {
    filter.view = NOTE_VIEW.ACTIVE
    onViewChange()
  }
  const note = isProjects.value ? createNote({ kind: 'project', status: 'active' }) : createNote()
  openEditor(note, { fresh: true })
}

function onEditorClose() {
  if (editingIsFresh.value && editingId.value) {
    const n = findNote(editingId.value)
    const hasTodos = Array.isArray(n?.todos) && n.todos.length > 0
    const hasProjectInfo = !!(n?.nextStep?.trim() || n?.key?.trim() || n?.path?.trim() || n?.log?.length)
    if (n && !n.title?.trim() && !n.content?.trim() && !hasTodos && !hasProjectInfo) {
      purgeNote(n.id)
    } else if (n && !n.deletedAt) {
      toastSuccess(n.kind === 'project' ? '已新建项目' : '已新建便签')
    }
  }
  editingIsFresh.value = false
}

function onPatch(id, patch) {
  updateNote(id, patch)
}

async function deleteWithFeedback(note) {
  if (!note) return
  if (isTrash.value) {
    await purgeWithFeedback(note)
    return
  }
  deleteNote(note.id)
  setAppStatus({ message: '已移入回收站', type: STATUS_TYPE.INFO })
}

async function restoreWithFeedback(note) {
  if (!note) return
  restoreNote(note.id)
  setAppStatus({ message: '已还原', type: STATUS_TYPE.SUCCESS })
}

async function purgeWithFeedback(note) {
  if (!note) return
  try {
    await confirmDelete('彻底删除该便签后将无法恢复，是否继续？', '彻底删除')
  } catch {
    return
  }
  purgeNote(note.id)
  setAppStatus({ message: '已彻底删除', type: STATUS_TYPE.INFO })
}

async function onEmptyTrash() {
  try {
    await confirmDelete(`回收站中有 ${counts.value.trash} 条便签，清空后无法恢复。`, '清空回收站')
  } catch {
    return
  }
  const n = emptyTrash()
  setAppStatus({ message: `已清空 ${n} 条便签`, type: STATUS_TYPE.SUCCESS })
}

async function onCopyText(note) {
  const text = [note.title, note.content].filter(Boolean).join('\n')
  if (!text) {
    toastWarning('便签内容为空')
    return
  }
  if (await copyText(text)) toastSuccess('已复制到剪贴板')
  else toastError('复制失败')
}

function onDropOn(payload) {
  if (!payload?.dragId || !payload?.targetId) return
  if (isTrash.value) return
  const drag = findNote(payload.dragId)
  if (!drag) return
  if (drag.pinned) {
    reorderPinnedNote(payload.dragId, payload.targetId, !!payload.before)
  } else {
    reorderNote(payload.dragId, payload.targetId, !!payload.before)
  }
}

function onGridDrop(event) {
  if (isTrash.value) return
  // 只处理投放到网格空白处；投到卡片上由卡片自身的 drop 处理，避免重复排序
  if (event.target !== event.currentTarget) return
  const dragId = event.dataTransfer?.getData('text/note-id')
  if (!dragId) return
  const drag = findNote(dragId)
  if (drag?.pinned) return
  const list = normalList.value
  if (!list.length) return
  const last = list[list.length - 1]
  if (last.id === dragId) return
  reorderNote(dragId, last.id, false)
}

function onPinnedGridDrop(event) {
  if (isTrash.value) return
  // 只处理投放到网格空白处；投到卡片上由卡片自身的 drop 处理，避免重复排序
  if (event.target !== event.currentTarget) return
  const dragId = event.dataTransfer?.getData('text/note-id')
  if (!dragId) return
  const drag = findNote(dragId)
  if (!drag?.pinned) return
  const list = pinnedList.value
  if (!list.length) return
  const last = list[list.length - 1]
  if (last.id === dragId) return
  reorderPinnedNote(dragId, last.id, false)
}

function onViewChange() {
  if (!isPreferencesReady()) return
  patchPrefSection('notes', { view: filter.view })
}

function setView(view) {
  if (filter.view === view) return
  filter.view = view
  onViewChange()
}

function applyPrefsFromStore() {
  if (!isPreferencesReady()) return
  const s = getPrefSection('notes') || {}
  layout.value = s.layout === 'list' ? 'list' : 'grid'
  if (Object.values(NOTE_VIEW).includes(s.view)) {
    filter.view = s.view
  }
}

function onKeyDown(e) {
  if (editorOpen.value) {
    if (e.key === 'Escape' && !e.isComposing && !e.target?.classList?.contains('note-todo-edit')) {
      void editorRef.value?.close()
      e.preventDefault()
    }
    return
  }
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'n') {
    e.preventDefault()
    if (!e.repeat && !e.isComposing && !hasVisibleDialog()) onNewNote()
  }
}

let listening = false
function bindKeys() {
  if (listening) return
  window.addEventListener('keydown', onKeyDown, true)
  listening = true
}
function unbindKeys() {
  if (!listening) return
  window.removeEventListener('keydown', onKeyDown, true)
  listening = false
}

onMounted(async () => {
  await initNotes()
  applyPrefsFromStore()
  bindKeys()
})

onActivated(() => {
  applyPrefsFromStore()
  bindKeys()
})

onDeactivated(() => {
  unbindKeys()
  void flushSave()
})

onBeforeUnmount(() => {
  unbindKeys()
  void flushSave()
})
</script>
