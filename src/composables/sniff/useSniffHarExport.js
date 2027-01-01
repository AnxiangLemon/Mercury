import { computed, ref } from 'vue'
import { ExportRedactedSniffHAR, ExportRedactedSniffHARSelection } from '@/desktop/api'
import { sniffSessionKey } from '@/utils/sniffTraffic'
import { toastSuccess } from '@/utils/notification'

/** 只在打开对话框时取一次范围。外部传入的固定选区不能切换为全量。 */
export function useSniffHarExport(props) {
  const { sessions, selection } = props
  const fixed = selection !== undefined || !sessions
  const keys = fixed ? (selection || []).map(sniffSessionKey) : sessions.keys
  const scope = ref(fixed ? 'fixed' : sessions.scope)
  const selected = ref(fixed ? [] : sessions.selected)
  const options = computed(() => keys.map(({ seq }, value) => ({ label: '#' + seq, value })))
  const chosen = computed(() => {
    if (fixed || scope.value === 'filtered') return keys
    if (scope.value === 'selected') return selected.value.map(index => keys[index])
    return []
  })
  const all = computed(() => !fixed && scope.value === 'all')
  const busy = ref(false)
  const error = ref('')
  const canSave = computed(() => !busy.value && (all.value || chosen.value.length > 0))

  async function save() {
    if (!canSave.value) return false
    busy.value = true
    error.value = ''
    try {
      const msg = all.value ? await ExportRedactedSniffHAR() : await ExportRedactedSniffHARSelection(chosen.value)
      if (!msg || msg === '已取消') return false
      toastSuccess(msg)
      return true
    } catch {
      error.value = all.value
        ? '导出失败，请检查保存路径和写入权限后重试。'
        : '未导出。请检查保存路径，若会话已过期或被替换，请关闭后重新选择。'
      return false
    } finally {
      busy.value = false
    }
  }

  return { fixed, scope, selected, options, chosen, busy, error, canSave, save }
}
