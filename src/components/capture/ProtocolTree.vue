<script setup>
import { computed, nextTick, onUnmounted, ref, watch } from 'vue';

const props = defineProps({
  nodes: { type: /** @type {import('vue').PropType<{id?: string, label?: string, children?: object[], meta?: object}[]>} */ (Array), default: () => [] },
});

const emit = defineEmits(['hover', 'copy-hex', 'copy-row', 'copy-subtree']);

const ctxMenuRef = ref(null);
const ctxVisible = ref(false);
const ctxX = ref(0);
const ctxY = ref(0);
const ctxNode = ref(null);

const treeData = computed(() => normalizeNodes(props.nodes));

function normalizeNodes(nodes, prefix = 'n') {
  if (!Array.isArray(nodes)) return [];
  return nodes.map((node, i) => {
    const id = node.id || `${prefix}-${i}`;
    const children = normalizeNodes(node.children || [], id);
    return {
      id,
      stickyKey: node.stickyKey || id,
      label: node.label || node.summary || node.proto || `Node ${i}`,
      meta: node.meta || null,
      offset: node.offset,
      length: node.length,
      children: children.length ? children : undefined,
    };
  });
}

function onNodeHover(data) {
  emit('hover', data || null);
}

async function onNodeContextMenu(e, data) {
  e.preventDefault();
  e.stopPropagation();
  emit('hover', data);
  ctxNode.value = data;
  ctxX.value = e.clientX;
  ctxY.value = e.clientY;
  ctxVisible.value = true;
  await nextTick();
  placeMenu(e.clientX, e.clientY);
}

function placeMenu(clientX, clientY) {
  const menu = ctxMenuRef.value;
  if (!menu) return;
  const pad = 8;
  const mw = menu.offsetWidth || 120;
  const mh = menu.offsetHeight || 100;
  let x = clientX;
  let y = clientY;
  if (x + mw > window.innerWidth - pad) {
    x = Math.max(pad, window.innerWidth - mw - pad);
  }
  if (y + mh > window.innerHeight - pad) {
    y = Math.max(pad, clientY - mh);
  }
  if (y < pad) y = pad;
  if (x < pad) x = pad;
  ctxX.value = x;
  ctxY.value = y;
}

function closeCtx() {
  ctxVisible.value = false;
  ctxNode.value = null;
}

function runCopy(kind) {
  const node = ctxNode.value;
  closeCtx();
  if (!node) return;
  if (kind === 'hex') emit('copy-hex', node);
  else if (kind === 'row') emit('copy-row', node);
  else if (kind === 'subtree') emit('copy-subtree', node);
}

function onDocPointerDown(e) {
  if (!ctxVisible.value) return;
  const menu = ctxMenuRef.value;
  if (menu && menu.contains(e.target)) return;
  closeCtx();
}

watch(ctxVisible, async (v) => {
  if (v) {
    await nextTick();
    document.addEventListener('mousedown', onDocPointerDown, true);
    document.addEventListener('scroll', closeCtx, true);
    window.addEventListener('resize', closeCtx);
  } else {
    document.removeEventListener('mousedown', onDocPointerDown, true);
    document.removeEventListener('scroll', closeCtx, true);
    window.removeEventListener('resize', closeCtx);
  }
});

onUnmounted(() => {
  document.removeEventListener('mousedown', onDocPointerDown, true);
  document.removeEventListener('scroll', closeCtx, true);
  window.removeEventListener('resize', closeCtx);
});

</script>

<template>
  <el-tree
    v-if="treeData.length"
    :data="treeData"
    :props="{ label: 'label', children: 'children' }"
    node-key="id"
    :highlight-current="false"
    default-expand-all
    :auto-expand-parent="true"
    class="protocol-tree"
    @mouseleave="onNodeHover(null)"
  >
    <template #default="{ data }">
      <span
        class="protocol-tree-label"
        :title="data.label"
        @mouseenter="onNodeHover(data)"
        @mouseleave="onNodeHover(null)"
        @contextmenu="onNodeContextMenu($event, data)"
      >
        {{ data.label }}
      </span>
    </template>
  </el-tree>
  <div v-else class="protocol-tree-empty">暂无分层信息</div>

  <Teleport to="body">
    <div
      v-if="ctxVisible"
      ref="ctxMenuRef"
      class="protocol-tree-ctx"
      :style="{ left: `${ctxX}px`, top: `${ctxY}px` }"
      @contextmenu.prevent
    >
      <button type="button" class="protocol-tree-ctx-item" @click="runCopy('hex')">
        复制值
      </button>
      <button type="button" class="protocol-tree-ctx-item" @click="runCopy('row')">
        复制行
      </button>
      <button type="button" class="protocol-tree-ctx-item" @click="runCopy('subtree')">
        复制树
      </button>
    </div>
  </Teleport>
</template>

<style scoped>
.protocol-tree {
  flex: 1 1 auto;
  min-height: 0;
  max-height: none;
  overflow: auto;
  background: var(--panel-bg, rgba(0, 0, 0, 0.03));
  border-radius: 4px;
  padding: 4px 2px;
  font-size: var(--sniff-fs, 14px);
  font-weight: 400;
  line-height: 1.45;
  font-family: var(--font-sans);
}

.protocol-tree :deep(.el-tree-node__content) {
  height: 26px;
  min-height: 26px;
  padding: 0;
  font-size: var(--sniff-fs, 14px);
  font-weight: 400;
}

.protocol-tree-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--sniff-fs, 14px);
  font-weight: 400;
}

.protocol-tree-empty {
  font-size: var(--sniff-fs-sm, 13px);
  color: var(--secondary-text);
  padding: 8px 4px;
}
</style>

<style>
.protocol-tree-ctx {
  position: fixed;
  z-index: 10000;
  min-width: 112px;
  padding: 4px;
  border-radius: 6px;
  border: 1px solid var(--border-color, rgba(0, 0, 0, 0.12));
  background: var(--bg-color, #fff);
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.16);
}

.protocol-tree-ctx-item {
  display: block;
  width: 100%;
  margin: 0;
  padding: 6px 10px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--editor-text-color, #333);
  font-size: var(--sniff-fs, 14px);
  text-align: left;
  cursor: pointer;
}

.protocol-tree-ctx-item:hover {
  background: var(--tree-hover, rgba(0, 0, 0, 0.06));
}
</style>
