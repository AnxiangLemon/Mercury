<template>
  <div class="ws-panel">
    <div class="ws-col ws-col-left">
      <section class="ws-card ws-card-connection">
        <div class="ws-card-head">
          <span class="ws-card-title">服务器配置</span>
          <span class="ws-status" :class="`is-${state.status}`">{{ statusLabel }}</span>
        </div>
        <div class="ws-row">
          <span class="ws-label">服务地址</span>
          <el-input
            v-model="state.url"
            size="small"
            class="ws-url-input"
            placeholder="ws://127.0.0.1:18901/…"
            :disabled="connected"
            @change="persistPrefs"
          />
          <el-button
            v-if="!connected"
            type="primary"
            size="small"
            :loading="state.status === 'connecting'"
            @click="connect"
          >
            开启连接
          </el-button>
          <el-button v-else type="danger" size="small" plain @click="disconnect">
            断开连接
          </el-button>
        </div>
      </section>

      <section class="ws-card ws-card-compose">
        <div class="ws-card-head">
          <span class="ws-card-title">发送消息</span>
        </div>
        <details class="ws-scheduled" :open="state.pingRunning"><summary>定时发送<span v-if="state.pingRunning"> · 运行中</span></summary>
        <div class="ws-row ws-ping-row">
          <span class="ws-label">每隔</span>
          <el-input-number
            v-model="state.pingIntervalSec"
            size="small"
            :min="0.2"
            :max="3600"
            :step="1"
            controls-position="right"
            class="ws-ping-sec"
            @change="persistPrefs"
          />
          <span class="ws-label">秒发送</span>
          <el-input
            v-model="state.pingPayload"
            size="small"
            class="ws-ping-payload"
            @change="persistPrefs"
          />
          <el-button
            v-if="!state.pingRunning"
            type="primary"
            size="small"
            :disabled="!connected"
            @click="startPing"
          >
            开始发送
          </el-button>
          <el-button v-else type="warning" size="small" plain @click="stopPing">
            停止发送
          </el-button>
        </div>

        </details>
        <el-input
          v-model="state.sendText"
          type="textarea"
          size="small"
          class="ws-send-area"
          resize="none"
          placeholder="待发送到服务端的内容"
        />
        <div class="ws-send-foot">
          <el-checkbox v-model="state.clearOnSend" size="small" @change="persistPrefs">
            发包清空输入
          </el-checkbox>
          <el-button type="primary" size="small" :disabled="!connected" @click="onSend">
            发送到服务端
          </el-button>
        </div>
      </section>

      <details class="ws-card ws-card-debug"><summary>调试日志</summary>
        <div class="ws-card-head">
          <span class="ws-card-title">调试消息</span>
          <el-button size="small" link type="primary" @click="clearDebug">清空</el-button>
        </div>
        <div ref="debugRef" class="ws-debug-list">
          <div v-for="line in state.debugLines" :key="line.id" class="ws-debug-line">
            <span class="ws-time">{{ line.time }}</span>
            <span class="ws-debug-text">=> {{ line.text }}</span>
          </div>
          <div v-if="!state.debugLines.length" class="ws-empty">暂无调试消息</div>
        </div>
      </details>
    </div>

    <div class="ws-col ws-col-right">
      <section class="ws-card ws-card-messages">
        <div class="ws-card-head">
          <span class="ws-card-title">消息记录 <span class="ws-count">{{ state.messages.length }}</span></span>
          <el-button size="small" text :type="followLatest ? 'primary' : 'default'" @click="resumeFollow">{{ followLatest ? '跟随最新' : '回到最新' }}</el-button>
          <el-button size="small" link type="primary" @click="clearMessages">清空消息</el-button>
        </div>
        <div class="ws-msg-toolbar">
          <el-checkbox v-model="state.clearOnReceive" size="small" @change="persistPrefs">
            收包清空记录
          </el-checkbox>
          <el-checkbox v-model="state.jsonDecode" size="small" @change="persistPrefs">
            收包 JSON 解码
          </el-checkbox>
          <el-checkbox v-model="state.paused" size="small">暂停接收</el-checkbox>
        </div>
        <div ref="msgRef" class="ws-msg-list" @scroll="onMessageScroll">
          <div
            v-for="m in state.messages"
            :key="m.id"
            class="ws-msg-item"
            :class="`dir-${m.dir}`"
          >
            <div class="ws-msg-meta">
              <span class="ws-time">{{ m.time }}</span>
              <span class="ws-dir">{{ dirLabel(m.dir) }}</span>
            </div>
            <pre class="ws-msg-body">{{ m.text }}</pre>
          </div>
          <EmptyState
            v-if="!state.messages.length"
            :title="connected ? '还没有收到消息' : '尚未连接'"
            :hint="connected ? '发送一条消息，或等待服务端推送' : '填写服务地址后点击「开启连接」'"
            icon="⇄"
          />
        </div>
      </section>
    </div>
  </div>
</template>

<script setup>
import { ref, watch, nextTick } from 'vue'
import { useWsSession } from '@/composables/useWsSession'
import EmptyState from '@/components/ui/EmptyState.vue'

const {
  state,
  connected,
  statusLabel,
  connect,
  disconnect,
  send,
  startPing,
  stopPing,
  clearMessages,
  clearDebug,
  persistPrefs,
} = useWsSession()

const msgRef = ref(null)
const debugRef = ref(null)
const followLatest = ref(true)
function onMessageScroll() {
  const el = msgRef.value
  if (el) followLatest.value = el.scrollHeight - el.scrollTop - el.clientHeight < 40
}
function resumeFollow() {
  followLatest.value = true
  nextTick(() => scrollToBottom(msgRef.value))
}

function dirLabel(dir) {
  if (dir === 'up') return '↑ 发送'
  if (dir === 'down') return '↓ 接收'
  return '· 系统'
}

function onSend() {
  send()
}

function scrollToBottom(el) {
  if (!el) return
  el.scrollTop = el.scrollHeight
}

watch(
  () => state.messages[state.messages.length - 1]?.id,
  async () => {
    await nextTick()
    if (followLatest.value) scrollToBottom(msgRef.value)
  }
)

watch(
  () => state.debugLines.length,
  async () => {
    await nextTick()
    scrollToBottom(debugRef.value)
  }
)
</script>

<style scoped>
.ws-panel {
  display: grid;
  grid-template-columns: minmax(240px, 0.85fr) minmax(300px, 1.3fr);
  grid-template-rows: auto minmax(200px, 1fr) auto;
  gap: 12px;
  flex: 1;
  min-height: 0;
  padding: 12px;
  overflow: auto;
}
.ws-col { display: contents; }
.ws-card-connection { grid-column: 1 / -1; }
.ws-card-compose { grid-column: 1; grid-row: 2; }
.ws-card-messages { grid-column: 2; grid-row: 2 / 4; }
.ws-card-debug { grid-column: 1; grid-row: 3; }
.ws-card-debug:not([open]) { display: block; min-height: 0; }
.ws-card-debug summary, .ws-scheduled summary { cursor: pointer; color: var(--secondary-text); font-size: 12px; padding: 4px 0; }
.ws-scheduled .ws-row { margin-top: 8px; }
.ws-card-debug[open] { max-height: 180px; }
.ws-count { font-size: 12px; font-weight: 400; color: var(--secondary-text); font-variant-numeric: tabular-nums; }
.ws-card {
  border: 1px solid var(--border-color);
  border-radius: 6px;
  background: var(--input-bg);
  padding: 10px 12px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-height: 0;
}

.ws-card-debug {
  flex: 1;
  min-height: 0;
}

.ws-card-messages {
  flex: 1;
  min-height: 0;
}

.ws-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.ws-card-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--editor-text-color);
}

/* 连接状态胶囊：圆点 + 文案，颜色随状态变化 */
.ws-status {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 9px;
  border: 1px solid var(--status-idle-border);
  border-radius: 999px;
  background: var(--status-idle-bg);
  color: var(--status-idle-fg);
  font-size: 12px;
  line-height: 18px;
}

.ws-status::before {
  content: '';
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
}

.ws-status.is-open {
  border-color: var(--status-success-border);
  background: var(--status-success-bg);
  color: var(--status-success-fg);
}

.ws-status.is-open::before {
  box-shadow: 0 0 0 3px color-mix(in srgb, currentColor 22%, transparent);
}

.ws-status.is-connecting {
  border-color: var(--status-loading-border);
  background: var(--status-loading-bg);
  color: var(--status-loading-fg);
}

.ws-status.is-connecting::before {
  animation: ws-pulse 1s ease-in-out infinite;
}

.ws-status.is-error {
  border-color: var(--status-error-border);
  background: var(--status-error-bg);
  color: var(--status-error-fg);
}

@keyframes ws-pulse {
  50% { opacity: 0.3; }
}

@media (prefers-reduced-motion: reduce) {
  .ws-status.is-connecting::before { animation: none; }
}

.ws-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.ws-label {
  flex-shrink: 0;
  font-size: 12px;
  color: var(--secondary-text);
}

.ws-url-input {
  flex: 1;
  min-width: 0;
}

.ws-ping-sec {
  width: 110px;
}

.ws-ping-payload {
  flex: 1;
  min-width: 80px;
}

.ws-ping-row {
  flex-wrap: wrap;
}

.ws-send-area {
  flex: 1;
  min-height: 120px;
}

.ws-send-area :deep(.el-textarea__inner) {
  /* 覆盖 style.css 全局 .el-textarea__inner { font-size: 16px !important } */
  height: 100% !important;
  min-height: 120px !important;
  font-family: var(--font-mono) !important;
  font-size: 12px !important;
  line-height: 1.45 !important;
}

.ws-send-area :deep(.el-textarea__inner::placeholder) {
  font-size: 12px !important;
}

.ws-send-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.ws-debug-list,
.ws-msg-list {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  overflow: auto;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--bg-color);
  padding: 6px 8px;
}

.ws-debug-line {
  display: flex;
  gap: 8px;
  font-size: 12px;
  line-height: 1.5;
  font-family: var(--font-mono);
}

.ws-debug-text {
  color: var(--editor-text-color);
  word-break: break-all;
}

.ws-msg-toolbar {
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
  align-items: center;
}

.ws-msg-item {
  flex-shrink: 0;
  margin: 3px 0;
  padding: 5px 8px;
  border-left: 2px solid var(--border-color);
  border-radius: 0 4px 4px 0;
  background: color-mix(in srgb, var(--input-bg) 60%, transparent);
}

.ws-msg-item.dir-up {
  border-left-color: var(--primary-color);
}

.ws-msg-item.dir-down {
  border-left-color: var(--status-success-fg);
}

.ws-msg-meta {
  display: flex;
  gap: 8px;
  margin-bottom: 2px;
  font-size: 11px;
  color: var(--secondary-text);
  font-family: var(--font-mono);
}

.ws-msg-item.dir-up .ws-dir {
  color: var(--primary-color);
}

.ws-msg-item.dir-down .ws-dir {
  color: var(--status-success-fg);
}

.ws-msg-body {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-word;
  font-size: 12px;
  font-family: var(--font-mono);
  color: var(--editor-text-color);
}

.ws-time {
  color: var(--secondary-text);
  flex-shrink: 0;
}

.ws-empty {
  padding: 16px 8px;
  text-align: center;
  font-size: 12px;
  color: var(--secondary-text);
}

@media (max-width: 800px) {
  .ws-panel {
    grid-template-columns: 1fr;
    grid-template-rows: auto;
    overflow: auto;
  }
  .ws-card { grid-column: 1; grid-row: auto; }
  .ws-card-messages { min-height: 280px; }
}
</style>
