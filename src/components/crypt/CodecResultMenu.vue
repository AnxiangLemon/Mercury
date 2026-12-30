<template>
  <el-dropdown trigger="click" @command="send">
    <el-button size="small" text class="codec-icon-btn" :icon="Right" :disabled="!text || disabled"
      title="继续处理" aria-label="继续处理" />
    <template #dropdown>
      <el-dropdown-menu>
        <el-dropdown-item v-for="target in targets" :key="target.key" :command="target.key">{{ target.label }}</el-dropdown-item>
      </el-dropdown-menu>
    </template>
  </el-dropdown>
</template>

<script setup>
import { Right } from '@element-plus/icons-vue'
import { useCodecTransfer } from '@/composables/useCodecTransfer'
const props = defineProps({ text: { type: String, default: '' }, displayText: { type: String, default: null }, kind: { type: String, default: 'text' }, disabled: Boolean })
const transfer = useCodecTransfer()
const targets = [
  { key: 'hex', label: 'Hex 整理' },
  { key: 'decompress', label: '解压' },
  { key: 'json', label: 'JSON' },
  { key: 'base64', label: 'Base64' },
  { key: 'hash', label: 'Hash' },
  { key: 'hmac', label: 'HMAC' },
  { key: 'crypto', label: 'Crypto' },
  { key: 'diff-left', label: 'Diff · 左侧' },
  { key: 'diff-right', label: 'Diff · 右侧' },
]
function send(target) {
  if (props.text && !props.disabled) transfer(target, { text: props.text, kind: props.kind, displayText: props.displayText ?? props.text })
}
</script>

<style>
.crypt-page .codec-icon-btn.el-button { width: 28px; height: 28px; padding: 0; color: var(--secondary-text); }
.crypt-page .codec-icon-btn.el-button:hover { color: var(--primary-color); }
.crypt-page .codec-byte-info { padding: 6px 12px; color: var(--secondary-text); font-size: 11px; flex-shrink: 0; overflow-wrap: anywhere; }
</style>
