<template>
  <div class="crypt-body">
    <div class="tool-card">
      <div class="card-toolbar">
        <button
          v-for="t in encodeTypes"
          :key="t.name"
          type="button"
          class="card-type-btn"
          :class="{ active: encodeType === t.name }"
          @click="encodeType = t.name"
        >
          {{ t.label }}
        </button>
      </div>

      <CryptBytesTab v-show="encodeType === 'hex'" ref="hexRef" mode="hex" />
      <CryptBytesTab v-show="encodeType === 'decompress'" ref="decompressRef" mode="decompress" />
      <keep-alive>
        <CryptOpsPanel v-if="sectionOps" :key="encodeType" ref="opsRef" :ids="sectionOps" />
      </keep-alive>
      <div v-if="!sectionOps && !['hex', 'decompress'].includes(encodeType)" class="tool-workspace">
        <div class="tool-pane">
          <div class="panel-header">
            <span class="panel-title">输入</span>
            <div class="panel-header-right">
              <el-checkbox v-if="encodeType === 'url'" v-model="urlComponent" size="small">
                encodeURIComponent
              </el-checkbox>
              <el-checkbox v-else-if="encodeType === 'unicode'" v-model="unicodeAsciiOnly" size="small">
                仅非 ASCII
              </el-checkbox>
              <template v-if="encodeType === 'base64'">
                <el-button size="small" class="btn-accent" @click="encodeBase64">编码</el-button>
                <el-button size="small" class="btn-outline" @click="decodeBase64">解码</el-button>
              </template>
              <template v-else-if="encodeType === 'url'">
                <el-button size="small" class="btn-accent" @click="doUrlEncode">编码</el-button>
                <el-button size="small" class="btn-outline" @click="doUrlDecode">解码</el-button>
              </template>
              <template v-else-if="encodeType === 'unicode'">
                <el-button size="small" class="btn-accent" @click="doUnicodeEncode">转为 \\u</el-button>
                <el-button size="small" class="btn-outline" @click="doUnicodeDecode">解析转义</el-button>
              </template>
              <template v-else-if="encodeType === 'json'">
                <el-button size="small" class="btn-accent" @click="doJsonFormat">格式化</el-button>
                <el-button size="small" class="btn-outline" @click="doJsonMinify">压缩</el-button>
              </template>
              <template v-else>
                <el-button size="small" class="btn-accent" @click="doXmlFormat">格式化</el-button>
                <el-button size="small" class="btn-outline" @click="doXmlMinify">压缩</el-button>
              </template>
              <el-button size="small" class="btn-outline" @click="clearEncode">清空</el-button>
              <el-radio-group
                v-if="encodeType === 'base64'"
                v-model="base64InputMode"
                size="small"
                class="mode-radio"
              >
                <el-radio-button label="hex">Hex</el-radio-button>
                <el-radio-button label="text">文本</el-radio-button>
              </el-radio-group>
            </div>
          </div>
          <el-input
            v-model="encodeInput"
            type="textarea"
            class="panel-textarea"
            :placeholder="encodeInputPlaceholder"
            resize="none"
          />
        </div>

        <div class="tool-pane">
          <div class="panel-header">
            <span class="panel-title">输出</span>
            <div class="panel-header-right">
              <CodecResultMenu :text="transferOutput.text" :display-text="encodeOutput" :kind="transferOutput.kind" />
              <el-button size="small" class="btn-outline" :disabled="!encodeOutput" @click="swapEncode">交换</el-button>
              <el-button
                size="small"
                class="copy-btn"
                :disabled="!encodeOutput"
                @click="copyValue(encodeOutput)"
              >
                复制
              </el-button>
              <el-radio-group
                v-if="encodeType === 'base64'"
                v-model="base64OutputMode"
                size="small"
                class="mode-radio"
              >
                <el-radio-button label="hex">Hex</el-radio-button>
                <el-radio-button label="text">文本</el-radio-button>
              </el-radio-group>
            </div>
          </div>
          <el-input
            v-model="encodeOutput"
            type="textarea"
            class="panel-textarea"
            resize="none"
          />
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, nextTick, ref } from 'vue'
import CryptOpsPanel from './CryptOpsPanel.vue'
import CryptBytesTab from './CryptBytesTab.vue'
import CodecResultMenu from './CodecResultMenu.vue'
import { payloadBytes, payloadText, formatHexBytes } from '@/utils/codecBytes'
import { useCryptCommon } from '@/composables/useCryptCommon'
import { useCryptEncode } from '@/composables/useCryptEncode'

const { copyValue } = useCryptCommon()
const {
  base64OutputBytes,
  base64Operation,
  encodeTypes,
  encodeType,
  encodeInput,
  encodeOutput,
  base64InputMode,
  base64OutputMode,
  urlComponent,
  unicodeAsciiOnly,
  encodeInputPlaceholder,
  encodeBase64,
  decodeBase64,
  clearEncode,
  doUrlEncode,
  doUrlDecode,
  doUnicodeEncode,
  doUnicodeDecode,
  doJsonFormat,
  doJsonMinify,
  doXmlFormat,
  doXmlMinify,
  swapEncode,
} = useCryptEncode()

const hexRef = ref(null)
const decompressRef = ref(null)
const opsRef = ref(null)
const sectionOps = computed(() => encodeTypes.find((item) => item.name === encodeType.value).ops)
const transferOutput = computed(() => {
  if (encodeType.value === 'base64' && base64OutputBytes.value) {
    return base64Operation.value === 'encode'
      ? { text: new TextDecoder().decode(base64OutputBytes.value), kind: 'base64' }
      : { text: formatHexBytes(base64OutputBytes.value), kind: 'hex' }
  }
  return { text: encodeOutput.value, kind: encodeType.value === 'base64' ? base64OutputMode.value : 'text' }
})
function acceptResult(payload, target) {
  if (target === 'hex' || target === 'decompress') {
    // Convert before switching so invalid input cannot disturb the current pane.
    const hex = formatHexBytes(payloadBytes(payload))
    encodeType.value = target
    ;(target === 'hex' ? hexRef : decompressRef).value.acceptResult({ text: hex, kind: 'hex' })
  } else if (target === 'base64') {
    encodeType.value = target
    base64InputMode.value = payload.kind === 'hex' ? 'hex' : 'text'
    encodeInput.value = payload.text
  } else {
    const text = payloadText(payload)
    encodeType.value = 'json'
    encodeInput.value = text
  }
}
async function openSection(name, op) {
  encodeType.value = name
  await nextTick()
  if (op) opsRef.value.selectOp(op)
}
defineExpose({ acceptResult, openSection })
</script>
