<template>
  <div class="crypt-body">
    <div class="tool-card">
      <div class="card-toolbar">
        <button
          v-for="item in CRYPTO_SECTIONS"
          :key="item.name"
          type="button"
          class="card-type-btn"
          :class="{ active: section === item.name }"
          @click="section = item.name"
        >
          {{ item.label }}
        </button>
      </div>

      <keep-alive>
        <CryptOpsPanel v-if="sectionOps" :key="section" ref="opsRef" :ids="sectionOps" />
      </keep-alive>
      <div v-show="!sectionOps" class="card-section sym-params">
        <div class="card-section-header">
          <span class="card-section-title">参数</span>
          <span class="sym-iv-hint">{{ ivHint }}</span>
        </div>
        <div class="sym-param-grid">
          <label class="sym-field">
            <span>算法</span>
            <el-select v-model="algorithm" size="small">
              <el-option v-for="a in ALGORITHMS" :key="a.value" :label="a.label" :value="a.value" />
            </el-select>
          </label>
          <label class="sym-field">
            <span>模式</span>
            <el-select v-model="mode" size="small">
              <el-option v-for="m in MODES" :key="m" :label="m" :value="m" />
            </el-select>
          </label>
          <label class="sym-field">
            <span>填充</span>
            <el-select v-model="padding" size="small" :disabled="blockStreamMode">
              <el-option v-for="p in PADDINGS" :key="p.value" :label="p.label" :value="p.value" />
            </el-select>
          </label>
          <label class="sym-field">
            <span>输出</span>
            <el-select v-model="output" size="small">
              <el-option v-for="o in OUTPUTS" :key="o.value" :label="o.label" :value="o.value" />
            </el-select>
          </label>
          <div class="sym-field sym-field-wide">
            <span :title="keyInfo">密钥</span>
            <el-input v-model="key" size="small" class="sym-input" placeholder="密钥（Hex 或文本）" clearable spellcheck="false" />
            <el-radio-group v-model="keyKind" size="small" class="sym-kind">
              <el-radio-button label="hex">Hex</el-radio-button>
              <el-radio-button label="text">文本</el-radio-button>
            </el-radio-group>
          </div>
          <div v-if="mode !== 'ECB'" class="sym-field sym-field-wide">
            <span>{{ ivLabel }}</span>
            <el-input
              v-model="iv"
              size="small"
              class="sym-input"
              :placeholder="ivLabel + '（' + (isGcm ? '12 字节' : ivHint.replace('IV 长度：', '')) + '）'"
              clearable
              spellcheck="false"
            />
            <el-radio-group v-model="ivKind" size="small" class="sym-kind">
              <el-radio-button label="hex">Hex</el-radio-button>
              <el-radio-button label="text">文本</el-radio-button>
            </el-radio-group>
            <el-button size="small" class="btn-outline sym-random" @click="randomIv">随机</el-button>
          </div>
          <div v-if="isGcm" class="sym-field sym-field-wide">
            <span>AAD</span>
            <el-input v-model="aad" size="small" class="sym-input" placeholder="附加认证数据（可选）" clearable spellcheck="false" />
            <el-radio-group v-model="aadKind" size="small" class="sym-kind">
              <el-radio-button label="hex">Hex</el-radio-button>
              <el-radio-button label="text">文本</el-radio-button>
            </el-radio-group>
          </div>
          <div v-if="isGcm" class="sym-field sym-field-wide">
            <span>Tag</span>
            <el-input v-model="tag" size="small" class="sym-input" placeholder="认证标签（加密后自动填充；解密可单独填写）" clearable spellcheck="false" />
            <el-radio-group v-model="tagKind" size="small" class="sym-kind">
              <el-radio-button label="hex">Hex</el-radio-button>
              <el-radio-button label="base64">Base64</el-radio-button>
            </el-radio-group>
          </div>
        </div>
        <div class="sym-byte-info" role="status">{{ keyInfo }}</div>
        <details class="sym-key-note"><summary>密钥规则与认证说明</summary><p>
          文本密钥去掉首尾空白后以 UTF-8 计数，3DES 文本要求 24 字节。长度不匹配时按 SHA-256 派生。Hex 密钥必须精确匹配算法长度（AES 16/24/32，SM4 16，DES 8，3DES 16/24 字节）。
          <template v-if="isGcm"> GCM：输出为纯密文，Tag 单独 16 字节；解密时可填 Tag，或把密文||Tag 一并放在输入（Tag 留空）。</template>
        </p></details>
      </div>

      <div v-show="!sectionOps" class="tool-workspace sym-workspace">
        <div class="tool-pane">
          <div class="panel-header">
            <div class="panel-header-left">
              <span class="panel-title">输入</span>
            </div>
            <div class="panel-header-right">
              <el-radio-group v-model="dataKind" size="small" class="mode-radio">
                <el-radio-button label="hex">Hex</el-radio-button>
                <el-radio-button label="base64">Base64</el-radio-button>
                <el-radio-button label="text">文本</el-radio-button>
              </el-radio-group>
              <el-button size="small" class="btn-accent" :loading="loading" @click="doEncrypt">加密</el-button>
              <el-button size="small" class="btn-outline" :loading="loading" @click="doDecrypt">解密</el-button>
              <el-button size="small" class="btn-outline" @click="clearAll">清空</el-button>
            </div>
          </div>
          <el-input
            v-model="data"
            type="textarea"
            class="panel-textarea"
            :placeholder="dataKind === 'hex' ? '输入 Hex' : (dataKind === 'base64' ? '输入 Base64' : '输入文本')"
            resize="none"
            spellcheck="false"
          />
        </div>

        <div class="tool-pane tool-pane-results">
          <div class="panel-header">
            <div class="panel-header-left">
              <span class="panel-title">输出</span>
            </div>
            <div class="panel-header-right">
              <el-button size="small" class="copy-btn" :disabled="!result" @click="copyValue(result)">复制</el-button>
              <CodecResultMenu :text="result" :kind="resultKind" :disabled="!resultValid || loading" />
              <el-button size="small" class="btn-outline" :disabled="!resultValid || loading || !result" @click="swap">交换</el-button>
            </div>
          </div>
          <el-input
            v-model="result"
            type="textarea"
            class="panel-textarea"
            readonly
            resize="none"
            spellcheck="false"
            placeholder="结果将显示在这里"
          />
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, nextTick, ref } from 'vue'
import CryptOpsPanel from './CryptOpsPanel.vue'
import CodecResultMenu from './CodecResultMenu.vue'
import { CRYPTO_SECTIONS } from '@/utils/codecSections'
import { parseHexInput } from '@/utils/codecBytes'
import { useCryptCommon } from '@/composables/useCryptCommon'
import { useCryptSymmetric } from '@/composables/useCryptSymmetric'

const { copyValue } = useCryptCommon()
const {
  ALGORITHMS,
  MODES,
  PADDINGS,
  OUTPUTS,
  algorithm,
  mode,
  padding,
  output,
  key,
  keyKind,
  iv,
  ivKind,
  aad,
  aadKind,
  tag,
  tagKind,
  data,
  dataKind,
  result,
  resultKind,
  resultValid,
  loading,
  blockStreamMode,
  isGcm,
  ivHint,
  ivLabel,
  doEncrypt,
  doDecrypt,
  randomIv,
  swap,
  clearAll,
} = useCryptSymmetric()
const section = ref('block')
const opsRef = ref(null)
const sectionOps = computed(() => CRYPTO_SECTIONS.find((item) => item.name === section.value).ops)
defineExpose({
  // 结果送进当前打开的分区
  acceptResult(payload) {
    if (sectionOps.value) return opsRef.value.acceptResult(payload)
    dataKind.value = payload.kind
    data.value = payload.text
  },
  async openSection(name, op) {
    section.value = name
    await nextTick()
    if (op) opsRef.value.selectOp(op)
  },
})
const keyInfo = computed(() => {
  const expected = { 'AES-128': '16', 'AES-192': '24', 'AES-256': '32', SM4: '16', DES: '8', '3DES': '16 / 24' }[algorithm.value]
  if (!key.value) return `密钥要求：${expected} 字节`
  if (keyKind.value === 'text') {
    const size = new TextEncoder().encode(key.value.trim()).length
    if (!size) return '去掉首尾空白后，文本密钥不能为空'
    const valid = algorithm.value === '3DES' ? size === 24 : size === Number(expected)
    return `文本密钥：${size} 字节${valid ? '' : ' · 长度不匹配，将按 SHA-256 派生'}`
  }
  try { return `Hex 密钥：${parseHexInput(key.value).length} 字节 · 要求 ${expected} 字节` }
  catch (e) { return e.message }
})
</script>

<style scoped>
.sym-params {
  flex-shrink: 0;
}

.sym-iv-hint {
  font-size: 12px;
  color: var(--secondary-text);
}

.sym-param-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 10px 14px;
}

.sym-field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
}

.sym-field > span {
  font-size: 12px;
  color: var(--secondary-text);
}

.sym-field-wide {
  grid-column: span 2;
  flex-direction: row;
  align-items: center;
  gap: 8px;
}

.sym-field-wide > span {
  width: 42px;
  flex-shrink: 0;
}

.sym-input {
  flex: 1;
  min-width: 0;
}

.sym-kind {
  flex-shrink: 0;
}

.sym-random {
  flex-shrink: 0;
}

.sym-key-note {
  margin-top: 10px;
  font-size: 12px;
  color: var(--secondary-text);
  line-height: 1.6;
}

.sym-workspace {
  flex: 1;
  min-height: 0;
}

@media (max-width: 1000px) {
  .sym-param-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .sym-field-wide {
    grid-column: span 2;
  }
}
</style>
