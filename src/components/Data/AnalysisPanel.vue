<template>
  <el-dialog
    v-model="visible"
    width="min(1280px, calc(100vw - 40px))"
    align-center
    append-to-body
    class="analysis-dialog"
    @close="setPanelActive(false)"
  >
    <template #header="{ titleId }">
      <div class="analysis-toolbar">
        <div class="analysis-dialog-heading">
          <span class="analysis-dialog-icon" aria-hidden="true"><el-icon><Connection /></el-icon></span>
          <h2 :id="titleId">分析方案</h2>
        </div>
        <div class="analysis-scheme-picker">
          <el-select class="analysis-select" size="small" aria-label="选择已保存的分析方案" placeholder="新分析方案" :empty-values="[null, undefined]" :model-value="draft.id" :disabled="busy || switchingScheme || !ready" popper-class="analysis-select-popper" :show-arrow="false" @change="switchScheme">
            <el-option value="" label="新分析方案" />
            <el-option v-for="scheme in schemes" :key="scheme.id" :value="scheme.id" :label="scheme.name" />
          </el-select>
          <span v-if="dirty" class="analysis-dirty" title="有未保存的修改">未保存</span>
        </div>
        <div class="analysis-toolbar-actions">
          <el-button size="small" :icon="Plus" :disabled="busy" @click="newScheme">新建</el-button>
          <el-button size="small" type="primary" :icon="Check" :loading="saving" :disabled="running || !ready" @click="saveScheme()">保存方案</el-button>
          <el-button size="small" :icon="CopyDocument" :disabled="busy || !draft.id || !ready" @click="saveScheme(true)">另存副本</el-button>
          <span class="analysis-toolbar-sep" aria-hidden="true" />
          <el-button size="small" class="analysis-delete-btn" :icon="Delete" :disabled="busy || !draft.id || !ready" @click="deleteScheme">删除</el-button>
        </div>
      </div>

    </template>
    <div class="analysis-workspace">
      <div v-if="loadError" class="analysis-error" role="alert">
        加载失败：{{ loadError }}
        <el-button size="small" @click="load">重试</el-button>
      </div>
      <div v-if="error" class="analysis-error" role="alert">{{ error }}</div>

      <div class="analysis-columns">
        <section class="analysis-library analysis-card" aria-label="操作库">
          <div class="analysis-section-head">
            <strong>操作库</strong>
            <span class="analysis-muted">{{ full ? '已达步骤上限' : '点击或拖入' }}</span>
          </div>
          <el-input v-model="query" aria-label="搜索操作" size="small" :prefix-icon="Search" placeholder="搜索操作或分类" clearable />
          <el-scrollbar class="analysis-operation-scroll" wrap-class="analysis-scroll-wrap">
            <p v-if="!groups.length" class="analysis-empty-small">未找到相关操作</p>
            <section v-for="group in groups" :key="group.label" class="analysis-group">
              <h3>{{ group.label }}</h3>
              <button v-for="item in group.items" :key="item.op" type="button" class="analysis-operation"
                :title="item.description" :disabled="busy || full" :draggable="!busy && !full"
                @click="appendStep(item.op)" @dragstart="startDrag($event, { step: newStep(item.op) })" @dragend="endDrag">
                <span>{{ item.label }}</span><el-icon><Plus /></el-icon>
              </button>
            </section>
          </el-scrollbar>
        </section>

        <el-scrollbar class="analysis-config-scroll" wrap-class="analysis-scroll-wrap">
        <fieldset class="analysis-config" :disabled="busy" aria-label="编辑方案">
          <label class="analysis-field analysis-metadata">
            <span>方案名称</span>
            <input v-model="draft.name" aria-label="方案名称" maxlength="120" placeholder="例如：响应 Body 解码" />
          </label>
          <div class="analysis-steps-card" :class="{ 'is-dragging': drag }"
            @dragover="dragOver" @dragleave="dragLeave" @drop="dropStep">
          <div class="analysis-section-head">
            <strong>处理步骤 <span class="analysis-count">{{ draft.steps.length }} / {{ MAX_ANALYSIS_STEPS }}</span></strong>
            <button type="button" class="analysis-link" :disabled="busy" @click="useExample">载入示例</button>
          </div>
          <ol ref="stepList" class="analysis-step-list" :class="{ 'drop-last': dropSlot === draft.steps.length }">
            <li v-for="(step, index) in draft.steps" :key="stepKey(step)" class="analysis-step"
              :class="{ 'drop-before': dropSlot === index, 'is-moving': drag?.from === index }">
              <div class="analysis-step-head">
                <span class="analysis-number" title="拖动调整顺序" :draggable="!busy"
                  @dragstart="startDrag($event, { from: index })" @dragend="endDrag">
                  <span>{{ index + 1 }}</span><el-icon><Rank /></el-icon>
                </span>
                <el-select class="analysis-select analysis-operation-select" size="small" :model-value="step.op" :aria-label="`第 ${index + 1} 步操作`" :disabled="busy" popper-class="analysis-select-popper analysis-operation-popper" :show-arrow="false" filterable @change="draft.steps[index] = newStep($event)">
                  <el-option-group v-for="group in catalog" :key="group.label" :label="group.label">
                    <el-option v-for="op in group.items" :key="op.op" :value="op.op" :label="op.label" class="analysis-operation-option">
                      <span class="analysis-option-title">{{ op.label }}</span>
                      <span class="analysis-option-description">{{ op.description }}</span>
                    </el-option>
                  </el-option-group>
                </el-select>
                <button type="button" class="analysis-step-btn" :disabled="busy || index === 0" :aria-label="`上移第 ${index + 1} 步`" title="上移" @click="moveStep(index, -1)"><el-icon><ArrowUp /></el-icon></button>
                <button type="button" class="analysis-step-btn" :disabled="busy || index === draft.steps.length - 1" :aria-label="`下移第 ${index + 1} 步`" title="下移" @click="moveStep(index, 1)"><el-icon><ArrowDown /></el-icon></button>
                <button type="button" class="analysis-step-btn analysis-step-remove" :disabled="busy" :aria-label="`删除第 ${index + 1} 步`" title="删除步骤" @click="draft.steps.splice(index, 1)"><el-icon><Close /></el-icon></button>
              </div>
              <div v-if="step.op.startsWith('base64_')" class="analysis-alphabet">
                <span>字符表</span>
                <el-select v-model="step.params.alphabet" class="analysis-select" size="small" :aria-label="`第 ${index + 1} 步 Base64 字符表`" :disabled="busy" popper-class="analysis-select-popper" :show-arrow="false">
                  <el-option value="standard" label="Standard (+ /)" />
                  <el-option value="url" label="URL-safe (- _)" />
                </el-select>
              </div>
              <template v-else>
                <span class="analysis-step-description">{{ operationDescription(step.op) }}</span>
                <AnalysisStepParams v-model="draft.steps[index]" :spec="specOf(step.op)" :disabled="busy" class="analysis-step-params" />
              </template>
            </li>
          </ol>
          <div v-if="!draft.steps.length" class="analysis-empty-steps" :class="{ 'drop-active': dropSlot === 0 }">
            <el-icon><Plus /></el-icon>
            <strong>从操作库添加步骤</strong>
            <span>也可以载入示例，查看每一步的结果。</span>
          </div>
          <span v-else class="analysis-muted analysis-drag-tip">{{ drag ? '松开以放置步骤' : '拖动步骤编号调整顺序' }}</span>
          </div>
          <details class="analysis-notes">
          <summary>方案笔记 <span class="analysis-muted">{{ draft.notes ? '已填写' : '可选' }}</span></summary>
          <label class="analysis-field">
            <textarea v-model="draft.notes" aria-label="方案笔记" rows="2" maxlength="4000" placeholder="记录数据来源、用途或参数含义" />
          </label>
          </details>
        </fieldset>
        </el-scrollbar>

        <section class="analysis-results" aria-label="分析结果">
          <div class="analysis-data">
            <div class="analysis-section-head">
              <strong>输入数据</strong>
              <el-select v-model="draft.inputKind" class="analysis-select analysis-kind" size="small" aria-label="输入格式" :disabled="busy" popper-class="analysis-select-popper" :show-arrow="false">
                <el-option value="hex" label="Hex 字节" />
                <el-option value="text" label="UTF-8 文本" />
              </el-select>
              <button type="button" class="analysis-link" title="取入 Data 选区 / 全文" :disabled="busy" @click="takeSource">取入 Data</button>
            </div>
            <textarea v-model="input" aria-label="分析输入" :disabled="busy" class="analysis-input themed-textarea" spellcheck="false"
              placeholder="粘贴或编辑输入，原始 Data 内容保留" @input="source = '手动编辑的输入'" />
            <span class="analysis-source" :title="source">{{ source }}</span>
            <AnalysisMagic :input="input" :input-kind="draft.inputKind" :steps="draft.steps" :disabled="busy" @apply="applyMagic" />
          </div>
          <div class="analysis-section-head analysis-run-head">
            <strong>运行结果</strong>
            <label class="analysis-auto" title="开启后，修改输入或步骤会自动预览结果">
              <el-switch v-model="autoRun" size="small" :disabled="busy" aria-label="自动运行" />
              自动运行
            </label>
            <el-button size="small" type="primary" :icon="CaretRight" :loading="running" :disabled="busy || previewing || !input.length || !draft.steps.length" @click="run()">运行方案</el-button>
          </div>
          <div v-if="autoRun && autoPauseReason" class="analysis-auto-pause" role="status">{{ autoPauseReason }}</div>

          <el-scrollbar class="analysis-result-scroll" wrap-class="analysis-scroll-wrap" view-class="analysis-result-body">
          <div v-if="runError" class="analysis-error" role="alert">{{ runError }}</div>
          <div v-else-if="!result" class="analysis-empty">
            <span class="analysis-empty-symbol" aria-hidden="true">→</span>
            <strong>{{ running || previewing ? '正在处理输入…' : '从一份输入开始' }}</strong>
            <span>逐步查看输入与输出，确认后将结果设为基准。</span>
          </div>
          <template v-else>
            <div v-if="resultStale" class="analysis-notice analysis-stale-notice" role="status"><el-icon><InfoFilled /></el-icon>
              <span>{{ staleMessage }} 显示上次结果。</span>
            </div>
            <div v-else-if="!result.success" class="analysis-error" role="alert">{{ result.error }}</div>
            <div v-else class="analysis-success" role="status">运行完成 · {{ output?.size.toLocaleString() }} 字节</div>
            <div class="analysis-result-tabs" role="tablist" aria-label="步骤结果">
              <button v-for="(step, index) in result.steps" :key="index" type="button" role="tab" :aria-selected="selectedResult === index" :class="{ active: selectedResult === index, failed: step.error }" @click="selectedResult = index">
                <span class="analysis-tab-dot" aria-hidden="true" />{{ index + 1 }}. {{ analysisLabel(step.op, codecOps) }}<span v-if="step.error" class="analysis-tab-failed">失败</span>
              </button>
            </div>
            <template v-if="selectedStep">
              <p class="analysis-step-summary" :class="{ 'is-error': selectedStep.error }">{{ selectedStep.error || selectedStep.summary }}</p>
              <details class="analysis-step-input">
                <summary>步骤输入 · {{ valueDescription(selectedStep.input) }}</summary>
                <button type="button" class="analysis-link" @click="copyValue(selectedStep.input)">{{ copyLabel(selectedStep.input, '输入') }}</button>
                <textarea :value="selectedInputPreview" :rows="previewRows(selectedInputPreview, 7)" readonly aria-label="步骤输入" class="analysis-value themed-textarea" spellcheck="false" />
              </details>
              <div v-if="selectedStep.output" class="analysis-value-group">
                <div class="analysis-value-head"><strong>输出</strong><span>{{ valueDescription(selectedStep.output) }}</span><button type="button" class="analysis-link" @click="copyValue(selectedStep.output)">{{ copyLabel(selectedStep.output, '输出') }}</button></div>
                <textarea :value="selectedOutputPreview" :rows="previewRows(selectedOutputPreview, 12)" readonly aria-label="步骤输出" class="analysis-value themed-textarea" spellcheck="false" />
              </div>
            </template>
          </template>
          </el-scrollbar>

          <div class="analysis-baseline">
            <div v-if="draft.baseline" class="analysis-section-head">
              <strong>基准</strong>
              <span class="analysis-muted">{{ formatTime(draft.baseline.createdAt) }} · {{ valueDescription(draft.baseline) }}</span>
              <button type="button" class="analysis-link" :disabled="busy || !ready" @click="clearBaseline">清除</button>
            </div>
            <p v-if="draft.baseline && !baselineMatches" class="analysis-notice">当前步骤或输入格式与基准不同。恢复原方案，或重新设置基准后再对比。</p>
            <div class="analysis-baseline-actions">
              <el-button size="small" :disabled="busy || !output || !ready" @click="pinBaseline">{{ draft.baseline ? '更新基准并保存' : '设为基准并保存' }}</el-button>
              <el-button size="small" :disabled="busy || !output || !baselineMatches" @click="compare">与基准对比 → Diff</el-button>
            </div>
          </div>
        </section>
      </div>
    </div>
  </el-dialog>
</template>

<script setup>
import { computed, nextTick, onDeactivated, ref, watch } from 'vue'
import { Connection, Plus, Check, CopyDocument, Delete, ArrowUp, ArrowDown, Close, CaretRight, InfoFilled, Search, Rank } from '@element-plus/icons-vue'
import AnalysisMagic from './AnalysisMagic.vue'
import { analysisDropSlot, MAX_ANALYSIS_STEPS, placeAnalysisStep } from '@/utils/analysisDrag'
import { useAnalysisWorkspace } from '@/composables/useAnalysisWorkspace'
import AnalysisStepParams from './AnalysisStepParams.vue'
import { codecOps, loadCodecOps } from '@/composables/useCodecOps'
import { loadProtoSchemas } from '@/composables/useProtoSchemas'
import { ANALYSIS_EXAMPLE_INPUT, analysisCatalog, analysisStep, analysisLabel, analysisDiffText, analysisPreview, analysisClipboard } from '@/utils/analysisScheme'
import { createDiffComparison } from '@/composables/useDiffSessions'
import { COMPONENTS } from '@/constants'
import { confirmDialog, confirmDelete } from '@/utils/confirm'
import { copyText } from '@/utils/cryptUtils'
import { toastError, toastSuccess } from '@/utils/notification'

const props = defineProps({ getSource: { type: Function, required: true } })
const emit = defineEmits(['navigate'])
const visible = ref(false)
const comparing = ref(false)
const switchingScheme = ref(false)
const query = ref('')
const stepList = ref(null)
const drag = ref(null)
const dropSlot = ref(-1)
const workspace = useAnalysisWorkspace()
const { schemes, draft, input, source, ready, loadError, error, saving, running, result, selectedResult,
  autoRun, autoPauseReason, previewing, runError, setPanelActive,
  dirty, resultStale, output, baselineMatches, selectedStep, load, selectScheme, acceptSource, save, remove, run, setBaseline } = workspace
const busy = computed(() => saving.value || running.value || comparing.value)
const full = computed(() => draft.value.steps.length >= MAX_ANALYSIS_STEPS)
const staleMessage = computed(() => {
  if (!input.value.length || !draft.value.steps.length) return '请填写输入并添加步骤。'
  if (!autoRun.value || autoPauseReason.value) return '输入或步骤已修改，请重新运行。'
  return previewing.value ? '正在更新预览…' : '等待自动运行…'
})

watch(visible, active => {
  setPanelActive(active)
  if (!active) endDrag()
}, { immediate: true, flush: 'sync' })
onDeactivated(() => { visible.value = false })

function open(snapshot) {
  acceptSource(snapshot)
  visible.value = true
  load()
  void loadCodecOps()
  loadProtoSchemas()
}
defineExpose({ open, isOpen: () => visible.value })

async function allowDiscard() {
  if (!dirty.value) return true
  try { await confirmDialog('当前方案有未保存的修改，切换将丢弃这些修改。', '切换分析方案', { confirmButtonText: '丢弃并切换' }); return true }
  catch { return false }
}
async function switchScheme(id) {
  if (switchingScheme.value || busy.value) return
  switchingScheme.value = true
  try { if (await allowDiscard()) selectScheme(id) }
  finally { switchingScheme.value = false }
}
async function newScheme() {
  if (await allowDiscard()) selectScheme()
}
function takeSource() { acceptSource(props.getSource()) }
function applyMagic({ inputKind, steps }) {
  draft.value.inputKind = inputKind
  draft.value.steps = steps
}

// Keep editors and their focus attached to the same step across reorders, without saving UI IDs.
const stepKeys = new WeakMap()
let nextStepKey = 0
function stepKey(step) {
  if (!stepKeys.has(step)) stepKeys.set(step, ++nextStepKey)
  return stepKeys.get(step)
}
function moveStep(index, direction) {
  const slot = direction < 0 ? index - 1 : index + 2
  draft.value.steps = placeAnalysisStep(draft.value.steps, slot, { from: index })
}
async function appendStep(op) {
  if (busy.value || full.value) return
  const steps = draft.value.steps
  draft.value.steps = placeAnalysisStep(steps, steps.length, { step: newStep(op) })
  await nextTick()
  stepList.value?.lastElementChild?.scrollIntoView({ block: 'nearest' })
}

function startDrag(event, source) {
  if (busy.value || (source.step && full.value)) return event.preventDefault()
  drag.value = source
  // Only this panel can supply steps. Don't export operation parameters or accept external payloads.
  event.dataTransfer.effectAllowed = source.step ? 'copy' : 'move'
  event.dataTransfer.setData('application/x-mercury-analysis-step', '1')
}
function endDrag() {
  drag.value = null
  dropSlot.value = -1
}
function dragOver(event) {
  if (!drag.value || busy.value) return
  event.preventDefault()
  event.dataTransfer.dropEffect = drag.value.step ? 'copy' : 'move'
  dropSlot.value = analysisDropSlot(stepList.value.children, event.clientY)
}
function dragLeave(event) {
  if (!event.currentTarget.contains(event.relatedTarget)) dropSlot.value = -1
}
function dropStep(event) {
  if (!drag.value) return
  event.preventDefault()
  if (!busy.value) {
    const slot = analysisDropSlot(stepList.value.children, event.clientY)
    draft.value.steps = placeAnalysisStep(draft.value.steps, slot, drag.value)
  }
  endDrag()
}
function useExample() {
  draft.value.steps = ['base64_decode', 'decompress', 'protobuf'].map(op => analysisStep(op))
  draft.value.inputKind = 'text'
  acceptSource({ text: ANALYSIS_EXAMPLE_INPUT, label: '内置示例 · field 1 = 150，field 2 = "hello"' })
  if (!draft.value.name) draft.value.name = 'Base64 压缩报文解析'
}
const catalog = computed(() => analysisCatalog(codecOps.value))
const groups = computed(() => {
  const keyword = query.value.trim().toLowerCase()
  if (!keyword) return catalog.value
  return catalog.value.map(({ label, items }) => ({
    label,
    items: items.filter(item => [label, item.label, item.op, item.description].some(text => text.toLowerCase().includes(keyword))),
  })).filter(group => group.items.length)
})
const specOf = op => codecOps.value.find(item => item.id === op)
const newStep = op => analysisStep(op, specOf(op))
const operationDescription = op => catalog.value.flatMap(group => group.items).find(item => item.op === op)?.description || ''
const valueDescription = value => value ? `${value.kind === 'bytes' ? 'Hex' : 'UTF-8'} · ${value.size.toLocaleString()} 字节` : ''
const selectedInputPreview = computed(() => selectedStep.value ? analysisPreview(selectedStep.value.input) : '')
const selectedOutputPreview = computed(() => selectedStep.value?.output ? analysisPreview(selectedStep.value.output) : '')
const previewRows = (text, max) => Math.min(Math.max(text ? text.split('\n').length : 1, 2), max)
const formatTime = timestamp => new Date(timestamp).toLocaleString('zh-CN')
const copyLabel = (value, label) => value.kind === 'text' && value.text.includes('\0') ? `含 NUL · 复制${label} Hex` : `复制完整${label}`
async function saveScheme(copy = false) { if (await save({ copy })) toastSuccess(copy ? '已保存方案副本' : '分析方案已保存') }
async function pinBaseline() { if (await setBaseline()) toastSuccess('基准结果和分析方案已保存') }
async function clearBaseline() { if (await save({ baseline: null })) toastSuccess('基准已清除') }
async function deleteScheme() {
  try { await confirmDelete(`删除「${draft.value.name}」及其基准结果？`, '删除分析方案') }
  catch { return }
  if (await remove()) toastSuccess('分析方案已删除')
}
async function copyValue(value) {
  try {
    const clipboard = analysisClipboard(value)
    if (!await copyText(clipboard.text)) throw new Error('复制失败，请选择结果后手动复制')
    toastSuccess(clipboard.asHex ? '文本含 NUL，已无损复制为 UTF-8 Hex' : '已复制完整内容')
  }
  catch (e) { toastError(String(e?.message || e)) }
}
async function compare() {
  if (busy.value || !output.value || !baselineMatches.value) return
  comparing.value = true
  try {
    await createDiffComparison(`方案 · ${draft.value.name || '未命名'}`, analysisDiffText(draft.value.baseline), analysisDiffText(output.value))
    visible.value = false
    emit('navigate', COMPONENTS.DIFFHEX)
  } catch (e) { error.value = String(e?.message || e) }
  finally { comparing.value = false }
}
</script>

<style scoped>
.analysis-workspace { display: flex; flex-direction: column; gap: 14px; height: 100%; min-height: 0; color: var(--text-color); font-size: 13px; }
.analysis-dialog-heading { display: flex; align-items: center; gap: 10px; margin-right: 12px; }
.analysis-dialog-heading h2 { margin: 0; color: var(--text-color); font-size: 16px; font-weight: 600; line-height: 1.5; }
.analysis-dialog-icon { display: grid; place-items: center; width: 32px; height: 32px; border-radius: 9px; background: var(--primary-muted-bg); color: var(--primary-color); border: 1px solid var(--primary-muted-border); font-size: 18px; }
.analysis-toolbar, .analysis-section-head, .analysis-step-head, .analysis-value-head, .analysis-baseline-actions { display: flex; align-items: center; gap: 8px; }
.analysis-toolbar { flex-wrap: wrap; color: var(--text-color); }
.analysis-scheme-picker { display: flex; align-items: center; gap: 8px; flex: 1 1 240px; min-width: 200px; max-width: 380px; }
.analysis-scheme-picker > .analysis-select { flex: 1; }
.analysis-toolbar-actions { display: flex; align-items: center; gap: 6px; margin-left: auto; flex-wrap: wrap; }
.analysis-toolbar-actions .el-button + .el-button, .analysis-baseline-actions .el-button + .el-button { margin-left: 0; }
.analysis-toolbar-sep { width: 1px; height: 16px; margin: 0 2px; background: var(--divider-color); flex-shrink: 0; }
.analysis-delete-btn:not(.is-disabled) {
  --el-button-hover-text-color: var(--danger-text);
  --el-button-hover-bg-color: var(--danger-muted-bg);
  --el-button-hover-border-color: var(--danger-muted-border);
}
.analysis-dirty { display: inline-flex; align-items: center; gap: 5px; flex-shrink: 0; padding: 2px 8px; border-radius: 999px; background: var(--status-warning-bg); color: var(--status-warning-fg); white-space: nowrap; font-size: 11px; line-height: 1.6; }
.analysis-dirty::before { content: ''; width: 5px; height: 5px; border-radius: 50%; background: currentColor; }
.analysis-columns { display: grid; grid-template-columns: minmax(172px, .58fr) minmax(315px, 1fr) minmax(343px, 1.35fr); grid-template-rows: minmax(0, 1fr); gap: 12px; min-height: 0; flex: 1; }
.analysis-library, .analysis-config-scroll, .analysis-results { box-sizing: border-box; min-width: 0; min-height: 0; border: 1px solid var(--divider-color); border-radius: 10px; background: var(--surface-card); }
.analysis-library { display: flex; flex-direction: column; gap: 10px; padding: 12px 0 6px; }
.analysis-library > .analysis-section-head { padding: 0 12px; }
.analysis-library > .el-input { width: auto; margin: 0 10px; }
.analysis-operation-scroll { flex: 1; min-height: 0; }
.analysis-group { padding: 0 8px; }
.analysis-group h3 { position: sticky; top: 0; z-index: 1; margin: 0; padding: 7px; background: var(--surface-card); color: var(--secondary-text); font-size: 11px; font-weight: 500; }
.analysis-group + .analysis-group { margin-top: 6px; border-top: 1px solid var(--divider-color); }
.analysis-operation { display: flex; align-items: center; justify-content: space-between; gap: 4px; width: 100%; padding: 7px; border: 0; border-radius: 6px; background: transparent; color: var(--text-color); cursor: grab; font: inherit; font-size: 12px; text-align: left; }
.analysis-operation > span { overflow-wrap: anywhere; }
.analysis-operation .el-icon { color: var(--secondary-text); flex-shrink: 0; }
.analysis-operation:enabled:is(:focus-visible, :hover) { color: var(--primary-color); background: var(--primary-muted-bg); }
.analysis-operation:enabled:active { cursor: grabbing; }
.analysis-config-scroll :deep(.el-scrollbar__view) { min-height: 100%; display: flex; }
.analysis-config { border: 0; padding: 12px; margin: 0; min-width: 0; display: flex; flex: 1; flex-direction: column; gap: 12px; }
.analysis-config .analysis-metadata { flex-direction: row; align-items: center; gap: 10px; }
.analysis-metadata > span { flex-shrink: 0; }
.analysis-count { display: inline-block; padding: 2px 6px; margin-left: 4px; border-radius: 5px; background: var(--primary-muted-bg); color: var(--primary-color); font-size: 10px; font-weight: 500; }
.analysis-steps-card { display: flex; flex: 1; flex-direction: column; gap: 10px; border-block: 1px solid var(--divider-color); padding: 12px 0; }
.analysis-empty-steps { display: flex; flex: 1; flex-direction: column; align-items: center; justify-content: center; min-height: 115px; text-align: center; border: 1px dashed var(--border-color); border-radius: 8px; padding: 12px; gap: 8px; font-size: 12px; color: var(--secondary-text); }
.analysis-empty-steps .el-icon { font-size: 20px; color: var(--primary-color); }
.analysis-empty-steps strong { color: var(--text-color); }
.analysis-empty-steps.drop-active { background: var(--primary-muted-bg); border-color: var(--primary-color); }
.analysis-notes > summary, .analysis-step-input > summary { cursor: pointer; color: var(--secondary-text); font-size: 12px; }
.analysis-step-input .analysis-link { margin: 8px 0 6px; }
.analysis-notes > summary .analysis-muted { margin-left: 4px; font-size: 11px; }
.analysis-notes[open] > summary { margin-bottom: 10px; }
.analysis-field { display: flex; flex-direction: column; gap: 6px; font-size: 13px; }
.analysis-field > span:first-child { font-weight: 500; }
.analysis-source { max-width: 100%; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--secondary-text); font-size: 12px; }
.analysis-select.analysis-kind { width: 116px; margin: 0 auto 0 2px; }
.analysis-select.analysis-kind :deep(.el-select__wrapper) { min-height: 25px; }
input, textarea { box-sizing: border-box; border: 1px solid var(--border-color); border-radius: var(--ui-radius); background: var(--input-bg); color: var(--text-color); font: inherit; font-size: 12px; width: 100%; padding: 6px 8px; min-width: 0; transition: border-color .15s; }
input:hover, textarea:hover { border-color: var(--primary-muted-border); }
input { min-height: 32px; }
input:focus-visible, textarea:focus-visible, button:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: 1px; }
.analysis-select { width: 100%; min-width: 0; }
.analysis-select :deep(.el-select__wrapper) { min-height: 32px; padding: 4px 9px; border-radius: 6px; background: var(--input-bg); box-shadow: 0 0 0 1px var(--border-color) inset; transition: box-shadow .15s, background-color .15s; }
.analysis-select :deep(.el-select__wrapper.is-hovering:not(.is-disabled)) { box-shadow: 0 0 0 1px var(--primary-muted-border) inset; }
.analysis-select :deep(.el-select__wrapper.is-focused) { box-shadow: 0 0 0 1px var(--primary-color) inset; }
.analysis-select :deep(.el-select__selected-item), .analysis-select :deep(.el-select__input) { font-size: 12px; line-height: 20px; }
.analysis-select :deep(.el-select__caret) { font-size: 12px; color: var(--secondary-text); }
textarea { resize: vertical; }
.analysis-input { height: clamp(68px, 12vh, 120px); min-height: 64px; max-height: 44vh; font: 12px/1.6 var(--font-mono); }
.analysis-section-head { justify-content: space-between; }
.analysis-step-list { list-style: none; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 10px; }
.analysis-step-list:empty { display: none; }
.analysis-step { position: relative; padding: 9px 10px; border: 1px solid var(--divider-color); border-radius: 8px; background: var(--bg-color); transition: border-color .15s; }
.analysis-step:hover { border-color: var(--primary-muted-border); }
.analysis-step.is-moving { opacity: .6; }
.analysis-step.drop-before::before, .drop-last > .analysis-step:last-child::after { content: ''; position: absolute; inset-inline: 0; height: 2px; background: var(--primary-color); border-radius: 1px; }
.analysis-step.drop-before::before { top: -7px; }
.drop-last > .analysis-step:last-child::after { bottom: -7px; }
.analysis-number { display: grid; place-items: center; background: var(--primary-muted-bg); color: var(--primary-color); font: 12px var(--font-mono); width: 24px; height: 28px; border-radius: 6px; flex-shrink: 0; user-select: none; cursor: grab; }
.analysis-number:active { cursor: grabbing; }
.analysis-number .el-icon, .analysis-number:hover > span { display: none; }
.analysis-number:hover .el-icon { display: inline-flex; font-size: 15px; }
.analysis-drag-tip { text-align: center; }
.is-dragging .analysis-drag-tip { color: var(--primary-color); }
.analysis-step-head > .analysis-select { flex: 1; }
.analysis-step-head { gap: 5px; }
.analysis-step-head > button { display: grid; place-items: center; width: 24px; height: 26px; flex-shrink: 0; border-radius: 5px; background: transparent; border: 0; color: var(--secondary-text); cursor: pointer; padding: 0; font-size: 13px; transition: color .15s, background-color .15s; }
.analysis-step-head > button:hover:enabled { color: var(--primary-color); background: var(--primary-muted-bg); }
.analysis-step-head > button.analysis-step-remove:hover:enabled { color: var(--danger-text); background: var(--danger-muted-bg); }
.analysis-alphabet { display: flex; align-items: center; gap: 8px; margin: 8px 0 0 25px; font-size: 12px; color: var(--secondary-text); }
.analysis-alphabet > span { flex-shrink: 0; font-size: 11px; }
.analysis-alphabet > .analysis-select { flex: 1; }
.analysis-alphabet :deep(.el-select__wrapper) { min-height: 28px; padding-top: 2px; padding-bottom: 2px; }
.analysis-step-description { display: block; margin: 7px 0 0 25px; font-size: 11px; color: var(--secondary-text); line-height: 1.6; }
.analysis-results { display: flex; flex-direction: column; overflow-y: auto; }
.analysis-data { display: flex; flex-direction: column; flex-shrink: 0; gap: 6px; padding: 10px 12px; }
.analysis-data :deep(.magic) { margin-top: 0; }
.analysis-run-head { flex-shrink: 0; flex-wrap: wrap; padding: 9px 12px; border-block: 1px solid var(--divider-color); background: var(--bg-color); }
.analysis-auto { display: inline-flex; align-items: center; gap: 6px; margin-left: auto; font-size: 12px; cursor: pointer; }
.analysis-auto-pause { color: var(--status-warning-fg); background: var(--status-warning-bg); padding: 6px 12px; font-size: 12px; }
.analysis-result-scroll { min-height: 186px; flex: 1; height: auto; }
.analysis-result-scroll :deep(.analysis-result-body) { box-sizing: border-box; display: flex; flex-direction: column; gap: 8px; min-height: 100%; padding: 10px 12px; }
.analysis-muted { color: var(--secondary-text); font-size: 12px; font-weight: 400; }
.analysis-empty { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; flex: 1; min-height: 140px; text-align: center; color: var(--secondary-text); font-size: 12px; line-height: 1.6; padding: 12px; }
.analysis-empty > strong { color: var(--text-color); font-size: 13px; }
.analysis-empty > span:last-child { max-width: 260px; }
.analysis-empty-symbol { border: 1px solid var(--primary-muted-border); border-radius: 12px; width: 42px; height: 42px; line-height: 40px; font-size: 25px; color: var(--primary-color); background: var(--primary-muted-bg); margin-bottom: 2px; }
.analysis-empty-small { font-size: 12px; line-height: 1.7; color: var(--secondary-text); margin: 12px; }
.analysis-workspace > .analysis-error { max-height: 15vh; overflow: auto; }
.analysis-error, .analysis-notice, .analysis-success { padding: 10px 12px; border-radius: 6px; font-size: 12px; line-height: 1.6; overflow-wrap: anywhere; }
.analysis-error { color: var(--status-error-fg); background: var(--status-error-bg); }
.analysis-notice { color: var(--status-warning-fg); background: var(--status-warning-bg); }
.analysis-stale-notice { display: flex; align-items: flex-start; gap: 7px; padding: 8px 10px; }
.analysis-stale-notice > .el-icon { flex-shrink: 0; margin-top: 3px; }
.analysis-success { color: var(--status-success-fg); background: var(--status-success-bg); }
.analysis-result-tabs { display: flex; flex-wrap: wrap; gap: 6px; }
.analysis-result-tabs > button { display: inline-flex; align-items: center; gap: 6px; border: 1px solid var(--divider-color); background: var(--bg-color); color: var(--secondary-text); border-radius: 7px; padding: 6px 10px; cursor: pointer; font: inherit; font-size: 12px; transition: color .15s, border-color .15s, background-color .15s; }
.analysis-result-tabs > button:hover { border-color: var(--primary-muted-border); background: var(--tree-hover); color: var(--text-color); }
.analysis-result-tabs > button.active { border-color: var(--primary-color); background: var(--primary-muted-bg); color: var(--primary-color); font-weight: 600; }
.analysis-result-tabs > button.failed { color: var(--danger-text); }
.analysis-result-tabs > button.failed.active { border-color: var(--danger-muted-border); background: var(--danger-muted-bg); }
.analysis-tab-dot { width: 6px; height: 6px; flex-shrink: 0; border-radius: 50%; background: var(--status-success-fg); }
.analysis-result-tabs > button.failed .analysis-tab-dot { background: var(--danger-text); }
.analysis-tab-failed { font-size: 11px; font-weight: 500; opacity: .85; }
.analysis-step-summary { margin: 0; color: var(--secondary-text); font-size: 12px; line-height: 1.6; overflow-wrap: anywhere; }
.analysis-step-summary.is-error { color: var(--danger-text); }
.analysis-value-group { display: flex; flex-direction: column; gap: 6px; }
.analysis-value-head { font-size: 12px; flex-wrap: wrap; }
.analysis-value-head > span { color: var(--secondary-text); }
.analysis-value-head > button { margin-left: auto; }
.analysis-value { resize: vertical; min-height: 56px; height: auto; flex-shrink: 0; font: 12px/1.65 var(--font-mono); white-space: pre; }
.analysis-link { background: transparent; border: 0; padding: 0; border-radius: 4px; font: inherit; font-size: 12px; color: var(--primary-color); cursor: pointer; white-space: nowrap; }
.analysis-link:hover:enabled { text-decoration: underline; }
button:disabled, fieldset:disabled button { opacity: .5; cursor: default; }
.analysis-baseline { flex-shrink: 0; padding: 10px 12px; border-top: 1px solid var(--divider-color); background: color-mix(in srgb, var(--bg-color) 50%, transparent); }
.analysis-baseline .analysis-section-head { margin-bottom: 8px; flex-wrap: wrap; }
.analysis-baseline > p { line-height: 1.6; margin: 6px 0 10px; }
.analysis-baseline-actions { flex-wrap: wrap; justify-content: flex-end; }
@media (max-width: 959px) {
  .analysis-columns { grid-template-columns: minmax(300px, 1fr) minmax(320px, 1.2fr); grid-template-rows: minmax(166px, 34%) minmax(0, 1fr); }
  .analysis-results { grid-column: 2; grid-row: 1 / 3; }
  .analysis-library { display: grid; grid-template-columns: auto minmax(0, 1fr); grid-template-rows: auto 1fr; gap: 6px 0; padding-top: 8px; }
  .analysis-library .analysis-muted { display: none; }
  .analysis-operation-scroll { grid-column: 1 / -1; }
  .analysis-group { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); }
  .analysis-group h3 { grid-column: 1 / -1; }
}
@media (max-width: 720px) {
  .analysis-columns { display: flex; flex-direction: column; overflow-y: auto; }
  .analysis-library { flex: 0 0 200px; }
  .analysis-config-scroll { height: auto; flex-shrink: 0; }
  .analysis-results { min-height: 580px; }
  .analysis-scheme-picker { min-width: 140px; flex-basis: 140px; }
  .analysis-toolbar-actions { width: 100%; margin-left: 0; }
}
@media (max-width: 430px) {
  .analysis-dialog-icon, .analysis-toolbar-sep { display: none; }
  .analysis-config { padding: 8px; }
  .analysis-config :deep(.analysis-step-params) { margin-left: 0; }
  .analysis-config :deep(.op-params) { grid-template-columns: minmax(0, 1fr); }
  .analysis-library .analysis-group { grid-template-columns: minmax(0, 1fr); }
}
</style>

<style>
.analysis-dialog.el-dialog { display: flex; flex-direction: column; height: min(840px, calc(100vh - 40px)); padding: 0; overflow: hidden; background: var(--dialog-solid-bg); border: 1px solid var(--border-color); border-radius: 14px; }
.analysis-dialog .el-dialog__header { flex-shrink: 0; margin-right: 0; padding: 12px 56px 12px 16px; border-bottom: 1px solid var(--divider-color); }
.analysis-dialog .el-dialog__headerbtn { top: 12px; right: 12px; width: 32px; height: 32px; border-radius: 7px; }
.analysis-dialog .el-dialog__headerbtn:hover { background: var(--tree-hover); }
.analysis-dialog .el-dialog__body { flex: 1; min-height: 0; overflow: hidden; padding: 12px 14px 14px; }
.analysis-dialog .analysis-scroll-wrap { overflow-x: hidden; }
.analysis-dialog .el-scrollbar__wrap--hidden-default, .analysis-select-popper .el-scrollbar__wrap--hidden-default { scrollbar-width: none !important; }
.analysis-dialog .el-scrollbar__wrap--hidden-default::-webkit-scrollbar, .analysis-select-popper .el-scrollbar__wrap--hidden-default::-webkit-scrollbar { display: none !important; width: 0 !important; height: 0 !important; }
.analysis-select-popper.el-popper { border: 1px solid var(--border-color); border-radius: 9px; background: var(--menu-bg); color: var(--menu-text-color); max-width: calc(100vw - 64px); }
.analysis-select-popper .el-select-dropdown { background: transparent; border-radius: inherit; }
.analysis-select-popper .el-select-dropdown__list { padding: 5px 0; }
.analysis-select-popper .el-select-dropdown__item { position: relative; margin: 2px 5px; padding: 0 28px 0 10px; height: 32px; line-height: 32px; border-radius: 5px; color: var(--menu-text-color); font-size: 12px; font-weight: 400; }
.analysis-select-popper .el-select-dropdown__item.is-hovering { background: var(--menu-hover-bg); color: var(--text-color); }
.analysis-select-popper .el-select-dropdown__item.is-selected { background: var(--primary-muted-bg); color: var(--primary-color); font-weight: 500; }
.analysis-select-popper .el-select-dropdown__item.is-selected::after { content: '✓'; position: absolute; right: 10px; top: 50%; transform: translateY(-50%); font-size: 12px; color: var(--primary-color); }
.analysis-operation-popper { width: 308px; }
.analysis-select-popper .el-select-dropdown__item.analysis-operation-option { display: flex; flex-direction: column; justify-content: center; gap: 3px; height: auto; min-height: 50px; padding-top: 7px; padding-bottom: 7px; line-height: 1.45; white-space: normal; }
.analysis-option-title { font-size: 12px; }
.analysis-option-description { font-size: 11px; font-weight: 400; color: var(--secondary-text); }
@media (max-width: 720px) {
  .analysis-dialog.el-dialog { width: calc(100vw - 20px); height: calc(100vh - 20px); }
  .analysis-dialog .el-dialog__body { padding: 8px; }
}
.analysis-step-params { margin: 6px 0 2px 30px; }
</style>
