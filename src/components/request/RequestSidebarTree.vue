<template>
  <el-tree
    ref="treeRef"
    :key="treeKey"
    class="request-collection-tree"
    :data="data"
    node-key="id"
    :props="treeProps"
    :indent="14"
    highlight-current
    :current-node-key="currentKey || undefined"
    draggable
    :expand-on-click-node="false"
    :default-expanded-keys="defaultExpandedKeys"
    :filter-node-method="filterNodeMethod"
    @node-click="onNodeClick"
    @node-contextmenu="onNodeContextMenu"
    @node-expand="onNodeExpand"
    @node-collapse="onNodeCollapse"
    @node-drop="onNodeDrop"
    :allow-drop="allowDrop"
  >
    <template #default="{ data: nodeData, node }">
      <span
        class="request-tree-label"
        :class="{ 'is-folder': nodeData.type === 'folder' }"
      >
        <template v-if="nodeData.type === 'folder'">
          <span class="request-tree-folder-name" :title="nodeData.name">{{ nodeData.name }}</span>
          <el-icon class="folder-chevron" :class="{ expanded: node.expanded }">
            <ArrowRight />
          </el-icon>
        </template>
        <template v-else>
          <span class="request-item-name" :title="nodeData.name">{{ nodeData.name }}</span>
          <span class="request-item-method" :class="methodClass(nodeData.method)">
            {{ nodeData.method }}
          </span>
        </template>
      </span>
    </template>
  </el-tree>
</template>

<script setup>
import { ref, computed, watch, nextTick, onMounted } from 'vue'
import { ArrowRight } from '@element-plus/icons-vue'
import { isRequestNode, containsNodeId, walkTree } from '@/utils/requestModel'

const props = defineProps({
  data: { type: Array, default: () => [] },
  treeKey: { type: String, default: '' },
  filterText: { type: String, default: '' },
  currentKey: { type: String, default: '' },
  methodClass: { type: Function, required: true },
})

const emit = defineEmits(['select-request', 'select-folder', 'context-menu'])

const treeRef = ref(null)
const treeProps = { label: 'name', children: 'children' }

const defaultExpandedKeys = computed(() => {
  const keys = []
  const walk = (nodes) => {
    for (const n of nodes || []) {
      if (n.type === 'folder' && n.expanded !== false) keys.push(n.id)
      if (n.children?.length) walk(n.children)
    }
  }
  walk(props.data)
  return keys
})

function nodeMatchesQuery(node, q) {
  if (isRequestNode(node)) {
    return (
      node.name.toLowerCase().includes(q) ||
      (node.url || '').toLowerCase().includes(q) ||
      (node.method || '').toLowerCase().includes(q)
    )
  }
  if (node.type === 'folder') {
    if (node.name.toLowerCase().includes(q)) return true
    return (node.children || []).some((c) => nodeMatchesQuery(c, q))
  }
  return false
}

function filterNodeMethod(value, nodeData) {
  const q = (value || '').trim().toLowerCase()
  if (!q) return true
  return nodeMatchesQuery(nodeData, q)
}

function applyFilter() {
  nextTick(() => treeRef.value?.filter(props.filterText))
}

watch(() => props.filterText, applyFilter)
watch(() => props.data, applyFilter, { deep: true })
onMounted(applyFilter)

function onNodeClick(nodeData, treeNode) {
  if (nodeData.type === 'folder') {
    emit('select-folder', nodeData.id)
    treeNode.expanded = !treeNode.expanded
    nodeData.expanded = treeNode.expanded
    return
  }
  emit('select-request', nodeData.id)
}

function onNodeContextMenu(event, nodeData) {
  emit('context-menu', event, nodeData)
}

function onNodeExpand(nodeData) {
  if (nodeData.type === 'folder') nodeData.expanded = true
}

function onNodeCollapse(nodeData) {
  if (nodeData.type === 'folder') nodeData.expanded = false
}

function onNodeDrop(_draggingNode, dropNode, dropType) {
  if (dropType === 'inner' && dropNode.data?.type === 'folder') {
    dropNode.data.expanded = true
    dropNode.expanded = true
  }
}

function allowDrop(draggingNode, dropNode, type) {
  const dragData = draggingNode.data
  const dropData = dropNode.data
  if (type === 'inner') {
    if (dropData.type !== 'folder') return false
    if (containsNodeId(dragData, dropData.id)) return false
    return true
  }
  return !containsNodeId(dragData, dropData.id)
}

/** @param {boolean} expanded */
function applyExpandAll(expanded) {
  walkTree(props.data, (n) => {
    if (n.type === 'folder') {
      n.expanded = expanded
      const node = treeRef.value?.getNode(n.id)
      if (node) node.expanded = expanded
    }
  })
}

defineExpose({ applyExpandAll })
</script>
