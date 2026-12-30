<template>
  <footer class="footer">
    <StatusMessages />

    <div class="footer-right">
      <span v-if="status.selection" class="selection-hint selectable" :title="status.selection">
        {{ status.selection }}
      </span>
      <button
        type="button"
        class="footer-mcp"
        :class="mcpClass"
        :title="mcpTitle"
        aria-label="MCP 服务设置"
        @click="mcpVisible = true"
      >
        <span class="footer-mcp-dot" aria-hidden="true" />MCP
      </button>
      <button
        type="button"
        class="footer-feedback"
        title="关于"
        aria-label="关于"
        @click="aboutVisible = true"
      >
        <svg viewBox="0 0 24 24" class="feedback-icon" aria-hidden="true">
          <path
            fill="currentColor"
            d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm1 15h-2v-6h2v6zm0-8h-2V7h2v2z"
          />
        </svg>
      </button>
    </div>

    <AboutDialog v-model="aboutVisible" />
    <McpDialog v-model="mcpVisible" />
  </footer>
</template>

<script setup>
import { ref, computed, onMounted } from 'vue'
import { appStatus } from '@/composables/appStatus'
import StatusMessages from './StatusMessages.vue'
import AboutDialog from '@/components/AboutDialog.vue'
import McpDialog from '@/components/McpDialog.vue'
import { mcpStatus, watchMcpStatus } from '@/composables/useMcpStatus'

const status = appStatus
const aboutVisible = ref(false)
const mcpVisible = ref(false)

const mcpClass = computed(() => {
  const s = mcpStatus.value
  if (!s?.enabled) return 'is-off'
  return s.running ? 'is-on' : 'is-error'
})
const mcpTitle = computed(() => {
  const s = mcpStatus.value
  if (!s?.enabled) return 'MCP 服务未启用（点击设置）'
  if (!s.running) return `MCP 服务未运行：${s.error || '未知原因'}`
  return `MCP 服务运行中 · ${s.url} · 已处理 ${s.calls} 次调用`
})

onMounted(() => { void watchMcpStatus() })
</script>

<style scoped>
.footer {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  width: 100%;
  height: var(--footer-height);
  padding: 0 10px;
  box-sizing: border-box;
  background-color: var(--footer-bg);
  color: var(--secondary-text);
  font-size: 11px;
  border-top: 1px solid var(--border-color);
  
  user-select: none;
  -webkit-user-select: none;
}

.footer-right {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-shrink: 0;
}

.footer-mcp {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 18px;
  padding: 0 6px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--secondary-text);
  font: 600 10px/1 var(--font-sans);
  letter-spacing: 0.04em;
  cursor: pointer;
}

.footer-mcp:hover {
  background: var(--tree-hover);
  color: var(--text-color);
}

.footer-mcp-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--status-idle-fg);
  opacity: 0.6;
}

.footer-mcp.is-on .footer-mcp-dot {
  background: var(--status-success-fg);
  opacity: 1;
}

.footer-mcp.is-error .footer-mcp-dot {
  background: var(--status-error-fg);
  opacity: 1;
}

.selection-hint {
  max-width: min(42vw, 360px);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--secondary-text);
  font-variant-numeric: tabular-nums;
  -webkit-user-select: text;
  user-select: text;
  cursor: text;
}

.footer-feedback {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--link-color);
  opacity: 0.72;
  cursor: pointer;
  transition: opacity 0.2s, background-color 0.2s;
}

.footer-feedback:hover {
  opacity: 1;
  background-color: var(--tree-hover);
}

.feedback-icon {
  width: 14px;
  height: 14px;
}
</style>
