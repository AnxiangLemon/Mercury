<template>
  <div class="crypt-body">
    <div class="tool-card tool-card-scroll jwt-page">
      <ModuleSubNav v-model="jwtMode" :items="[{ key: 'decode', label: '解析 / 验签' }, { key: 'encode', label: '生成 JWT' }]" variant="segmented" keyboard-navigation aria-label="JWT 工作模式" />
      <div v-show="jwtMode === 'decode'">
      <div class="card-section">
        <div class="card-section-header">
          <span class="card-section-title">解析 JWT</span>
          <div class="panel-header-right">
            <el-button size="small" class="btn-outline" @click="clearJwt">清空</el-button>
          </div>
        </div>
        <el-input
          v-model="jwtInput"
          type="textarea"
          class="panel-textarea jwt-input"
          :rows="4"
          resize="none"
          spellcheck="false"
          placeholder="粘贴 JWT，如 eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjMifQ.xxxxxxxx"
        />
        <div v-if="algorithm" class="jwt-alg-bar">
          <span class="jwt-alg-chip">alg: <b>{{ algorithm || '未知' }}</b></span>
          <span v-if="headerObj && headerObj.typ" class="jwt-alg-chip">typ: {{ headerObj.typ }}</span>
          <span v-if="headerObj && headerObj.kid" class="jwt-alg-chip">kid: {{ headerObj.kid }}</span>
        </div>
      </div>

      <template v-if="parts.length >= 2">
        <div class="card-section">
          <div class="card-section-title">解码结果</div>
          <div class="jwt-grid">
            <div class="jwt-grid-item">
              <div class="panel-header">
                <span class="panel-title">Header</span>
                <el-button size="small" class="copy-btn" :disabled="!headerText" @click="copyValue(headerText)">复制</el-button>
              </div>
              <el-input :model-value="headerText" type="textarea" class="jwt-json" readonly resize="none" :rows="6" spellcheck="false" />
            </div>
            <div class="jwt-grid-item">
              <div class="panel-header">
                <span class="panel-title">Payload</span>
                <el-button size="small" class="copy-btn" :disabled="!payloadText" @click="copyValue(payloadText)">复制</el-button>
              </div>
              <el-input :model-value="payloadText" type="textarea" class="jwt-json" readonly resize="none" :rows="6" spellcheck="false" />
            </div>
            <div class="jwt-grid-item">
              <div class="panel-header">
                <span class="panel-title">Signature</span>
                <el-button size="small" class="copy-btn" :disabled="!signatureHex" @click="copyValue(signatureHex)">复制 Hex</el-button>
              </div>
              <el-input :model-value="signatureHex || (signatureB64 ? signatureB64 : '（无签名）')" type="textarea" class="jwt-json" readonly resize="none" :rows="6" spellcheck="false" />
            </div>
          </div>
          <div v-if="claims.length" class="jwt-claims">
            <div class="card-section-title">标准声明</div>
            <div class="jwt-claim-row" v-for="c in claims" :key="c.key">
              <span class="jwt-claim-label">{{ c.label }}</span>
              <span class="jwt-claim-value">{{ c.value }}</span>
            </div>
          </div>
        </div>

        <div class="card-section">
          <div class="card-section-header">
            <span class="card-section-title">验签</span>
            <el-button size="small" class="btn-accent" @click="verify">验证</el-button>
          </div>
          <template v-if="isRsaAlgo">
            <el-input
              v-model="publicKeyInput"
              type="textarea"
              class="panel-textarea"
              :rows="4"
              resize="none"
              spellcheck="false"
              placeholder="粘贴 RSA 公钥（PEM，-----BEGIN PUBLIC KEY----- ...）"
            />
          </template>
          <template v-else-if="algorithm in HS_ALGOS">
            <el-input
              v-model="secretInput"
              class="ts-input-row"
              placeholder="填写 HMAC 密钥（文本）"
              clearable
              show-password
            />
          </template>
          <div v-if="verifyResult" class="jwt-verify" :class="'is-' + verifyResult.status">
            <span class="jwt-verify-dot" />
            {{ verifyResult.message }}
          </div>
        </div>

      </template>

      <div v-else class="jwt-empty-hint">
        输入 JWT 后自动解码 Header / Payload / 签名，并支持 HS 系列验签与 RSA 公钥验签。
      </div>
      </div>
      <div v-show="jwtMode === 'encode'">
        <div class="card-section card-section-last">
          <div class="card-section-header">
            <span class="card-section-title">构造 HS JWT</span>
            <div class="panel-header-right">
              <el-select v-model="encodeAlgo" size="small" style="width: 110px">
                <el-option v-for="a in Object.keys(HS_ALGOS)" :key="a" :label="a" :value="a" />
              </el-select>
              <el-button size="small" class="btn-accent" @click="doEncode">生成</el-button>
              <el-button size="small" class="copy-btn" :disabled="!encodedJwt" @click="copyValue(encodedJwt)">复制 JWT</el-button>
            </div>
          </div>
          <el-input
            v-model="encodePayload"
            type="textarea"
            class="panel-textarea"
            :rows="4"
            resize="none"
            spellcheck="false"
            placeholder="Payload JSON"
          />
          <el-input
            v-model="encodeSecret"
            class="ts-input-row"
            placeholder="HMAC 密钥"
            clearable
            show-password
          />
          <el-input
            :model-value="encodedJwt"
            type="textarea"
            class="panel-textarea"
            :rows="3"
            readonly
            resize="none"
            spellcheck="false"
            placeholder="生成的 JWT 将显示在这里"
          />
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref } from 'vue'
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
const jwtMode = ref('decode')
import { useCryptCommon } from '@/composables/useCryptCommon'
import { useCryptJwt } from '@/composables/useCryptJwt'

const { copyValue } = useCryptCommon()
const {
  jwtInput,
  parts,
  headerObj,
  HS_ALGOS,
  headerText,
  payloadText,
  claims,
  algorithm,
  signatureB64,
  signatureHex,
  secretInput,
  publicKeyInput,
  isRsaAlgo,
  verifyResult,
  verify,
  encodeAlgo,
  encodeSecret,
  encodePayload,
  encodedJwt,
  doEncode,
  clearJwt,
} = useCryptJwt()
</script>

<style scoped>
.jwt-page {
  padding-bottom: 4px;
}

.jwt-input {
  font-family: var(--font-mono, Consolas, monospace);
  font-size: 12px;
}

.jwt-alg-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 8px;
  flex-wrap: wrap;
}

.jwt-alg-chip {
  padding: 3px 8px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--input-bg);
  color: var(--secondary-text);
  font-size: 12px;
}

.jwt-alg-chip b {
  color: var(--primary-color);
}

.jwt-grid {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 10px;
  margin-bottom: 12px;
}

.jwt-grid-item {
  border: 1px solid var(--border-color);
  border-radius: 8px;
  overflow: hidden;
  background: var(--input-bg);
}

.jwt-json {
  --el-input-bg-color: transparent;
}

.jwt-json :deep(.el-textarea__inner) {
  font-family: var(--font-mono, Consolas, monospace);
  font-size: 12px;
  line-height: 1.5;
  background: transparent;
  box-shadow: none;
}

.jwt-claims {
  margin-top: 4px;
}

.jwt-claim-row {
  display: flex;
  align-items: baseline;
  gap: 12px;
  padding: 5px 2px;
  border-bottom: 1px dashed var(--border-color);
  font-size: 13px;
}

.jwt-claim-row:last-child {
  border-bottom: none;
}

.jwt-claim-label {
  width: 140px;
  flex-shrink: 0;
  color: var(--secondary-text);
}

.jwt-claim-value {
  color: var(--editor-text-color);
  word-break: break-all;
}

.jwt-verify {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 10px;
  padding: 8px 12px;
  border: 1px solid var(--border-color);
  border-radius: 6px;
  font-size: 13px;
  background: var(--input-bg);
}

.jwt-verify-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex-shrink: 0;
}

.jwt-verify.is-valid .jwt-verify-dot { background: var(--el-color-success); }
.jwt-verify.is-invalid .jwt-verify-dot { background: var(--el-color-danger); }
.jwt-verify.is-error .jwt-verify-dot { background: var(--el-color-warning); }
.jwt-verify.is-unverified .jwt-verify-dot { background: var(--secondary-text); }

.jwt-verify.is-valid { color: var(--el-color-success); }
.jwt-verify.is-invalid { color: var(--el-color-danger); }
.jwt-verify.is-error { color: var(--el-color-warning); }

.jwt-empty-hint {
  padding: 32px 16px;
  text-align: center;
  color: var(--secondary-text);
  font-size: 13px;
}

@media (max-width: 900px) {
  .jwt-grid {
    grid-template-columns: 1fr;
  }
}
</style>
