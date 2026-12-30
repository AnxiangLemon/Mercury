<template>
  <div class="tool-workspace">
    <div class="tool-workspace">
      <div class="tool-pane">
        <div class="panel-header">
          <span class="panel-title">输入</span>
          <div class="panel-header-right">
            <el-radio-group v-if="mode === 'decompress'" v-model="inputKind" size="small" class="mode-radio">
              <el-radio-button label="hex">Hex</el-radio-button>
              <el-radio-button label="base64">Base64</el-radio-button>
            </el-radio-group>
            <el-button size="small" class="btn-accent" :loading="loading" @click="run">{{ mode === 'hex' ? '整理' : '解压' }}</el-button>
            <el-button size="small" class="btn-outline" @click="input = ''">清空</el-button>
          </div>
        </div>
        <el-input v-model="input" type="textarea" class="panel-textarea" resize="none" spellcheck="false"
          :placeholder="mode === 'hex' ? '支持 1234、0x12, 0x34、\\x12\\x34、[18,52]' : '输入压缩数据，自动识别 Gzip / Zlib / Deflate 等格式'" />
      </div>
      <div class="tool-pane">
        <div class="panel-header">
          <span class="panel-title">输出</span>
          <div class="panel-header-right">
            <el-select v-model="outputFormat" size="small" style="width: 106px" aria-label="输出格式">
              <el-option v-for="option in formats" :key="option.value" :value="option.value" :label="option.label" />
            </el-select>
            <CodecResultMenu :text="canonicalHex" :display-text="output" kind="hex" :disabled="loading" />
            <el-button size="small" class="copy-btn" :disabled="!output || loading" @click="copyValue(output)">复制</el-button>
          </div>
        </div>
        <el-input :model-value="output" type="textarea" class="panel-textarea" resize="none" readonly spellcheck="false" />
        <div v-if="error || displayError || summary" class="codec-byte-info" role="status">{{ error || displayError || summary }}</div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { useCodecBytes } from '@/composables/useCodecBytes'
import { useCryptCommon } from '@/composables/useCryptCommon'
import CodecResultMenu from './CodecResultMenu.vue'

const props = defineProps({ mode: { type: String, required: true } })
const { copyValue } = useCryptCommon()
const { input, inputKind, outputFormat, loading, error, summary, formats, canonicalHex, output, displayError, run, acceptResult } = useCodecBytes(props.mode)
defineExpose({ acceptResult })
</script>
