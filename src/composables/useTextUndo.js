import { ref } from 'vue'

const MAX_HISTORY = 100

/**
 * 文本编辑撤销/重做（用于程序化改写，弥补 Tauri/WebView 下原生 Ctrl+Z 不可靠的问题）
 */
export function useTextUndo() {
  const undoStack = ref([])
  const redoStack = ref([])

  const pushState = (value, selectionStart, selectionEnd) => {
    undoStack.value.push({ value, selectionStart, selectionEnd })
    if (undoStack.value.length > MAX_HISTORY) {
      undoStack.value.shift()
    }
    redoStack.value = []
  }

  const canUndo = () => undoStack.value.length > 0
  const canRedo = () => redoStack.value.length > 0

  const undo = (current) => {
    if (!canUndo()) return null
    redoStack.value.push(current)
    return undoStack.value.pop()
  }

  const redo = (current) => {
    if (!canRedo()) return null
    undoStack.value.push(current)
    return redoStack.value.pop()
  }

  const clear = () => {
    undoStack.value = []
    redoStack.value = []
  }

  return { pushState, undo, redo, canUndo, canRedo, clear }
}
