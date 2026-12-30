<template>
  <el-dialog
    v-model="state.open"
    title="抓包设置"
    width="720px"
    class="workbench-dialog sniff-settings-dialog"
    append-to-body
    @open="load"
  >
    <div v-if="settings" class="sniff-settings">
      <ModuleSubNav v-model="state.tab" :items="TABS" aria-label="抓包设置分类" />

      <section v-if="state.tab === 'rules'" class="settings-pane">
        <div class="pane-row">
          <el-switch v-model="settings.rulesEnabled" size="small" aria-label="启用规则" />
          <span>启用规则</span>
          <span class="sniff-hint">从上到下依次执行；改 HTTPS 需开启 SSL</span>
          <el-button size="small" type="primary" class="pane-end" @click="addRule()">新建规则</el-button>
        </div>
        <p v-if="!settings.rules.length" class="pane-empty">还没有规则</p>
        <ul v-else class="rule-list">
          <li v-for="(rule, index) in settings.rules" :key="rule.id" class="rule-item" :class="{ disabled: !rule.enabled }">
            <div class="rule-head">
              <el-switch v-model="rule.enabled" size="small" :aria-label="`启用 ${rule.name || rule.match}`" />
              <button type="button" class="rule-title" :aria-expanded="expanded === rule.id" @click="expanded = expanded === rule.id ? '' : rule.id">
                <span class="rule-kind">{{ ruleActionLabel(rule.action) }}</span>
                <span class="rule-text">{{ rule.name || rule.match || '未命名' }}</span>
                <span class="rule-desc">{{ ruleSummary(rule) }}</span>
              </button>
              <el-button size="small" text :icon="ArrowUp" :disabled="!index" aria-label="上移" @click="move(index, -1)" />
              <el-button size="small" text :icon="ArrowDown" :disabled="index === settings.rules.length - 1" aria-label="下移" @click="move(index, 1)" />
              <el-button size="small" text :icon="Delete" aria-label="删除规则" @click="settings.rules.splice(index, 1)" />
            </div>
            <SniffRuleEditor v-if="expanded === rule.id" v-model="settings.rules[index]" />
          </li>
        </ul>
      </section>

      <section v-else-if="state.tab === 'upstream'" class="settings-pane">
        <div class="pane-row">
          <el-switch v-model="settings.upstream.enabled" size="small" aria-label="启用上游代理" />
          <span>抓包流量再经过上游代理</span>
        </div>
        <label class="pane-field">
          <span>代理地址</span>
          <el-input v-model="settings.upstream.url" placeholder="http://127.0.0.1:7890 或 socks5://user:pass@host:1080" class="mono" />
        </label>
        <label class="pane-field">
          <span>直连主机</span>
          <el-input v-model="lists.bypass" type="textarea" :rows="5" placeholder="每行一个，支持 *" class="mono" />
        </label>
        <p class="sniff-hint">透明抓包时会自动排除本机上游代理进程，避免流量回环。</p>
      </section>

      <section v-else-if="state.tab === 'ssl'" class="settings-pane">
        <el-radio-group v-model="settings.ssl.mode" size="small">
          <el-radio-button value="exclude">解密全部，排除以下主机</el-radio-button>
          <el-radio-button value="include">只解密以下主机</el-radio-button>
        </el-radio-group>
        <el-input v-if="settings.ssl.mode === 'include'" key="include" v-model="lists.include" type="textarea" :rows="useUpstreamCa ? 4 : 7" placeholder="每行一个，例如 *.example.com" class="mono" aria-label="解密主机" />
        <el-input v-else key="exclude" v-model="lists.exclude" type="textarea" :rows="useUpstreamCa ? 4 : 7" placeholder="每行一个，例如 *.example.com" class="mono" aria-label="排除主机" />
        <p class="sniff-hint">也可在会话列表右键任意记录选择「不再解密此 Host」永久加入排除列表。</p>
        <div class="pane-row">
          <el-switch v-model="settings.ssl.autoBypassPinning" size="small" aria-label="SSL Pinning 自动回退透传" />
          <span>SSL Pinning 握手失败自动回退透传</span>
          <span class="sniff-hint">客户端拒绝代理证书时记录诊断并自动改为隧道放行，避免应用断网</span>
        </div>
        <div class="pane-row">
          <el-switch v-model="useUpstreamCa" size="small" aria-label="信任附加上游 CA" />
          <span>信任附加上游 CA</span>
          <span class="sniff-hint">默认信任 Windows 受信任根证书和内置公共根证书</span>
        </div>
        <template v-if="useUpstreamCa">
          <div @paste.capture="checkCaPaste">
            <el-input v-model="settings.ssl.upstreamCaPem" type="textarea" :rows="4" class="mono"
              aria-label="附加上游 CA 证书（PEM）" spellcheck="false" autocomplete="off"
              placeholder="请粘贴一个或多个 PEM 格式的 CA 公共证书，合计最多 128 KiB。请勿粘贴私钥。" />
          </div>
          <p class="sniff-hint">仅供 Mercury 校验目标服务和 HTTPS 代理，仍会检查主机名和有效期。证书随设置保存，不会写入 Windows 证书库。关闭并保存即可移除。</p>
        </template>
      </section>

      <section v-else class="settings-pane">
        <label class="pane-field">
          <span>TCP 端口</span>
          <el-input v-model="lists.ports" placeholder="80, 443, 8080" class="mono" />
        </label>
        <label class="pane-field">
          <span>只捕获进程</span>
          <el-input v-model="lists.includeProcesses" type="textarea" :rows="3" placeholder="进程名或 PID，每行一个；留空为全部" class="mono" />
        </label>
        <label class="pane-field">
          <span>排除进程</span>
          <el-input v-model="lists.excludeProcesses" type="textarea" :rows="3" placeholder="进程名或 PID，每行一个" class="mono" />
        </label>
        <div class="pane-row">
          <el-switch v-model="settings.redirect.blockQuic" size="small" aria-label="阻断 QUIC" />
          <span>阻断 QUIC（UDP 443）</span>
          <span class="sniff-hint">迫使浏览器回退到可解密的 TCP</span>
        </div>
        <p class="sniff-hint">以上范围在下次启动透明抓包时生效。</p>
      </section>
    </div>
    <template #footer>
      <el-button @click="state.open = false">取消</el-button>
      <el-button type="primary" :loading="saving" :disabled="!settings" @click="save">保存</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, ref } from 'vue'
import { ArrowDown, ArrowUp, Delete } from '@element-plus/icons-vue'
import * as GoApp from '@/desktop/api'
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
import SniffRuleEditor from './SniffRuleEditor.vue'
import { createRule, sniffSettingsDialog } from '@/composables/useSniffSettings'
import { parsePorts, ruleActionLabel, ruleSummary, splitList } from '@/utils/sniffRules'
import { toastError, toastSuccess, toastWarning } from '@/utils/notification'

const TABS = [
  { key: 'rules', label: '改包规则' },
  { key: 'upstream', label: '上游代理' },
  { key: 'ssl', label: 'SSL 范围' },
  { key: 'redirect', label: '透明抓包' },
]
const state = computed(() => sniffSettingsDialog.value)
const settings = ref(null)
const lists = ref({ bypass: '', include: '', exclude: '', ports: '', includeProcesses: '', excludeProcesses: '' })
const expanded = ref('')
const saving = ref(false)
const useUpstreamCa = ref(false)
const PRIVATE_KEY = /-----BEGIN [^-\r\n]*PRIVATE KEY-----/i

function checkCaPaste(event) {
  if (PRIVATE_KEY.test(event.clipboardData?.getData('text/plain') || '')) {
    event.preventDefault()
    toastWarning('请只粘贴 CA 公共证书，不要粘贴私钥')
  }
}

function apply(value) {
  // 后端省略零值字段，补齐后编辑器才能双向绑定
  value.rules = (value.rules || []).map((rule) => createRule({ onRequest: false, ...rule, edits: rule.edits || [] }))
  if (value.ssl && value.ssl.autoBypassPinning === undefined) {
    value.ssl.autoBypassPinning = true
  }
  value.ssl.upstreamCaPem = (value.ssl.upstreamCaPem || '').trim()
  useUpstreamCa.value = !!value.ssl.upstreamCaPem
  if (value.redirect && value.redirect.blockQuic === undefined) {
    value.redirect.blockQuic = true
  }
  settings.value = value
  lists.value = {
    bypass: (value.upstream.bypass || []).join('\n'),
    include: (value.ssl.include || []).join('\n'),
    exclude: (value.ssl.exclude || []).join('\n'),
    ports: (value.redirect.ports || []).join(', '),
    includeProcesses: (value.redirect.includeProcesses || []).join('\n'),
    excludeProcesses: (value.redirect.excludeProcesses || []).join('\n'),
  }
}

async function load() {
  expanded.value = ''
  settings.value = null
  try {
    apply(JSON.parse(JSON.stringify(await GoApp.GetSniffSettings())))
    if (state.value.rule) addRule(state.value.rule)
  } catch (e) {
    toastError(e?.message || String(e))
  }
}

function addRule(patch) {
  const rule = createRule(patch)
  settings.value.rules.push(rule)
  expanded.value = rule.id
}

function move(index, delta) {
  const [rule] = settings.value.rules.splice(index, 1)
  settings.value.rules.splice(index + delta, 0, rule)
}

async function save() {
  const ports = parsePorts(lists.value.ports)
  if (!ports) {
    state.value.tab = 'redirect'
    toastWarning('端口需为 1–65535，用逗号分隔')
    return
  }
  const pem = useUpstreamCa.value ? settings.value.ssl.upstreamCaPem.trim() : ''
  if (useUpstreamCa.value && (!pem || PRIVATE_KEY.test(pem) || !pem.startsWith('-----BEGIN CERTIFICATE-----'))) {
    state.value.tab = 'ssl'
    toastWarning('请填写 PEM 格式的 CA 公共证书，不要包含私钥')
    return
  }
  if (new TextEncoder().encode(pem).length > 128 * 1024) {
    state.value.tab = 'ssl'
    toastWarning('附加上游 CA 证书合计不能超过 128 KiB')
    return
  }
  const value = { ...settings.value, ssl: { ...settings.value.ssl, upstreamCaPem: pem } }
  value.upstream.bypass = splitList(lists.value.bypass)
  value.ssl.include = splitList(lists.value.include)
  value.ssl.exclude = splitList(lists.value.exclude)
  Object.assign(value.redirect, {
    ports,
    includeProcesses: splitList(lists.value.includeProcesses),
    excludeProcesses: splitList(lists.value.excludeProcesses),
  })
  saving.value = true
  try {
    await GoApp.SaveSniffSettings(value)
    state.value.open = false
    toastSuccess('抓包设置已保存')
  } catch (e) {
    toastError(e?.message || String(e))
  } finally {
    saving.value = false
  }
}
</script>

<style>
.sniff-hint { margin: 0; font-size: 12px; line-height: 1.5; color: var(--secondary-text); }
</style>
<style scoped>
.sniff-settings { display: flex; flex-direction: column; gap: 14px; font-size: 13px; color: var(--text-color); }
.settings-pane { display: flex; flex-direction: column; gap: 12px; min-height: 340px; }
.pane-row { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; min-height: 28px; }
.pane-end { margin-left: auto; }
.pane-empty { margin: 0; padding: 48px 0; text-align: center; color: var(--secondary-text); }
.pane-field { display: grid; grid-template-columns: 84px 1fr; gap: 8px; align-items: start; }
.pane-field > span { line-height: 32px; color: var(--secondary-text); }
.mono :deep(input), .mono :deep(textarea) { font-family: var(--font-mono); }
.rule-list { display: flex; flex-direction: column; margin: 0; padding: 0; list-style: none; border: 1px solid var(--border-color); border-radius: var(--ui-radius); }
.rule-item + .rule-item { border-top: 1px solid var(--divider-color); }
.rule-head { display: flex; align-items: center; gap: 4px; padding: 4px 8px 4px 12px; }
.rule-head .el-button { margin: 0; padding: 5px; }
.rule-title { flex: 1; min-width: 0; display: flex; align-items: center; gap: 10px; height: 32px; padding: 0 8px; border: 0; background: none; color: inherit; font: inherit; text-align: left; cursor: pointer; }
.rule-kind { width: 52px; flex-shrink: 0; font-size: 12px; color: var(--secondary-text); }
.rule-text { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.rule-desc { margin-left: auto; max-width: 40%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; color: var(--secondary-text); }
.rule-item.disabled .rule-title { opacity: 0.55; }
</style>
