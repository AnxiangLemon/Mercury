<template>
  <div class="crypt-body">
    <div class="tool-card">
      <div class="card-toolbar">
        <button
          v-for="tool in extension.codecTools"
          :key="tool.id"
          type="button"
          class="card-type-btn"
          :class="{ active: activeToolID === tool.id }"
          :aria-pressed="activeToolID === tool.id"
          @click="activeToolID = tool.id"
        >
          {{ tool.label }}
        </button>
      </div>

      <div class="tool-workspace">
        <div class="tool-pane">
          <div class="panel-header">
            <span class="panel-title">输入</span>
            <div class="panel-header-right">
              <div v-for="choice in activeTool.choices" :key="choice.id" role="group" :aria-label="choice.label" class="extension-choices">
                <button
                  v-for="{ value, label } in choice.values"
                  :key="value"
                  type="button"
                  class="extension-choice"
                  :class="{ active: activeOptions[choice.id] === value }"
                  :aria-pressed="activeOptions[choice.id] === value"
                  @click="activeOptions[choice.id] = value"
                >
                  {{ label }}
                </button>
              </div>
              <el-button
                v-for="(action, index) in activeTool.actions"
                :key="action.id"
                size="small"
                :class="index === 0 ? 'btn-accent' : 'btn-outline'"
                :loading="loadingAction === action.id"
                :disabled="!!loadingAction"
                @click="runAction(action)"
              >
                {{ action.label }}
              </el-button>
              <el-button size="small" class="btn-outline" @click="clear">清空</el-button>
            </div>
          </div>
          <el-input v-model="input" type="textarea" class="panel-textarea" resize="none" />
        </div>

        <div class="tool-pane">
          <div class="panel-header">
            <span class="panel-title">输出</span>
            <div class="panel-header-right">
              <el-button v-if="activeTool.canSwap" size="small" class="btn-outline" :disabled="!output" @click="swap">
                交换
              </el-button>
              <el-button size="small" class="copy-btn" :disabled="!output" @click="copyValue(output)">
                复制
              </el-button>
            </div>
          </div>
          <el-input v-model="output" type="textarea" class="panel-textarea" readonly resize="none" placeholder="—" />
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, reactive, ref } from 'vue'
import { STATUS_TYPE } from '@/composables/appStatus'
import { useCryptCommon } from '@/composables/useCryptCommon'
import { runLocalExtensionAction } from '@/services/localExtensions'
import { reportOperationError, showNotification, toastWarning } from '@/utils/notification'

const props = defineProps({ extension: { type: Object, required: true } })

const { copyValue } = useCryptCommon()
const activeToolID = ref(props.extension.codecTools[0].id)
const activeTool = computed(() => props.extension.codecTools.find((tool) => tool.id === activeToolID.value))
const optionsByTool = reactive(Object.fromEntries(props.extension.codecTools.map((tool) => [
  tool.id,
  Object.fromEntries((tool.choices ?? []).map((choice) => [choice.id, choice.values[0].value])),
])))
const activeOptions = computed(() => optionsByTool[activeToolID.value])
const input = ref('')
const output = ref('')
const loadingAction = ref('')

async function runAction(action) {
  if (loadingAction.value) return
  if (!input.value.trim()) {
    toastWarning('请输入要处理的数据')
    return
  }
  const actionLabel = `${activeTool.value.label} ${action.label}`
  loadingAction.value = action.id
  try {
    output.value = await runLocalExtensionAction(props.extension.id, action.id, input.value, { ...activeOptions.value })
    showNotification({ message: action.successMessage || `${actionLabel}完成`, type: STATUS_TYPE.SUCCESS })
  } catch (error) {
    output.value = reportOperationError(actionLabel, error)
  } finally {
    loadingAction.value = ''
  }
}

function swap() {
  const previousInput = input.value
  input.value = output.value
  output.value = previousInput
}

function clear() {
  input.value = ''
  output.value = ''
}
</script>

<style scoped>
.extension-choices {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  margin-right: 4px;
  padding: 2px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
}

.extension-choice {
  padding: 2px 8px;
  border: none;
  border-radius: 3px;
  background: transparent;
  color: var(--secondary-text);
  font-size: 12px;
  line-height: 1.4;
  cursor: pointer;
}

.extension-choice:hover {
  color: var(--editor-text-color);
}

.extension-choice.active {
  background: var(--primary-muted-bg, color-mix(in srgb, var(--primary-color) 18%, transparent));
  color: var(--primary-color);
  font-weight: 600;
}
</style>
