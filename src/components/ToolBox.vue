<template>
  <div class="tool-container">
    <div class="tool-scroll">
      <div class="toolbox-toolbar">
        <el-input v-model="searchQuery" placeholder="搜索工具" clearable class="search-box" :prefix-icon="Search" />
        <el-button class="tool-icon-button" text :icon="FolderAdd" title="新建分组与工具" aria-label="新建分组与工具" @click="openAddDialog('')" />
        <el-button class="tool-icon-button" text :icon="Plus" title="添加工具" aria-label="添加工具" @click="openAddDialog(DEFAULT_GROUP)" />
      </div>
      <p v-if="searchQuery.trim() && !displayCategories.length" class="toolbox-no-results">没有匹配的工具，试试其他关键词。</p>

      <div v-if="favoriteTools.length || recentTools.length" class="quick-panel">
        <section v-if="favoriteTools.length" class="quick-block">
          <h3 class="quick-title">收藏</h3>
          <div class="tool-grid">
            <el-button
              v-for="item in favoriteTools"
              :key="item.id"
              class="func-btn"
              :class="{ 'tool-link': item.btn.isLink }"
              :title="`${item.btn.label}\n${item.btn.path}`"
              @click="runTool(item)"
              @contextmenu.prevent="openContextMenu($event, item.btn, item.category)"
            >
              <ToolIcon :path="item.btn.path" :is-link="item.btn.isLink" />
              <span class="tool-label">{{ item.btn.label }}</span>
              <el-icon class="tool-favorite-mark" aria-hidden="true"><StarFilled /></el-icon>
            </el-button>
          </div>
        </section>

        <section v-if="recentTools.length" class="quick-block">
          <h3 class="quick-title">最近使用</h3>
          <div class="tool-grid">
            <el-button
              v-for="item in recentTools"
              :key="item.id"
              class="func-btn"
              :class="{ 'tool-link': item.btn.isLink }"
              :title="`${item.btn.label}\n${item.btn.path}`"
              @click="runTool(item)"
              @contextmenu.prevent="openContextMenu($event, item.btn, item.category, true)"
            >
              <ToolIcon :path="item.btn.path" :is-link="item.btn.isLink" />
              <span class="tool-label">{{ item.btn.label }}</span>
            </el-button>
          </div>
        </section>
      </div>

      <div v-for="(category, index) in displayCategories" :key="index" class="category-group"
        data-file-drop-target :data-category-name="category.groupName">
        <div class="category-title">
          <template v-if="editingGroup === category.groupName">
            <el-input v-model="newGroupName" class="group-edit-input" :ref="el => groupInputRef = el"
              @keyup.enter="saveGroupEdit(category)" @keydown.esc="cancelGroupEdit" aria-label="分组名称" @blur="cancelGroupEdit" />
          </template>
          <template v-else>
            <h2 @dblclick="startGroupEdit(category)">{{ category.groupName }}</h2>
            <div class="category-actions">
              <el-button class="tool-icon-button" size="small" text :icon="EditPen" @click="startGroupEdit(category)" title="重命名分组" aria-label="重命名分组" />
              <el-button class="tool-icon-button" size="small" text :icon="Plus" title="添加工具" aria-label="添加工具" @click="openAddDialog(category.groupName)" />
            </div>
          </template>
        </div>

        <p v-if="!category.buttons?.length" class="drop-hint">点击 + 或将文件拖到这里</p>
        <div v-else class="tool-grid">
          <el-button
            v-for="(btn, btnIndex) in category.buttons"
            :key="btnIndex"
            class="func-btn"
            :class="{ 'tool-link': btn.isLink }"
            :title="`${btn.label}\n${btn.path}`"
            @click="handleAction(btn, category.groupName)"
            @contextmenu.prevent="openContextMenu($event, btn, category)"
          >
            <ToolIcon :path="btn.path" :is-link="btn.isLink" />
            <span class="tool-label">{{ btn.label }}</span>
            <el-icon v-if="isFavorite(category.groupName, btn.label, favoriteIds)" class="tool-favorite-mark" aria-hidden="true"><StarFilled /></el-icon>
            <el-tag v-if="btn.tag" size="small" effect="plain" :type="btn.tagType || 'info'" :title="btn.tag" class="btn-tag">
              {{ btn.tag }}
            </el-tag>
          </el-button>
        </div>
      </div>

      <ContextMenu ref="contextMenuRef" :menu-items="contextMenuItems" @select="handleMenuSelect" />
      <EditDialog :modelValue="editDialogVisible" :form="editForm" :categories="categories" :title="selectedButton ? '编辑工具' : '添加工具 / 新建分组'" :saving="savingTool"
        :errors="pendingEdit.errors" @update:modelValue="editDialogVisible = $event" @save="saveEdit" />
    </div>
  </div>
</template>

<script setup>
import { ref, onActivated, onMounted, reactive, computed, nextTick } from 'vue'
import { confirmDelete } from '@/utils/confirm'
import * as Native from '../desktop/api.js'
import { useFileDrop } from './hooks/useFileDrop'
import ContextMenu from './ContextMenu.vue'
import EditDialog from './EditDialog.vue'
import ToolIcon from './ToolIcon.vue'
import { showNotification, toastError, toastWarning } from '@/utils/notification'
import { Search, Plus, FolderAdd, EditPen, StarFilled } from '@element-plus/icons-vue'
import { Browser } from '../desktop/runtime.js'
import { copyText } from '@/utils/cryptUtils'
import { runTool as openTool } from '@/utils/runTool'
import {
  loadFavoriteIds,
  toggleFavorite,
  isFavorite,
  loadRecents,
  removeRecent,
  removeFavorite,
  resolveToolList,
} from '@/composables/useToolRecents'

const DEFAULT_GROUP = '默认配置'
const emptyDefaultCategory = () => ({ groupName: DEFAULT_GROUP, buttons: [] })

const normalizeCategory = (category) => ({
  ...category,
  buttons: Array.isArray(category?.buttons) ? category.buttons : [],
})

const categories = ref([])

const contextMenuRef = ref(null)
const selectedButton = ref(null)
const selectedCategory = ref(null)
const menuFromRecents = ref(false)

const searchQuery = ref('')

const favoriteIds = ref(loadFavoriteIds())
const recents = ref(loadRecents())

const favoriteTools = computed(() => {
  const entries = [...favoriteIds.value].map((id) => {
    const sep = id.indexOf('::')
    return {
      groupName: id.slice(0, sep),
      label: id.slice(sep + 2),
    }
  })
  return resolveToolList(categories.value, entries, favoriteIds.value)
})

const recentTools = computed(() =>
  resolveToolList(categories.value, recents.value, favoriteIds.value)
)

const editDialogVisible = ref(false)
const savingTool = ref(false)
const editForm = reactive({
  label: '',
  path: '',
  isLink: false,
  groupName: '',
})

const editingGroup = ref('')
const newGroupName = ref('')
const groupInputRef = ref(null)
const startGroupEdit = (category) => {
  editingGroup.value = category.groupName
  newGroupName.value = category.groupName
  nextTick(() => groupInputRef.value?.focus())
}
const saveGroupEdit = async (category) => {
  const name = newGroupName.value.trim()
  if (!name || name === category.groupName) { editingGroup.value = ''; return }
  try {
    await Native.RenameCategory(category.groupName, name)
    for (const button of category.buttons) {
      const favorite = isFavorite(category.groupName, button.label, favoriteIds.value)
      favoriteIds.value = removeFavorite(category.groupName, button.label)
      recents.value = removeRecent(category.groupName, button.label)
      if (favorite) favoriteIds.value = toggleFavorite(name, button.label)
    }
    editingGroup.value = ''
    await fetchCategories()
    showNotification({ message: '分组名已更新', type: 'success' })
  } catch (err) { toastError(String(err)) }
}
const cancelGroupEdit = () => { editingGroup.value = '' }

const filteredCategories = computed(() => {
  const query = searchQuery.value.trim()
  const source = categories.value.map(normalizeCategory)
  if (!query) return source
  return source
    .map((category) => ({
      ...category,
      buttons: category.buttons.filter((btn) =>
        btn.label.toLowerCase().includes(query.toLowerCase())
      ),
    }))
    .filter((category) => category.buttons.length > 0)
})

const displayCategories = computed(() => {
  const query = searchQuery.value.trim()
  const list = filteredCategories.value
  if (list.length) return list
  if (!categories.value.length) return [emptyDefaultCategory()]
  if (query) return []
  return categories.value.map(normalizeCategory)
})

const contextMenuItems = computed(() => {
  const items = [
    { label: '编辑', action: 'edit' },
    { label: '删除', action: 'delete' },
    { label: '复制路径', action: 'copyPath' },
    { label: '打开目录', action: 'openPath' },
  ]
  if (selectedButton.value && selectedCategory.value) {
    const fav = isFavorite(
      selectedCategory.value.groupName,
      selectedButton.value.label,
      favoriteIds.value
    )
    items.splice(1, 0, {
      label: fav ? '取消收藏' : '加入收藏',
      action: 'toggleFavorite',
    })
  }
  if (menuFromRecents.value) items.push({ label: '从最近使用移除', action: 'removeRecent' })
  return items
})

const openContextMenu = (event, btn, category, fromRecents = false) => {
  menuFromRecents.value = fromRecents
  selectedButton.value = btn
  selectedCategory.value = category
  contextMenuRef.value.open(event)
}

const handleMenuSelect = async (action) => {
  switch (action) {
    case 'edit':
      openEditDialog()
      break
    case 'delete':
      confirmDeleteTool()
      break
    case 'toggleFavorite':
      if (selectedButton.value && selectedCategory.value) {
        favoriteIds.value = toggleFavorite(
          selectedCategory.value.groupName,
          selectedButton.value.label
        )
        showNotification({
          title: '成功',
          message: isFavorite(
            selectedCategory.value.groupName,
            selectedButton.value.label,
            favoriteIds.value
          )
            ? '已加入收藏'
            : '已取消收藏',
          type: 'success',
        })
      }
      break
    case 'removeRecent':
      recents.value = removeRecent(selectedCategory.value.groupName, selectedButton.value.label)
      break
    case 'copyPath':
      if (selectedButton.value.path && await copyText(selectedButton.value.path)) {
        showNotification({
          title: '成功',
          message: '路径已复制到剪贴板',
          type: 'success',
        })
      }
      break
    case 'openPath': {
      const path = selectedButton.value?.path?.trim()
      if (!path) {
        toastWarning('该工具没有配置路径')
        break
      }
      try {
        if (selectedButton.value.isLink) {
          await Browser.OpenURL(path)
        } else {
          await Native.OpenDir(path)
        }
      } catch (err) {
        toastError(typeof err === 'string' ? err : err?.message || String(err))
      }
      break
    }
  }
}

const openEditDialog = () => {
  editForm.label = selectedButton.value.label
  editForm.path = selectedButton.value.path || ''
  editForm.isLink = !!selectedButton.value.isLink
  editForm.groupName = selectedCategory.value.groupName
  editDialogVisible.value = true
}

function openAddDialog(groupName) {
  selectedButton.value = null
  selectedCategory.value = null
  Object.assign(editForm, { label: '', path: '', isLink: false, groupName })
  editDialogVisible.value = true
}

const pendingEdit = computed(() => {
  const group = editForm.groupName.trim()
  const label = editForm.label.trim()
  const path = editForm.path.trim()
  const previous = selectedButton.value
  const previousGroup = selectedCategory.value?.groupName
  const renamed = previous && (previousGroup !== group || previous.label !== label)
  const duplicate = (!previous || renamed) && categories.value.find(cat => cat.groupName === group)?.buttons?.some(btn => btn.label === label)
  const errors = {
    groupName: group ? '' : '请选择分组，或输入新分组名后按回车',
    label: !label ? '请输入工具名称' : duplicate ? '该分组中已有同名工具' : '',
    path: path ? '' : '请输入路径或网址',
  }
  return { group, label, path, previous, previousGroup, renamed, errors }
})

const saveEdit = async () => {
  if (savingTool.value || Object.values(pendingEdit.value.errors).some(Boolean)) return
  const { group, label, path, previous, previousGroup, renamed } = pendingEdit.value
  savingTool.value = true
  try {
    await Native.AddOrUpdateConfig(group, label, path, editForm.isLink)
    if (renamed) {
      // Persist the new entry before removing the old one so failures cannot lose the tool.
      await Native.DeleteConfig(previousGroup, previous.label)
      const wasFavorite = isFavorite(previousGroup, previous.label, favoriteIds.value)
      favoriteIds.value = removeFavorite(previousGroup, previous.label)
      recents.value = removeRecent(previousGroup, previous.label)
      if (wasFavorite) favoriteIds.value = toggleFavorite(group, label)
    }
    await fetchCategories()
    editDialogVisible.value = false
    showNotification({ message: `${label} 已保存`, type: 'success' })
  } catch (err) {
    await fetchCategories()
    toastError(String(err))
  } finally { savingTool.value = false }
}

const fetchCategories = async () => {
  try {
    const data = await Native.GetAppConfig()
    categories.value = (Array.isArray(data) && data.length ? data : [emptyDefaultCategory()]).map(
      normalizeCategory
    )
  } catch (err) {
    categories.value = [emptyDefaultCategory()]
    showNotification({
      title: '配置已恢复',
      message: 'apps.json 缺失或损坏，已重建默认分组',
      type: 'warning',
    })
  }
}

const confirmDeleteTool = async () => {
  if (!selectedButton.value || !selectedCategory.value) return
  try {
    await confirmDelete(
      `确定删除工具「${selectedButton.value.label}」？此操作不可撤销。`,
      '删除确认',
    )
  } catch {
    return
  }
  await deleteToolsConfig()
}

const deleteToolsConfig = async () => {
  try {
    await Native.DeleteConfig(selectedCategory.value.groupName, selectedButton.value.label)
    const index = selectedCategory.value.buttons.indexOf(selectedButton.value)
    if (index > -1) {
      selectedCategory.value.buttons.splice(index, 1)
    }
    const groupName = selectedCategory.value.groupName
    const label = selectedButton.value.label
    favoriteIds.value = removeFavorite(groupName, label)
    recents.value = removeRecent(groupName, label)
    showNotification({
      title: '成功',
      message: '工具已删除',
      type: 'success',
    })
  } catch (err) {
    toastError(String(err))
  }
}

onMounted(() => {
  fetchCategories()
})
// 命令面板也会更新最近使用
onActivated(() => { recents.value = loadRecents() })

const runTool = async (item) => {
  if (!item?.btn) return
  await handleAction(item.btn, item.category.groupName)
}

const handleAction = async (btn, groupName) => {
  const opening = openTool(btn, groupName)
  recents.value = loadRecents()
  await opening
}

useFileDrop(Native.UpdateConfig, fetchCategories)
</script>

<style>
.tool-container {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  color: var(--editor-text-color);
}

.tool-scroll {
  flex: 1;
  min-height: 0;
  overflow-x: hidden;
  overflow-y: auto;
  padding: 4px 12px 12px;
}

.tool-container .search-box .el-input__wrapper {
  background-color: var(--input-bg);
  box-shadow: 0 0 0 1px var(--border-color) inset;
  border-radius: 4px;
}

.tool-container .search-box .el-input__wrapper:hover,
.tool-container .search-box .el-input__wrapper.is-focus {
  box-shadow: 0 0 0 1px color-mix(in srgb, var(--border-color) 72%, var(--text-color)) inset;
}

.quick-panel {
  padding-bottom: 14px;
  border-bottom: 1px solid var(--border-color);
}

.quick-block + .quick-block,
.quick-panel + .category-group,
.category-group + .category-group {
  margin-top: 14px;
}

.category-title {
  margin-bottom: 8px;
}

.quick-title {
  margin: 0 0 8px;
  color: var(--secondary-text);
  font-size: 12px;
  font-weight: 600;
  line-height: 1.5;
}

.tool-container .category-title h2 {
  margin: 0;
  color: var(--secondary-text);
}

.tool-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(100%, 260px), 1fr));
  gap: 8px 12px;
}

.group-edit-input .el-input__wrapper {
  background-color: var(--input-bg);
  box-shadow: 0 0 0 1px var(--border-color) inset;
}

.tool-container .tool-grid > .func-btn {
  min-width: 0;
  margin: 0;
  height: auto;
  min-height: 48px;
  text-align: left;
  justify-content: flex-start;
  padding: 10px 14px;
  transition: color 0.15s ease, border-color 0.15s ease, background-color 0.15s ease;
  font-size: 13px;
  border-radius: 4px;
  font-weight: 500;

  --el-button-bg-color: var(--surface-card, var(--input-bg));
  --el-button-border-color: var(--border-color);
  --el-button-text-color: var(--editor-text-color);
  --el-button-hover-bg-color: var(--surface-card-hover, var(--tree-hover));
  --el-button-hover-border-color: color-mix(in srgb, var(--border-color) 72%, var(--text-color));
  --el-button-hover-text-color: var(--text-color);
  --el-button-active-bg-color: var(--btn-hover);
  --el-button-active-border-color: var(--border-color);
  --el-button-active-text-color: var(--text-color);
}

.tool-container .func-btn > span {
  flex: 1;
  min-width: 0;
  gap: 8px;
}

.tool-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  line-height: 1.5;
}

.func-btn .tool-type-icon {
  color: var(--secondary-text);
}

.func-btn .tool-favorite-mark {
  flex-shrink: 0;
  color: var(--status-warning-fg);
}

.func-btn.tool-link::after {
  content: '↗';
  flex-shrink: 0;
  margin-left: 8px;
  font-size: 12px;
  color: var(--secondary-text);
}

.func-btn.tool-link:hover::after,
.func-btn.tool-link:focus-visible::after {
  color: var(--editor-text-color);
}

.func-btn .btn-tag {
  min-width: 0;
  max-width: 40%;
  font-size: 12px;
  border: none;
}

.func-btn .btn-tag .el-tag__content {
  overflow: hidden;
  text-overflow: ellipsis;
  line-height: 1.4;
}

.func-btn .btn-tag.el-tag--info {
  --el-tag-bg-color: var(--btn-bg);
  --el-tag-border-color: var(--border-color);
  --el-tag-text-color: var(--secondary-text);
}

.func-btn .btn-tag.el-tag--success {
  --el-tag-bg-color: var(--status-success-bg);
  --el-tag-border-color: var(--status-success-border);
  --el-tag-text-color: var(--status-success-fg);
}

.func-btn .btn-tag.el-tag--warning {
  --el-tag-bg-color: var(--status-warning-bg);
  --el-tag-border-color: var(--status-warning-border);
  --el-tag-text-color: var(--status-warning-fg);
}

.func-btn .btn-tag.el-tag--danger {
  --el-tag-bg-color: var(--status-error-bg);
  --el-tag-border-color: var(--status-error-border);
  --el-tag-text-color: var(--status-error-fg);
}

.func-btn .btn-tag.el-tag--primary {
  --el-tag-bg-color: var(--primary-muted-bg);
  --el-tag-border-color: var(--primary-muted-border);
  --el-tag-text-color: var(--primary-color);
}

.group-edit-input {
  width: min(320px, 100%);
  min-width: 0;
  margin: 4px 0;
}

.drop-hint {
  margin: 0 0 8px;
  padding: 14px;
  text-align: center;
  color: var(--secondary-text);
  border: 1px dashed var(--border-color);
  border-radius: 4px;
  font-size: 12px;
}
</style>
