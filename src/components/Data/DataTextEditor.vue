<template>
  <div class="data-text-editor" @keydown.capture="onFindKeydownCapture">
    <div v-if="findVisible" class="find-bar">
      <span class="find-label">查找 · Enter / F3 下一处</span>
      <input
        ref="findInputRef"
        v-model="findQuery"
        type="text"
        class="find-input themed-textarea"
        placeholder="输入要查找的内容"
        spellcheck="false"
        @keydown.f3.prevent="onFindF3"
        @keydown.esc.prevent="closeFind"
        @blur="onFindInputBlur"
      />
      <label class="find-case" title="勾选后区分大小写">
        <input v-model="findCaseSensitive" type="checkbox" />
        <span>区分大小写</span>
      </label>
      <button
        type="button"
        class="find-btn"
        title="下一个 (Enter / F3)"
        @mousedown.prevent
        @click="findNext"
      >
        ↓
      </button>
      <button
        type="button"
        class="find-btn"
        title="上一个 (Shift+Enter / Shift+F3)"
        @mousedown.prevent
        @click="findPrev"
      >
        ↑
      </button>
      <button
        type="button"
        class="find-btn find-close"
        title="关闭 (Esc)"
        @mousedown.prevent
        @click="closeFind"
      >
        ×
      </button>
    </div>

    <HexGrid v-if="gridText != null" :text="gridText" @close="closeGrid" />
    <button v-else type="button" class="hex-grid-toggle" title="以 Hex 网格查看" @click="openGrid">Hex 网格</button>
    <textarea
      v-show="gridText == null"
      ref="textareaRef"
      class="full-textarea themed-textarea"
      :placeholder="placeholder"
      spellcheck="false"
      @mouseup="onMouseUp"
      @select="updateSelectionHint"
      @keyup="updateSelectionHint"
      @contextmenu.prevent="onContextMenu"
      @beforeinput="onBeforeInput"
      @input="onUserInput"
      @blur="clearSelectionHint"
      @keydown="onKeydown"
      @keydown.f3.prevent="onFindF3"
    />

    <ContextMenu ref="contextMenu" :menuItems="contextMenuItems" @select="handleMenuSelect" />
    <HexInspectDialog
      v-model="inspectVisible"
      :title="inspectTitle"
      :subtitle="inspectSubtitle"
      :rows="inspectRows"
    />
  </div>
</template>

<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import ContextMenu from '@/components/ContextMenu.vue';
import HexGrid from '@/components/Data/HexGrid.vue';
import { openProtoEditor } from '@/composables/useProtoEditor';
import HexInspectDialog from '@/components/Data/HexInspectDialog.vue';
import { triggerMenuEvent } from '@/services/menuHandler';
import { buildDataContextMenu, getDataMenuItem } from '@/services/dataMenuRegistry';
import { localExtensions } from '@/services/localExtensions';
import {
  setAppStatus,
  clearLoadingIfStuck,
  setSelectionHint,
  clearSelectionHint,
  STATUS_TYPE,
} from '@/composables/appStatus';
import { reportOperationError } from '@/utils/notification';
import { useTextUndo } from '@/composables/useTextUndo';
import { findTextMatch } from '@/composables/useHexFind';
import { formatNodesPlain } from '@/composables/usePbTrees';
import { selectTextareaRange } from '@/utils/textareaCaret';

const props = defineProps({
  modelValue: { type: String, default: '' },
  placeholder: { type: String, default: '' },
  /** 未选中文本时，用全文参与需要选区的操作（如 UnPB） */
  emptySelectionUsesAll: { type: Boolean, default: false },
  /**
   * UnPB 等 tree 结果：
   * - false：emit updateTreeData（跳转 Protobuf Tab）
   * - true：把树文本写回当前编辑框，不跳转、不污染 PB Tab
   */
  inlineTreeResult: { type: Boolean, default: false },
  /** UnPB 结果写入 PB 树时的来源标识（inlineTreeResult=false 时生效） */
  sourceTabKey: { type: String, default: '' },
  sourceTabLabel: { type: String, default: '' },
});

const emit = defineEmits(['update:modelValue', 'updateTreeData']);

const textareaRef = ref(null);
const findInputRef = ref(null);
const contextMenu = ref(null);
const selectionSnapshot = ref(null);

function effectiveSelection() {
  const snap = selectionSnapshot.value ?? readSelection();
  if (snap.text?.trim()) return snap;
  if (!props.emptySelectionUsesAll) return snap;
  const ta = getTextarea();
  const full = ta?.value ?? props.modelValue ?? '';
  if (!full.trim()) return snap;
  return { start: 0, end: full.length, text: full };
}

const contextMenuItems = computed(() => {
  const hasSel = !!selectionSnapshot.value?.text?.trim();
  const hasAll =
    props.emptySelectionUsesAll &&
    !!(getTextarea()?.value || props.modelValue || '').trim();
  return buildDataContextMenu(localExtensions.value, hasSel || hasAll);
});

const findVisible = ref(false);
const findQuery = ref('');
const findCaseSensitive = ref(false);
const lastFindStart = ref(0);
const lastFindEnd = ref(0);
const inspectVisible = ref(false);
const inspectTitle = ref('');
const inspectSubtitle = ref('');
const inspectRows = ref([]);

const { pushState, undo, redo, canUndo, canRedo, clear: clearUndo } = useTextUndo();

const getTextarea = () => textareaRef.value;

/** 非 null 时用 Hex 网格查看该内容 */
const gridText = ref(null);
const openGrid = () => {
  gridText.value = getTextarea()?.value ?? props.modelValue ?? '';
};
const closeGrid = async (range) => {
  gridText.value = null;
  await nextTick();
  if (range) selectTextareaRange(getTextarea(), range[0], range[1]);
};

watch(
  () => props.modelValue,
  (value) => {
    const next = value ?? '';
    const ta = getTextarea();
    if (!ta) return;
    if (ta.value !== next) {
      if (gridText.value != null) gridText.value = next;
      ta.value = next;
      clearUndo();
    }
  },
);

const readSelection = () => {
  const ta = getTextarea();
  if (!ta) return { start: 0, end: 0, text: '' };
  const start = Math.min(ta.selectionStart, ta.selectionEnd);
  const end = Math.max(ta.selectionStart, ta.selectionEnd);
  return { start, end, text: ta.value.substring(start, end) };
};

const hexByteOffsetAt = (fullText, charIndex) => {
  const before = fullText.slice(0, charIndex).replace(/[^0-9a-fA-F]/gi, '');
  return Math.floor(before.length / 2);
};

const updateSelectionHint = () => {
  const ta = getTextarea();
  if (!ta || document.activeElement !== ta) return;
  const { start, text } = readSelection();
  if (!text) {
    clearSelectionHint();
    return;
  }
  const charCount = text.length;
  const offset = hexByteOffsetAt(ta.value, start);
  const offsetPart = ` · offset=0x${offset.toString(16).toUpperCase()}`;
  const cleaned = text.replace(/\s+/g, '');
  if (!cleaned) {
    setSelectionHint(`已选择：${charCount} 个字符${offsetPart}`);
    return;
  }
  if (!/^[0-9a-fA-F]+$/.test(cleaned)) {
    setSelectionHint(`已选择：${charCount} 个字符${offsetPart}`);
    return;
  }
  if (cleaned.length % 2 !== 0) {
    setSelectionHint(`已选择：${charCount} 个字符 · Hex 奇数位${offsetPart}`);
    return;
  }
  setSelectionHint(`已选择：${charCount} 个字符 / ${cleaned.length / 2} 字节${offsetPart}`);
};

const applyToTextarea = (value, selStart, selEnd) => {
  const ta = getTextarea();
  if (!ta) return;
  ta.value = value;
  emit('update:modelValue', value);
  requestAnimationFrame(() => {
    selectTextareaRange(ta, selStart, selEnd);
  });
};

const captureCurrentState = () => {
  const ta = getTextarea();
  if (!ta) return { value: props.modelValue, selectionStart: 0, selectionEnd: 0 };
  return {
    value: ta.value,
    selectionStart: ta.selectionStart,
    selectionEnd: ta.selectionEnd,
  };
};

const replaceRange = (start, end, insertText, recordUndo = true) => {
  const ta = getTextarea();
  if (!ta) return;
  if (recordUndo) {
    const cur = captureCurrentState();
    pushState(cur.value, cur.selectionStart, cur.selectionEnd);
  }
  const newValue = ta.value.slice(0, start) + insertText + ta.value.slice(end);
  applyToTextarea(newValue, start, start + insertText.length);
};

const onBeforeInput = (event) => {
  if (event?.isComposing) return;
  const cur = captureCurrentState();
  pushState(cur.value, cur.selectionStart, cur.selectionEnd);
};

const onUserInput = () => {
  const ta = getTextarea();
  if (ta) emit('update:modelValue', ta.value);
  updateSelectionHint();
};

const onMouseUp = (event) => {
  if (event.button === 2) selectionSnapshot.value = readSelection();
  updateSelectionHint();
};

const onContextMenu = (event) => {
  selectionSnapshot.value = readSelection();
  updateSelectionHint();
  nextTick(() => contextMenu.value?.open(event));
};

const openFind = () => {
  findVisible.value = true;
  const snap = readSelection();
  if (snap.text) findQuery.value = snap.text.slice(0, 200);
  nextTick(() => {
    findInputRef.value?.focus?.();
    findInputRef.value?.select?.();
  });
};

const closeFind = () => {
  findVisible.value = false;
  getTextarea()?.focus();
};

const restoreFindSelection = () => {
  if (!findVisible.value) return;
  const ta = getTextarea();
  if (!ta || lastFindEnd.value <= lastFindStart.value) return;
  nextTick(() => {
    selectTextareaRange(ta, lastFindStart.value, lastFindEnd.value);
  });
};

const onFindInputBlur = (event) => {
  const next = event.relatedTarget;
  if (next === getTextarea()) return;
  // Clicking find controls: let findNext/Prev own selection + scroll.
  if (next?.closest?.('.find-bar')) return;
  restoreFindSelection();
};

const selectMatch = (match) => {
  if (!match) {
    setAppStatus({ message: '未找到匹配', type: STATUS_TYPE.WARNING });
    return;
  }
  const ta = getTextarea();
  if (!ta) return;
  lastFindStart.value = match.start;
  lastFindEnd.value = match.end;
  // Defer focus/scroll — sync focus during find-input keydown is often reverted.
  selectTextareaRange(ta, match.start, match.end);
  setAppStatus({ message: '已定位匹配', type: STATUS_TYPE.INFO });
  setTimeout(updateSelectionHint, 0);
};

const findNext = () => {
  if (!String(findQuery.value ?? '').length) {
    setAppStatus({ message: '请输入查找内容', type: STATUS_TYPE.WARNING });
    return;
  }
  const ta = getTextarea();
  if (!ta) return;
  const from = lastFindEnd.value > 0 ? lastFindEnd.value : ta.selectionEnd;
  selectMatch(findTextMatch(ta.value, findQuery.value, from, 1, findCaseSensitive.value));
};

const findPrev = () => {
  if (!String(findQuery.value ?? '').length) {
    setAppStatus({ message: '请输入查找内容', type: STATUS_TYPE.WARNING });
    return;
  }
  const ta = getTextarea();
  if (!ta) return;
  const from = lastFindStart.value > 0 ? lastFindStart.value : ta.selectionStart;
  selectMatch(findTextMatch(ta.value, findQuery.value, from, -1, findCaseSensitive.value));
};

const isEnterKey = (event) =>
  event.key === 'Enter' || event.code === 'NumpadEnter' || event.code === 'Enter';

const onFindKeydownCapture = (event) => {
  if (!findVisible.value || !isEnterKey(event)) return;
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.shiftKey) findPrev();
  else findNext();
};

const onFindF3 = (event) => {
  if (!findVisible.value) return;
  event.preventDefault();
  if (event.shiftKey) findPrev();
  else findNext();
};

const doUndo = () => {
  if (!canUndo()) return;
  const prev = undo(captureCurrentState());
  if (prev) applyToTextarea(prev.value, prev.selectionStart, prev.selectionEnd);
};

const doRedo = () => {
  if (!canRedo()) return;
  const next = redo(captureCurrentState());
  if (next) applyToTextarea(next.value, next.selectionStart, next.selectionEnd);
};

const onKeydown = (event) => {
  const isCtrl = event.ctrlKey || event.metaKey;
  if (isCtrl && (event.key === 'f' || event.key === 'F')) {
    event.preventDefault();
    if (findVisible.value) closeFind();
    else openFind();
    return;
  }
  requestAnimationFrame(updateSelectionHint);
  if (!isCtrl) return;
  if (event.key === 'z' || event.key === 'Z') {
    if (event.shiftKey) {
      if (canRedo()) {
        event.preventDefault();
        doRedo();
      }
      return;
    }
    if (canUndo()) {
      event.preventDefault();
      doUndo();
    }
    return;
  }
  if ((event.key === 'y' || event.key === 'Y') && canRedo()) {
    event.preventDefault();
    doRedo();
  }
};

const openInspectDialog = (payload) => {
  inspectTitle.value = payload?.title || '查看';
  inspectSubtitle.value = payload?.subtitle || '';
  inspectRows.value = Array.isArray(payload?.rows) ? payload.rows : [];
  inspectVisible.value = true;
};

const handleMenuSelect = async (action) => {
  const menuItem = getDataMenuItem(action, localExtensions.value);
  if (!menuItem) return;
  const snap = effectiveSelection();

  if (menuItem?.result === 'clear') {
    const ta = getTextarea();
    if (!ta?.value) {
      setAppStatus({ message: '内容已为空', type: STATUS_TYPE.INFO });
      return;
    }
    replaceRange(0, ta.value.length, '', true);
    setAppStatus({ message: menuItem.successMessage || '内容已清空', type: STATUS_TYPE.SUCCESS });
    clearSelectionHint();
    return;
  }

  if (menuItem?.requireSelection !== false && !snap.text?.trim()) {
    setAppStatus({ message: '请先选中要处理的文本', type: STATUS_TYPE.WARNING });
    return;
  }

  if (menuItem.result === 'proto') {
    const original = getTextarea()?.value;
    openProtoEditor({
      hex: snap.text,
      onApply: (hex) => {
        if (getTextarea()?.value !== original) {
          setAppStatus({ message: '原文已修改，未写回', type: STATUS_TYPE.WARNING });
          return false;
        }
        replaceRange(snap.start, snap.end, hex, true);
        return true;
      },
    });
    return;
  }

  const actionLabel = menuItem.label;
  const sourceText = menuItem.extensionID ? getTextarea()?.value : undefined;
  setAppStatus({
    message: actionLabel ? `${actionLabel} 处理中…` : '处理中…',
    type: STATUS_TYPE.LOADING,
  });

  try {
    const result = await triggerMenuEvent(menuItem, snap.text);
    if (menuItem.extensionID && getTextarea()?.value !== sourceText) {
      setAppStatus({ message: '内容已修改，扩展结果未写入', type: STATUS_TYPE.WARNING });
      return;
    }

    if (menuItem?.result === 'tree') {
      const nodes = result?.nodes ?? result;
      if (!nodes?.length) {
        setAppStatus({ message: 'Protobuf 解析无结果', type: STATUS_TYPE.WARNING });
        return;
      }
      const treeText = String(result?.text || formatNodesPlain(nodes) || '').trimEnd();
      if (!treeText) {
        setAppStatus({ message: 'Protobuf 解析无结果', type: STATUS_TYPE.WARNING });
        return;
      }
      if (props.inlineTreeResult) {
        replaceRange(snap.start, snap.end, treeText, true);
        setAppStatus({
          message:
            result?.duration != null
              ? `UnPB 完成 · 已写入编辑框 · ${result.duration}ms`
              : 'UnPB 完成 · 已写入编辑框',
          type: STATUS_TYPE.SUCCESS,
        });
        updateSelectionHint();
        return;
      }
      emit('updateTreeData', {
        nodes,
        text: treeText,
        hex: snap.text,
        source: {
          tabKey: props.sourceTabKey || 'capture',
          tabLabel: props.sourceTabLabel || 'Capture',
        },
      });
      setAppStatus({
        message:
          result?.duration != null
            ? `解析成功 · 耗时 ${result.duration}ms`
            : '解析成功',
        type: STATUS_TYPE.SUCCESS,
      });
      return;
    }

    if (menuItem?.result === 'inspect') {
      if (result?.rows?.length) {
        openInspectDialog(result);
        setAppStatus({
          message: `${actionLabel || '查看'}完成 · ${result.rows.length} 项`,
          type: STATUS_TYPE.SUCCESS,
        });
      } else {
        setAppStatus({ message: '无解释结果', type: STATUS_TYPE.WARNING });
      }
      return;
    }

    if (menuItem?.result === 'decompress') {
      if (result?.hex) {
        replaceRange(snap.start, snap.end, String(result.hex), true);
        setAppStatus({
          message: result.summary || menuItem.successMessage || '解压完成',
          type: STATUS_TYPE.SUCCESS,
        });
        updateSelectionHint();
      } else {
        setAppStatus({ message: '解压无有效结果', type: STATUS_TYPE.WARNING });
      }
      return;
    }

    if (result !== undefined && result !== null && result !== '') {
      replaceRange(snap.start, snap.end, String(result), true);
      setAppStatus({
        message: menuItem?.successMessage || `${actionLabel || '操作'} 完成`,
        type: STATUS_TYPE.SUCCESS,
      });
      updateSelectionHint();
    } else {
      setAppStatus({
        message: actionLabel ? `${actionLabel} 无有效结果` : '操作无有效结果',
        type: STATUS_TYPE.WARNING,
      });
    }
  } catch (error) {
    reportOperationError(actionLabel || '操作', error);
  } finally {
    clearLoadingIfStuck(
      actionLabel ? `${actionLabel} 未完成` : '操作未完成',
      STATUS_TYPE.WARNING,
    );
  }
};

onMounted(() => {
  const ta = getTextarea();
  if (ta) ta.value = props.modelValue ?? '';
});

onUnmounted(() => {
  clearSelectionHint();
});

defineExpose({
  focus: () => getTextarea()?.focus(),
  getValue: () => getTextarea()?.value ?? props.modelValue,
});
</script>

<style scoped>
.hex-grid-toggle {
  order: 1;
  flex-shrink: 0;
  align-self: flex-end;
  margin: 4px 8px;
  padding: 3px 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
  color: var(--secondary-text);
  font-size: 12px;
  cursor: pointer;
}

.hex-grid-toggle:hover {
  color: var(--editor-text-color);
}

.data-text-editor {
  position: relative;
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-height: 0;
  box-sizing: border-box;
}

.find-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-bottom: 8px;
  padding: 6px 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
  flex-shrink: 0;
}

.find-label {
  font-size: 14px;
  color: var(--secondary-text);
  white-space: nowrap;
}

.find-case {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
  font-size: 13px;
  color: var(--secondary-text);
  white-space: nowrap;
  cursor: pointer;
  user-select: none;
}

.find-case input {
  margin: 0;
  cursor: pointer;
}

.find-input {
  flex: 1;
  min-width: 0;
  padding: 4px 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--bg-color);
  color: var(--editor-text-color);
  font-size: 14px;
  font-family: inherit;
  outline: none;
}

.find-btn {
  padding: 2px 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--btn-bg);
  color: var(--editor-text-color);
  font-size: 14px;
  cursor: pointer;
  line-height: 1.4;
}

.find-btn:hover {
  background: var(--btn-hover);
}

.find-close {
  font-size: 16px;
  padding: 2px 10px;
}

.full-textarea {
  flex: 1;
  width: 100%;
  min-height: 160px;
  resize: none;
  padding: 10px 12px;
  box-sizing: border-box;
  border: none;
  border-radius: 0;
  background: var(--input-bg);
  color: var(--editor-text-color);
  font-size: var(--ui-base-font-size);
  line-height: 1.6;
  font-family: 'Fira Code Retina', 'JetBrains Mono', 'Cascadia Code', Consolas, Monaco,
    'Courier New', monospace;
  -webkit-font-smoothing: antialiased;
  text-rendering: optimizeLegibility;
  outline: none;
  white-space: pre-wrap;
  word-break: break-word;
  overflow-wrap: anywhere;
}

.full-textarea:focus {
  outline: none;
}
</style>
