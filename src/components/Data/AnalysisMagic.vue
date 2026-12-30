<template>
  <div v-if="match" class="magic" role="group" aria-label="Magic 格式识别">
    <span class="magic-heading"><el-icon><MagicStick /></el-icon>Magic</span>
    <span v-if="match.skipped" class="magic-muted">输入超过 64 KiB，已跳过识别</span>
    <template v-else>
      <span class="magic-label" :title="match.label">{{ match.label }}</span>
      <span v-if="applied" class="magic-muted">已应用</span>
      <button v-else type="button" :disabled="disabled || confirming" :aria-label="`应用建议：${match.label}`" @click="apply">
        应用建议
      </button>
      <code :title="match.preview" dir="auto">{{ match.preview }}</code>
    </template>
  </div>
</template>

<script setup>
import { computed, ref } from 'vue'
import { MagicStick } from '@element-plus/icons-vue'
import { analysisDefinition, cloneAnalysis } from '@/utils/analysisScheme'
import { detectAnalysisMagic } from '@/utils/analysisMagic'
import { confirmDialog } from '@/utils/confirm'

const props = defineProps({
  input: { type: String, required: true },
  inputKind: { type: String, required: true },
  steps: { type: Array, required: true },
  disabled: Boolean,
})
const emit = defineEmits(['apply'])
const confirming = ref(false)
const match = computed(() => detectAnalysisMagic(props.input))
const current = computed(() => analysisDefinition(props))
const applied = computed(() => !!match.value?.steps && current.value === analysisDefinition(match.value))

async function apply() {
  const candidate = match.value
  if (props.disabled || confirming.value || !candidate || candidate.skipped || applied.value) return
  if (props.steps.length) {
    const previous = current.value
    confirming.value = true
    try {
      await confirmDialog(
        `将按「${candidate.label}」设置输入格式，并替换当前 ${props.steps.length} 个处理步骤。保留原始输入。`,
        '应用 Magic 建议', { confirmButtonText: '替换步骤' },
      )
    } catch { return }
    finally { confirming.value = false }
    if (props.disabled || candidate !== match.value || previous !== current.value) return
  }
  emit('apply', { inputKind: candidate.inputKind, steps: cloneAnalysis(candidate.steps) })
}
</script>

<style scoped>
.magic {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  gap: 3px 8px;
  align-items: center;
  min-width: 0;
  margin-top: 8px;
  font-size: 12px;
  line-height: 18px;
}
.magic-heading { display: flex; align-items: center; gap: 4px; color: var(--primary-color); font-weight: 600; }
.magic-muted, code { color: var(--secondary-text); font-size: 11px; }
.magic-label, code { white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
code { grid-column: 1 / -1; font-family: var(--font-mono); unicode-bidi: isolate; }
button { border: 0; padding: 1px 6px; border-radius: 4px; background: var(--primary-muted-bg); color: var(--primary-color); cursor: pointer; font: inherit; }
button:hover:enabled { background: var(--primary-muted-border); }
button:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: 1px; }
button:disabled { opacity: .55; cursor: default; }
</style>
