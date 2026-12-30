<template>
  <div class="crypt-body">
    <div class="tool-card tool-card-scroll qr-page">
      <ModuleSubNav v-model="qrMode" :items="[{ key: 'generate', label: '生成二维码' }, { key: 'decode', label: '识别二维码' }]" keyboard-navigation variant="segmented" aria-label="二维码模式" />
      <div class="tool-workspace qr-workspace">
        <div v-show="qrMode === 'generate'" class="tool-pane qr-pane">
          <div class="panel-header">
            <div class="panel-header-left">
              <span class="panel-title">生成</span>
            </div>
            <div class="panel-header-right">
              <span class="qr-control-label">纠错</span><el-select v-model="genEcc" size="small" style="width: 110px" title="纠错等级">
                <el-option v-for="e in ECC_LEVELS" :key="e.value" :label="e.label" :value="e.value" />
              </el-select>
              <span class="qr-control-label">尺寸</span><el-select v-model="genSize" size="small" style="width: 100px" title="像素尺寸">
                <el-option v-for="s in [128, 192, 256, 384, 512]" :key="s" :label="s + ' px'" :value="s" />
              </el-select>
              <el-button size="small" class="btn-outline" @click="clearGen">清空</el-button>
              <el-button size="small" class="btn-accent" :loading="genLoading" @click="doGenerate">生成</el-button>
              <el-button size="small" class="btn-outline" :disabled="!qrDataUrl" @click="saveQr">保存 PNG</el-button>
            </div>
          </div>
          <el-input
            v-model="genText"
            type="textarea"
            class="panel-textarea"
            :rows="5"
            resize="none"
            spellcheck="false"
            placeholder="输入文本 / URL，生成二维码"
          />
          <div v-if="savedPath" class="qr-saved" :title="savedPath">已保存：{{ savedPath }}</div>
          <div v-if="qrDataUrl" class="qr-preview">
            <img :src="qrDataUrl" alt="生成的二维码" />
          </div>
        </div>

        <div v-show="qrMode === 'decode'" class="tool-pane qr-pane">
          <div class="panel-header">
            <div class="panel-header-left">
              <span class="panel-title">识别</span>
            </div>
            <div class="panel-header-right">
              <el-button size="small" class="btn-file" @click="pickImage">
                <el-icon class="btn-file-icon"><FolderOpened /></el-icon>
                选择图片
              </el-button>
              <el-button size="small" class="btn-outline" :disabled="!decodeImageUrl" @click="clearDecode">清空</el-button>
            </div>
          </div>
          <input ref="fileInputEl" type="file" accept="image/*" class="qr-file-input" @change="onFilePicked" />
          <div class="qr-decode-preview">
            <img v-if="decodeImageUrl" :src="decodeImageUrl" alt="待识别图片" />
            <div v-else-if="decodeLoading" class="qr-loading">识别中…</div>
            <div v-else class="qr-empty">选择包含二维码的图片进行识别</div>
          </div>
          <el-input
            v-model="decodeText"
            type="textarea"
            class="panel-textarea qr-decode-text"
            :rows="5"
            readonly
            resize="none"
            spellcheck="false"
            placeholder="识别出的内容将显示在这里"
          />
          <div class="qr-copy-row">
            <el-button size="small" class="copy-btn" :disabled="!decodeText" @click="copyValue(decodeText)">复制内容</el-button>
          </div>
          <div v-if="decodeError" class="qr-decode-error">{{ decodeError }}</div>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { onMounted, ref } from 'vue'
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
const qrMode = ref('generate')
import { FolderOpened } from '@element-plus/icons-vue'
import { useCryptCommon } from '@/composables/useCryptCommon'
import { useCryptQr } from '@/composables/useCryptQr'

const { copyValue } = useCryptCommon()
const {
  ECC_LEVELS,
  genText,
  genEcc,
  genSize,
  qrDataUrl,
  genLoading,
  savedPath,
  decodeText,
  decodeError,
  decodeImageUrl,
  decodeLoading,
  doGenerate,
  saveQr,
  pickImage,
  onFilePicked,
  clearGen,
  clearDecode,
  setFileInput,
} = useCryptQr()

const fileInputEl = ref(null)
onMounted(() => setFileInput(fileInputEl.value))
</script>

<style scoped>
.qr-page {
  padding-bottom: 4px;
}

.qr-workspace {
  flex: 1;
  min-height: 0;
}

.qr-pane {
  min-height: 0;
  overflow-y: auto;
}

.qr-copy-row {
  display: flex;
  justify-content: flex-end;
  margin-top: 10px;
  padding: 0 10px 4px;
}

.qr-preview {
  display: flex;
  justify-content: center;
  padding: 14px 0 6px;
}

.qr-preview img {
  max-width: 100%;
  image-rendering: pixelated;
  border: 1px solid var(--border-color);
  border-radius: 8px;
  background: #fff;
}

.qr-saved {
  margin-top: 8px;
  padding: 6px 10px;
  border: 1px solid var(--border-color);
  border-radius: 6px;
  background: var(--input-bg);
  color: var(--secondary-text);
  font-size: 12px;
  word-break: break-all;
}

.qr-file-input {
  display: none;
}

.qr-decode-preview {
  display: flex;
  align-items: center;
  justify-content: center;
  min-height: 160px;
  margin: 10px 0;
  border: 1px dashed var(--border-color);
  border-radius: 8px;
  background: var(--input-bg);
  overflow: hidden;
}

.qr-decode-preview img {
  max-width: 100%;
  max-height: 260px;
  object-fit: contain;
}

.qr-empty,
.qr-loading {
  color: var(--secondary-text);
  font-size: 13px;
}

.qr-decode-text {
  font-family: var(--font-mono, Consolas, monospace);
  font-size: 12px;
}

.qr-decode-error {
  margin-top: 8px;
  color: var(--el-color-danger);
  font-size: 12px;
  line-height: 1.6;
}
</style>
