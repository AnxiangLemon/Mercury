<template>
  <div class="crypt-body">
    <div class="tool-card">
      <div class="tool-workspace">
        <div class="tool-pane" data-hash-drop data-file-drop-target>
          <div class="panel-header">
            <span class="panel-title">输入</span>
            <div class="panel-header-right">
              <div v-if="fileHashName" class="hash-file-meta" :title="fileHashPath">
                <span class="hash-file-name">{{ fileHashName }}</span>
                <span v-if="fileHashing" class="hash-file-status">{{ fileHashPercent }}%</span>
                <span v-else-if="fileHashSize >= 0" class="hash-file-size" :title="formatFileSize(fileHashSize)">{{ Number(fileHashSize).toLocaleString('en-US') }} 字节</span>
              </div>
              <el-button
                size="small"
                class="btn-file"
                :loading="fileHashing"
                @click="pickAndHashFile"
              >
                <el-icon class="btn-file-icon"><FolderOpened /></el-icon>
                选择文件
              </el-button>
              <el-button v-if="fileHashing" size="small" class="btn-cancel" @click="cancelFileHash">取消</el-button>
              <el-button size="small" class="btn-outline" @click="clearHashInput">清空</el-button>
              <el-radio-group v-model="hashInputMode" size="small" class="mode-radio">
                <el-radio-button label="hex">Hex</el-radio-button>
                <el-radio-button label="text">文本</el-radio-button>
              </el-radio-group>
            </div>
          </div>
          <el-input
            v-model="hashInput"
            type="textarea"
            class="panel-textarea"
            :placeholder="hashInputMode === 'hex' ? '输入 Hex；也可拖放文件计算 Hash' : '输入文本，右侧实时计算；或选择 / 拖放文件计算 Hash'"
            resize="none"
          />
        </div>

        <div class="tool-pane tool-pane-results">
          <div class="panel-header">
            <span class="panel-title">输出</span>
          </div>
          <div class="results-scroll">
            <div
              v-for="item in hashResults"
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
import { FolderOpened } from '@element-plus/icons-vue'
import { useCryptCommon } from '@/composables/useCryptCommon'
import { useCryptHash } from '@/composables/useCryptHash'

const { copyValue, hashOutputRows } = useCryptCommon()
const {
  hashInput,
  hashInputMode,
  hashResults,
  fileHashPath,
  fileHashName,
  fileHashSize,
  fileHashing,
  fileHashPercent,
  clearHashInput,
  pickAndHashFile,
  cancelFileHash,
  formatFileSize,
} = useCryptHash()
defineExpose({ acceptResult(payload) {
  clearHashInput()
  hashInputMode.value = payload.kind
  hashInput.value = payload.text
} })
</script>
