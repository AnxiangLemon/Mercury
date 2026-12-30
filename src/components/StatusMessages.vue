<template>
  <div class="footer-status">
    <div v-click-outside="closeHistory" class="history-anchor" @keydown.esc="closeFromKeyboard" @focusout="onFocusOut">
      <button ref="trigger" type="button" class="status-button history-trigger" title="最近消息"
        aria-label="最近消息" aria-haspopup="dialog" :aria-expanded="open" aria-controls="status-history"
        @click="toggleHistory">
        <Clock />
      </button>
      <section v-if="open" id="status-history" class="status-history" role="dialog" aria-labelledby="history-heading" tabindex="-1">
        <header>
          <h3 id="history-heading">最近消息</h3>
          <span class="history-hint" role="status">{{ copyHint || '仅本次运行' }}</span>
          <button type="button" class="status-button clear-history" :disabled="!recentMessages.length"
            @click="clearHistory">清空</button>
          <button ref="closeButton" type="button" class="status-button" aria-label="关闭最近消息" title="关闭"
            @click="closeFromKeyboard"><Close /></button>
        </header>
        <ol v-if="recentMessages.length" class="history-list">
          <li v-for="item in recentMessages" :key="item.id" :class="`status-${item.type}`">
            <div class="history-meta">
              <component :is="icons[item.type]" class="status-icon" aria-hidden="true" />
              <strong>{{ labels[item.type] }}</strong>
              <span v-if="item.count > 1">×{{ item.count }}</span>
              <time>{{ clock.format(item.time) }}</time>
              <button type="button" class="status-button" title="复制消息" aria-label="复制消息" @click="copyMessage(item)">
                <Check v-if="copiedId === item.id" /><CopyDocument v-else />
              </button>
            </div>
            <p class="selectable">{{ item.message }}</p>
          </li>
        </ol>
        <p v-else class="history-empty">暂无消息</p>
      </section>
    </div>

    <div class="status-pill" :class="`status-${status.type}`"
      @mouseenter="hovered = true" @mouseleave="hovered = false"
      @focusin="focused = true" @focusout="focused = false">
      <component v-if="icons[status.type]" :is="icons[status.type]" class="status-icon" aria-hidden="true" />
      <span class="status-text selectable" role="status" aria-atomic="true"
        :aria-live="status.type === 'idle' || status.announcedByToast ? 'off' : 'polite'"
        :title="status.message">{{ status.message }}</span>
      <button v-if="status.type !== 'idle' && status.type !== 'loading'" type="button"
        class="status-button dismiss-button" aria-label="关闭当前消息" title="关闭当前消息" @click="dismissCurrent">
        <Close />
      </button>
    </div>
  </div>
</template>

<script setup>
import { nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { ClickOutside as vClickOutside } from 'element-plus'
import { Check, CircleCheck, CircleClose, Clock, Close, CopyDocument, InfoFilled, Loading, Warning } from '@element-plus/icons-vue'
import { appStatus as status, pauseStatus, dismissStatus, recentMessages, clearRecentMessages } from '@/composables/appStatus'
import { closeErrorNotifications } from '@/utils/appMessage'

const icons = { success: CircleCheck, warning: Warning, error: CircleClose, info: InfoFilled, loading: Loading }
const labels = { success: '成功', warning: '提醒', error: '错误', info: '提示' }
const clock = new Intl.DateTimeFormat('zh-CN', { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false })
const hovered = ref(false)
const focused = ref(false)
const open = ref(false)
const trigger = ref(null)
const closeButton = ref(null)
const copiedId = ref(null)
const copyHint = ref('')
let copyTimer

watch([hovered, focused], () => pauseStatus(hovered.value || focused.value))

function resetCopy() {
  clearTimeout(copyTimer)
  copiedId.value = null
  copyHint.value = ''
}

function closeHistory() {
  open.value = false
  resetCopy()
}

function closeFromKeyboard() {
  if (!open.value) return
  closeHistory()
  trigger.value?.focus()
}

function onFocusOut(event) {
  if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) closeHistory()
}

async function toggleHistory() {
  if (open.value) return closeHistory()
  open.value = true
  await nextTick()
  closeButton.value?.focus({ preventScroll: true })
}

function clearHistory() {
  resetCopy()
  clearRecentMessages()
  closeErrorNotifications()
  closeButton.value?.focus()
}

function dismissCurrent() {
  if (status.type === 'error') closeErrorNotifications(status.message)
  dismissStatus()
}

async function copyMessage(item) {
  resetCopy()
  try {
    await navigator.clipboard.writeText(item.message)
    copiedId.value = item.id
    copyHint.value = '已复制'
  } catch {
    copyHint.value = '请选中文字手动复制'
  }
  copyTimer = setTimeout(resetCopy, 2500)
}

onBeforeUnmount(() => {
  resetCopy()
  pauseStatus(false)
})
</script>

<style scoped>
.footer-status {
  display: flex;
  flex: 1;
  align-items: center;
  min-width: 0;
  gap: 6px;
  font-size: 12px;
}

.history-anchor { position: relative; flex: none; }
.status-button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  color: inherit;
  font: inherit;
  background: transparent;
  border: 0;
  border-radius: 4px;
  width: 24px;
  height: 24px;
  padding: 0;
  cursor: pointer;
}
.status-button svg, .status-icon { width: 14px; height: 14px; flex: none; }
.status-button:hover:enabled, .history-trigger[aria-expanded="true"] { background: var(--tree-hover); color: var(--text-color); }
.status-button:focus-visible { outline-offset: -2px; }
.status-button:disabled { opacity: 0.5; cursor: default; }
.history-trigger { display: flex; margin-left: -4px; }
.clear-history { width: auto; padding: 0 7px; }

.status-pill {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  color: var(--status-idle-fg);
  font-variant-numeric: tabular-nums;
}
.status-pill:not(.status-idle) {
  box-sizing: border-box;
  padding: 0 2px 0 7px;
  height: 22px;
  border-radius: 6px;
  color: var(--tone);
  background: var(--tint);
}
.status-pill.status-loading { padding-right: 8px; }
.status-text { white-space: nowrap; text-overflow: ellipsis; overflow: hidden; font-weight: 500; cursor: text; }
.dismiss-button { width: 20px; height: 20px; }
.dismiss-button svg { width: 12px; height: 12px; }
.dismiss-button:hover:enabled { background: color-mix(in srgb, var(--tone) 14%, transparent); color: var(--tone); }
.status-success { --tone: var(--status-success-fg); --tint: var(--status-success-bg); }
.status-warning { --tone: var(--status-warning-fg); --tint: var(--status-warning-bg); }
.status-error { --tone: var(--status-error-fg); --tint: var(--status-error-bg); }
.status-info, .status-loading { --tone: var(--status-info-fg); --tint: var(--status-info-bg); }
@media (prefers-reduced-motion: no-preference) {
  .status-loading .status-icon { animation: spin 0.9s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
}

.status-history {
  position: absolute;
  bottom: calc(100% + 6px);
  left: -2px;
  background: var(--dialog-solid-bg);
  border: 1px solid var(--menu-border);
  border-radius: 10px;
  box-shadow: var(--card-shadow);
  width: min(400px, calc(100vw - 24px));
  overflow: hidden;
  color: var(--secondary-text);
}
.status-history header, .history-meta { display: flex; align-items: center; gap: 6px; }
.status-history header { padding: 9px 10px 9px 14px; border-bottom: 1px solid var(--divider-color); }
.status-history h3 { margin: 0; color: var(--text-color); font-size: 13px; font-weight: 600; }
.history-hint { margin-right: auto; font-size: 11px; }
.history-list { margin: 0; padding: 0; list-style: none; max-height: min(360px, 52vh); overflow: auto; overscroll-behavior: contain; }
.history-list li { padding: 8px 10px 10px 14px; }
.history-list li + li { border-top: 1px solid var(--divider-color); }
.history-meta strong, .history-meta .status-icon { color: var(--tone); font-weight: 600; }
.history-meta time { margin-left: auto; font-size: 11px; font-variant-numeric: tabular-nums; }
.history-list p { margin: 2px 6px 0 20px; line-height: 1.6; color: var(--text-color); white-space: pre-wrap; overflow-wrap: anywhere; cursor: text; }
.history-empty { margin: 0; padding: 28px; text-align: center; }
</style>
