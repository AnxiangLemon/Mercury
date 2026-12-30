<template>
  <div class="tab-pane-inner request-settings">
    <el-checkbox v-model="settings.useCookieJar">使用 Cookie Jar，自动保存并携带 Cookie</el-checkbox>
    <el-checkbox v-model="settings.insecure">跳过证书校验</el-checkbox>
    <el-checkbox v-model="settings.noRedirect">不跟随重定向</el-checkbox>
    <el-checkbox v-model="settings.bodyOnGet">GET / HEAD 也发送请求体</el-checkbox>
    <label class="settings-row">
      <span>代理</span>
      <el-select v-model="settings.proxyMode" size="small" class="settings-select">
        <el-option v-for="item in PROXY_MODES" :key="item.value" :label="item.label" :value="item.value" />
      </el-select>
      <el-input v-if="settings.proxyMode === 'custom'" v-model="settings.proxyUrl" size="small" placeholder="http:// 或 socks5://user:pass@host:port" />
    </label>
    <label class="settings-row">
      <span>超时（秒）</span>
      <el-input-number v-model="settings.timeout" size="small" :min="1" :max="3600" :controls="false" class="settings-timeout" />
    </label>
  </div>
</template>

<script setup>
import { computed } from 'vue'
import { PROXY_MODES } from '@/utils/requestSettings'

const props = defineProps({ request: { type: Object, required: true } })
const settings = computed(() => props.request.settings)
</script>

<style scoped>
.request-settings { display: flex; flex-direction: column; align-items: flex-start; gap: 4px; overflow: auto; }
.request-settings :deep(.el-checkbox) { height: 26px; }
.settings-row { display: flex; align-items: center; gap: 10px; width: 100%; max-width: 640px; min-height: 32px; font-size: 13px; }
.settings-row > span:first-child { width: 72px; flex-shrink: 0; color: var(--secondary-text); }
.settings-select { width: 180px; flex-shrink: 0; }
.settings-timeout { width: 90px; }
.settings-note { font-size: 12px; color: var(--secondary-text); }
</style>
