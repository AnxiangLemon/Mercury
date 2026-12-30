<template>
  <el-dialog
    :model-value="modelValue"
    :title="`关于 ${APP_NAME}`"
    width="380px"
    class="about-dialog"
    align-center
    append-to-body
    destroy-on-close
    @close="emit('update:modelValue', false)"
    @closed="resetCopy"
  >
    <div class="about-body">
      <div class="about-brand">
        <img src="/mercury.png" alt="" class="about-logo" width="64" height="64" />
        <h2 class="about-name">{{ APP_NAME }}</h2>
        <span class="about-version">Version {{ APP_VERSION }}</span>
      </div>

      <div class="about-intro">
        <p class="about-tagline">本地开发工具箱</p>
        <p class="about-desc">离线分析 · HTTP / WebSocket · 编解码<br />Protobuf · Hex · Diff · 便签</p>
      </div>

      <el-button size="small" @click="openData">打开数据目录</el-button>
      <section class="about-feedback" aria-labelledby="about-feedback-title">
        <h3 id="about-feedback-title">项目仓库</h3>
        <button
          type="button"
          class="about-repository"
          title="复制项目地址"
          :aria-label="`复制项目地址 ${repositoryUrl}`"
          @click="copyRepository"
        >
          <span class="selectable">{{ repositoryUrl }}</span>
          <el-icon aria-hidden="true"><Check v-if="copyState === 'copied'" /><CopyDocument v-else /></el-icon>
        </button>
        <p class="about-feedback-hint" :class="{ 'copy-failed': copyState === 'failed' }" role="status">
          {{ copyState === 'copied' ? '项目地址已复制' : copyState === 'failed' ? '复制失败，请选中项目地址手动复制' : '点击复制项目地址' }}
        </p>
      </section>
    </div>
  </el-dialog>
</template>

<script setup>
import { OpenDataDir } from '../desktop/api.js'
import { onBeforeUnmount, ref } from 'vue'
import { Check, CopyDocument } from '@element-plus/icons-vue'
import { APP_NAME, APP_VERSION } from '@/appInfo'
import { reportOperationError } from '@/utils/notification'

defineProps({ modelValue: Boolean })
const emit = defineEmits(['update:modelValue'])
const repositoryUrl = 'https://github.com/AnxiangLemon/Mercury'
const copyState = ref('')
let copyTimer
const openData = () => OpenDataDir().catch(e => reportOperationError('打开数据目录', e))

function resetCopy() {
  clearTimeout(copyTimer)
  copyState.value = ''
}
onBeforeUnmount(resetCopy)

const copyRepository = async () => {
  resetCopy()
  try {
    await navigator.clipboard.writeText(repositoryUrl)
    copyState.value = 'copied'
    copyTimer = setTimeout(resetCopy, 2500)
  } catch {
    copyState.value = 'failed'
  }
}
</script>

<style>
:root .about-dialog.el-dialog {
  max-width: calc(100vw - 32px);
  max-height: calc(100dvh - 32px);
  overflow-y: auto;
  padding: 24px;
  border-radius: 12px;
  background: var(--dialog-solid-bg, var(--bg-color));
  border: 1px solid var(--border-color);
}

:root .about-dialog.el-dialog .el-dialog__header {
  margin: 0;
  padding: 0;
  height: 16px;
  border: 0;
}

/* Keep the dialog's accessible name without repeating the brand visually. */
.about-dialog .el-dialog__title {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}

.about-dialog .el-dialog__headerbtn {
  top: 10px;
  right: 10px;
  width: 32px;
  height: 32px;
  border-radius: 6px;
}

.about-dialog .el-dialog__headerbtn .el-dialog__close {
  color: var(--secondary-text);
}

.about-dialog .el-dialog__headerbtn:hover {
  background: var(--btn-hover);
}

.about-dialog .el-dialog__headerbtn:hover .el-dialog__close {
  color: var(--text-color);
}

.about-dialog .el-dialog__body {
  padding: 0;
  color: var(--text-color);
}

.about-dialog .el-dialog__headerbtn:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 2px;
}
</style>

<style scoped>
.about-body {
  display: flex;
  flex-direction: column;
  gap: 24px;
  text-align: center;
}

.about-brand {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
}

.about-logo {
  width: 64px;
  height: 64px;
  object-fit: contain;
  pointer-events: none;
  margin-bottom: 4px;
}

.about-name {
  margin: 0;
  color: var(--text-color);
  font-size: 24px;
  font-weight: 600;
  letter-spacing: -0.02em;
  line-height: 1.25;
}

.about-version {
  color: var(--secondary-text);
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}

.about-tagline {
  margin: 0 0 8px;
  font-size: 14px;
  font-weight: 500;
  line-height: 1.6;
}

.about-desc {
  margin: 0;
  color: var(--secondary-text);
  font-size: 12px;
  line-height: 1.9;
}

.about-feedback {
  padding-top: 20px;
  border-top: 1px solid var(--divider-color);
}

.about-feedback h3 {
  margin: 0 0 6px;
  color: var(--secondary-text);
  font-size: 12px;
  font-weight: 400;
}

.about-repository {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  max-width: 100%;
  padding: 6px 8px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--text-color);
  font: 12px/1.5 var(--font-mono);
  cursor: pointer;
}

.about-repository span {
  min-width: 0;
  overflow-wrap: anywhere;
}

.about-repository .el-icon {
  flex-shrink: 0;
  color: var(--secondary-text);
}

.about-repository:hover {
  background: var(--btn-hover);
  color: var(--primary-color);
}

.about-repository:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 2px;
}

.about-feedback-hint {
  margin: 6px 0 0;
  color: var(--secondary-text);
  font-size: 11px;
  line-height: 1.6;
}

.about-feedback-hint.copy-failed {
  color: var(--danger-text);
}
</style>
