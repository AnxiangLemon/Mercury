<template>
  <div class="ops-panel">
    <div class="card-section ops-section">
      <div class="ops-head">
        <el-radio-group v-if="ops.length > 1" v-model="opId" size="small" class="mode-radio" aria-label="操作">
          <el-radio-button v-for="item in ops" :key="item.id" :value="item.id">{{ item.label }}</el-radio-button>
        </el-radio-group>
        <el-button size="small" class="btn-accent" :loading="loading" :disabled="!op" @click="run">运行</el-button>
      </div>
      <CodecOpParams v-if="op" :key="op.id" v-model="params" :params="op.params || []" />
    </div>
    <div class="tool-workspace ops-workspace">
      <div class="tool-pane">
        <div class="panel-header">
          <span class="panel-title">输入</span>
          <div class="panel-header-right">
            <el-radio-group v-model="inputKind" size="small" class="mode-radio">
              <el-radio-button value="hex">Hex</el-radio-button>
              <el-radio-button value="base64">Base64</el-radio-button>
              <el-radio-button value="text">文本</el-radio-button>
            </el-radio-group>
            <el-button size="small" class="btn-outline" @click="input = ''">清空</el-button>
          </div>
        </div>
        <el-input v-model="input" type="textarea" class="panel-textarea" resize="none" spellcheck="false" aria-label="输入" />
      </div>
      <div class="tool-pane tool-pane-results">
        <div class="panel-header">
          <span class="panel-title">输出<span v-if="result" class="ops-size"> · {{ result.size.toLocaleString() }} 字节</span></span>
          <div class="panel-header-right">
            <el-radio-group v-model="outputKind" size="small" class="mode-radio">
              <el-radio-button value="hex">Hex</el-radio-button>
              <el-radio-button value="base64">Base64</el-radio-button>
              <el-radio-button value="text">文本</el-radio-button>
            </el-radio-group>
            <el-button size="small" class="copy-btn" :disabled="!output" @click="copyValue(output)">复制</el-button>
            <CodecResultMenu :text="output" :kind="outputKind" :disabled="!result || loading" />
          </div>
        </div>
        <p v-if="error" class="ops-error" role="alert">{{ error }}</p>
        <el-input v-else :model-value="output" type="textarea" class="panel-textarea" readonly resize="none" placeholder="结果将显示在这里" aria-label="输出" />
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, onMounted, ref, watch } from 'vue'
import * as Native from '../../desktop/api.js'
import CodecOpParams from './CodecOpParams.vue'
import CodecResultMenu from './CodecResultMenu.vue'
import { codecOps, loadCodecOps } from '@/composables/useCodecOps'
import { useCryptCommon } from '@/composables/useCryptCommon'
import { defaultParams } from '@/utils/analysisScheme'
import { parseHexInput } from '@/utils/codecBytes'
import { bytesToBase64 } from '@/utils/responseFormat'

const props = defineProps({ ids: { type: /** @type {import('vue').PropType<string[]>} */ (Array), required: true } })
const { copyValue } = useCryptCommon()
const opId = ref(props.ids[0])
const params = ref({})
const input = ref('')
const inputKind = ref('text')
const outputKind = ref('hex')
const result = ref(null)
const error = ref('')
const loading = ref(false)

const ops = computed(() => props.ids.map((id) => codecOps.value.find((item) => item.id === id)).filter(Boolean))
const op = computed(() => ops.value.find((item) => item.id === opId.value))
const output = computed(() => {
  if (!result.value) return ''
  if (outputKind.value === 'text') return result.value.text
  return outputKind.value === 'hex' || !result.value.hex ? result.value.hex : bytesToBase64(parseHexInput(result.value.hex))
})

watch(op, (value) => {
  params.value = defaultParams(value)
  result.value = null
  error.value = ''
}, { immediate: true })

async function run() {
  loading.value = true
  error.value = ''
  result.value = null
  try {
    result.value = await Native.RunCodecOp(opId.value, { ...params.value }, input.value, inputKind.value)
    outputKind.value = result.value.kind === 'text' ? 'text' : outputKind.value === 'text' ? 'hex' : outputKind.value
  } catch (e) {
    error.value = e?.message || String(e)
  } finally {
    loading.value = false
  }
}

onMounted(loadCodecOps)
defineExpose({
  selectOp: (id) => { opId.value = id },
  acceptResult: (payload) => {
    inputKind.value = payload.kind
    input.value = payload.text
  },
})
</script>

<style scoped>
.ops-panel { flex: 1; min-height: 0; display: flex; flex-direction: column; }
.ops-section { flex-shrink: 0; display: flex; flex-direction: column; gap: 10px; max-height: 45%; overflow: auto; }
.ops-head { display: flex; flex-wrap: wrap; gap: 8px; }
.ops-workspace { flex: 1; min-height: 0; }
.ops-size { font-weight: 400; color: var(--secondary-text); }
.ops-error { margin: 0; padding: 12px; font-size: 13px; color: var(--status-error-fg); overflow-wrap: anywhere; }
</style>
