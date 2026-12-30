<template>
  <div class="crypt-body">
    <div class="tool-card">
      <div class="tool-workspace">
        <div class="tool-pane tool-pane-stack">
          <div class="pane-block pane-block-key">
            <div class="panel-header">
              <span class="panel-title">密钥</span>
              <div class="panel-header-right">
                <el-radio-group v-model="hmacKeyMode" size="small" class="mode-radio">
                  <el-radio-button label="hex">Hex</el-radio-button>
                  <el-radio-button label="text">文本</el-radio-button>
                </el-radio-group>
              </div>
            </div>
            <el-input
              v-model="hmacKey"
              type="textarea"
              class="hmac-key-textarea"
              :rows="2"
              placeholder="HMAC 密钥"
              resize="none"
            />
          </div>

          <div class="pane-block pane-block-grow">
            <div class="panel-header">
              <span class="panel-title">输入</span>
              <div class="panel-header-right">
                <el-button size="small" class="btn-outline" @click="hmacData = ''">清空</el-button>
                <el-radio-group v-model="hmacInputMode" size="small" class="mode-radio">
                  <el-radio-button label="hex">Hex</el-radio-button>
                  <el-radio-button label="text">文本</el-radio-button>
                </el-radio-group>
              </div>
            </div>
            <el-input
              v-model="hmacData"
              type="textarea"
              class="panel-textarea"
              :placeholder="hmacInputMode === 'hex' ? '输入 Hex 数据' : '输入文本，右侧实时计算各算法 HMAC'"
              resize="none"
            />
          </div>
        </div>

        <div class="tool-pane tool-pane-results">
          <div class="panel-header">
            <span class="panel-title">输出</span>
          </div>
          <div class="results-scroll">
            <div
              v-for="item in hmacResults"
              :key="item.algo"
              class="hash-row"
            >
              <div class="hash-row-header">
                <span class="hash-label">{{ item.algo }}</span>
                <CodecResultMenu :text="item.value" kind="hex" />
                <el-button
                  size="small"
                  class="copy-btn"
                  :disabled="!item.value"
                  @click="copyValue(item.value)"
                >
                  复制
                </el-button>
              </div>
              <el-input
                :model-value="item.value"
                type="textarea"
                :class="['hash-output', `hash-output--${item.key}`]"
                readonly
                resize="none"
                :rows="hashOutputRows(item.key)"
                placeholder="—"
              />
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import CodecResultMenu from './CodecResultMenu.vue'
import { useCryptCommon } from '@/composables/useCryptCommon'
import { useCryptHmac } from '@/composables/useCryptHmac'

const { copyValue, hashOutputRows } = useCryptCommon()
const {
  hmacKey,
  hmacData,
  hmacKeyMode,
  hmacInputMode,
  hmacResults,
} = useCryptHmac()
defineExpose({ acceptResult(payload) {
  hmacInputMode.value = payload.kind
  hmacData.value = payload.text
} })
</script>
