<template>
  <div class="capture-container capture-workbench">
    <header class="workbench-header">
      <div class="workbench-head-left">
        <ModuleSubNav
          v-model="captureView"
          :items="captureViewItems"
          class="capture-mode-nav"
          aria-label="抓包模式"
        >
          <template #item-suffix="{ item }">
            <span
              v-if="(item.key === 'tcp' && nicIsRunning) || (item.key === 'http' && httpCaptureActive)"
              class="view-dot running"
              :class="{ 'has-warning': item.key === 'http' && proxyRef?.captureWarning }"
            />
          </template>
        </ModuleSubNav>
        <div class="workbench-dissect-actions">
          <el-tooltip content="协议解析器（TCP / HTTP 共用）" placement="bottom">
            <el-button
              class="toolbar-icon-btn"
              size="small"
              title="协议解析器"
              @click="openDissectorManager"
            >
              <el-icon><Cpu /></el-icon>
            </el-button>
          </el-tooltip>
        </div>
      </div>
      <div class="workbench-head-right">
        <template v-if="captureView === 'http'">
          <CaptureTasks :trusted="proxyCertStatus.installed" />
          <el-button
            class="toolbar-icon-btn capture-health-trigger"
            size="small"
            :icon="FirstAidKit"
            title="抓包诊断"
            aria-label="抓包诊断"
            @click="proxyRunDiagnose"
          />
          <el-popover ref="proxySettings" placement="bottom-end" :width="304" trigger="click">
            <template #reference>
              <el-button class="toolbar-icon-btn" size="small" :icon="Setting" title="代理设置" />
            </template>
            <div class="settings-panel">
              <div class="settings-section">
                <div class="settings-row">
                  <span class="settings-label">启用 SSL</span>
                  <el-switch
                    :model-value="proxySslEnabled"
                    :disabled="proxyIsRunning"
                    :title="proxyIsRunning ? '捕获中不可切换 SSL' : proxySslTooltip"
                    @change="onProxySslToggle"
                  />
                </div>
                <el-tag v-if="proxyCertStatus.installed" type="success" size="small">根证书已信任（指纹匹配）</el-tag>
                <el-tag v-else-if="proxyCertStatus.exists" type="warning" size="small">根证书未信任</el-tag>
                <el-tag v-else type="info" size="small">将自动生成证书</el-tag>
                <p v-if="proxyCertStatus.thumbprint" class="settings-hint">
                  {{ proxyCertStatus.commonName || 'Mercury Rust Root CA' }} · {{ proxyCertStatus.thumbprint.slice(0, 12) }}…
                </p>
                <div class="cert-actions">
                  <el-button size="small" :disabled="proxyIsRunning" @click="proxyInstallCert">安装根证书</el-button>
                  <el-button size="small" :disabled="proxyIsRunning" @click="proxyRegenerateCert">重置证书</el-button>
                  <el-button size="small" @click="proxyOpenCertDir">目录</el-button>
                </div>
                <p class="settings-hint">独立根证书，不与旧版冲突；安装无需管理员权限</p>
              </div>
              <div class="settings-divider" />
              <div class="settings-section">
                <div class="settings-row">
                  <span class="settings-label">正文落盘</span>
                  <el-switch
                    :model-value="proxyPersistBodies"
                    title="关闭后重启只恢复摘要/脱敏头，不保存请求响应体"
                    @change="onProxyPersistBodiesToggle"
                  />
                </div>
                <p class="settings-hint">关闭后重启只恢复摘要/脱敏头，不保存请求响应体</p>
              </div>
              <div class="settings-divider" />
              <div class="settings-section">
                <div class="settings-row">
                  <span class="settings-label">代理地址</span>
                  <el-input
                    v-model="proxyAddrDraft"
                    class="settings-addr-input"
                    size="small"
                    :disabled="proxyIsRunning"
                    placeholder="127.0.0.1:8888"
                    title="修改监听地址，失焦或回车保存"
                    @change="applyProxyAddr"
                    @keyup.enter="applyProxyAddr"
                  />
                </div>
                <p v-if="proxyIsRunning" class="settings-hint">捕获中不可改地址</p>
              </div>
              <div class="settings-divider" />
              <el-button size="small" @click="proxyRunDiagnose">
                <el-icon><FirstAidKit /></el-icon> 诊断
              </el-button>
              <el-button size="small" @click="openSniffSettings('upstream')">更多设置…</el-button>
            </div>
          </el-popover>
          <el-tooltip
            v-if="showProxyStartButton && proxyStartDisabledReason"
            :content="proxyStartDisabledReason"
            placement="bottom"
          >
            <span>
              <el-button type="primary" disabled>
                <el-icon><VideoPlay /></el-icon>
                代理抓包
              </el-button>
            </span>
          </el-tooltip>
          <el-button
            v-else-if="showProxyStartButton"
            type="primary"
            :loading="analysisBusy && analysisAction === 'start-proxy'"
            @click="startProxyAnalysis"
          >
            <el-icon v-if="!(analysisBusy && analysisAction === 'start-proxy')"><VideoPlay /></el-icon>
            代理抓包
          </el-button>
          <el-button
            v-show="showProxyStopButton"
            type="danger"
            :loading="analysisBusy && analysisAction === 'stop-proxy'"
            @click="stopProxyAnalysis"
          >
            <el-icon v-if="!(analysisBusy && analysisAction === 'stop-proxy')"><VideoPause /></el-icon>
            停止代理
          </el-button>
          <el-tooltip
            v-if="showTransparentStartButton"
            :content="transparentTooltip"
            placement="bottom"
          >
            <span>
              <el-button
                type="primary"
                :loading="transparentBusy"
                :disabled="transparentBusy || proxyRef?.restoreBusy"
                @click="startTransparentAnalysis"
              >
                <el-icon v-if="!transparentBusy"><VideoPlay /></el-icon>
                透明抓包
              </el-button>
            </span>
          </el-tooltip>
          <el-button
            v-show="showTransparentStopButton"
            type="danger"
            :loading="transparentBusy"
            :disabled="transparentBusy"
            @click="stopTransparentAnalysis"
          >
            <el-icon v-if="!transparentBusy"><VideoPause /></el-icon>
            停止透明
          </el-button>
        </template>
        <template v-else>
          <div class="workbench-listen workbench-nic-select">
            <span class="nic-iface-label">网卡</span>
            <el-select
              :model-value="nicSelectedInterface"
              placeholder="选择接口"
              size="small"
              class="nic-iface-select workbench-iface-select"
              popper-class="nic-iface-select-popper"
              :disabled="nicIsRunning"
              @update:model-value="setNicInterface"
            >
              <el-option
                v-for="device in nicDevices"
                :key="device.name"
                :label="device.description || device.name"
                :value="device.name"
              >
                <div class="nic-iface-option">
                  <span class="nic-iface-option-name">{{ device.description || device.name }}</span>
                  <el-tag v-if="device.virtual" size="small" type="warning" class="dev-virtual-tag">TUN</el-tag>
                  <el-tag v-else-if="device.name?.startsWith('raw://')" size="small" type="info" class="dev-virtual-tag">免驱</el-tag>
                </div>
              </el-option>
            </el-select>
            <el-button
              class="toolbar-icon-btn"
              size="small"
              title="刷新网卡列表"
              :disabled="nicIsRunning"
              @click="nicRefreshDevices"
            >
              <el-icon><Refresh /></el-icon>
            </el-button>
          </div>
          <el-button
            v-show="showStartButton"
            type="primary"
            :loading="analysisBusy"
            @click="startAnalysis"
          >
            <el-icon v-if="!analysisBusy"><VideoPlay /></el-icon>
            {{ startButtonLabel }}
          </el-button>
          <el-button
            v-show="showStopButton"
            type="danger"
            :loading="analysisBusy"
            @click="stopAnalysis"
          >
            <el-icon v-if="!analysisBusy"><VideoPause /></el-icon>
            {{ stopButtonLabel }}
          </el-button>
        </template>
      </div>
    </header>

    <div v-if="proxyRef?.captureWarning" class="capture-warning" role="alert">
      <span>{{ proxyRef.captureWarning }}</span>
      <el-button
        v-if="proxyRef.canRetrySystemProxyRestore"
        size="small"
        :loading="proxyRef.restoreBusy"
        @click="proxyRef.retrySystemProxyRestore()"
      >重试恢复系统代理</el-button>
      <el-button v-else-if="captureView !== 'http'" size="small" @click="captureView = 'http'">
        查看代理
      </el-button>
    </div>

    <div class="workbench-subbar">
      <template v-if="captureView === 'http'">
        <div class="subbar-filters">
          <HttpFilterBar
            :active-filter="httpActiveFilter"
            :search-text="httpSearchText"
            :session-count="httpSessionCount"
            :counts="proxyFilterCounts"
            @update:active-filter="httpActiveFilter = $event"
            @update:search-text="httpSearchText = $event"
          />
          <div class="workbench-proxy-actions http-tools-actions">
            <el-tooltip :content="proxyPaused ? '继续刷新列表' : '暂停列表刷新（不停止抓包）'" placement="bottom">
              <el-button
                class="toolbar-icon-btn"
                :class="{ 'is-filter-active': proxyPaused }"
                size="small"
                :aria-pressed="proxyPaused"
                :aria-label="proxyPaused ? '继续刷新列表' : '暂停列表刷新'"
                @click="proxyTogglePause"
              >
                <el-icon><VideoPause v-if="!proxyPaused" /><VideoPlay v-else /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip :content="proxyFollowTail ? '已跟随最新，点击关闭' : '跟随最新请求'" placement="bottom">
              <el-button
                class="toolbar-icon-btn"
                :class="{ 'is-filter-active': proxyFollowTail }"
                size="small"
                :aria-pressed="proxyFollowTail"
                aria-label="跟随最新请求"
                @click="proxyToggleFollow"
              >
                <el-icon><Bottom /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip :content="httpAutoDissectTooltip" placement="bottom">
              <span class="http-auto-dissect-wrap">
                <el-button
                  class="toolbar-icon-btn auto-dissect-btn"
                  :class="{ 'auto-dissect-on': proxyHttpAutoDissect }"
                  size="small"
                  :aria-pressed="proxyHttpAutoDissect"
                  aria-label="实时自动解析 HTTP"
                  :disabled="!hasEnabledHttpDissector && !proxyHttpAutoDissect"
                  @click="toggleProxyHttpAutoDissect"
                >
                  <el-icon><MagicStick /></el-icon>
                </el-button>
              </span>
            </el-tooltip>
            <el-tooltip content="一键解析：补跑当前列表中尚未解析的历史 HTTP（实时开关不含历史）" placement="bottom">
              <el-button
                class="toolbar-icon-btn"
                size="small"
                aria-label="一键解析历史 HTTP"
                :loading="proxyHttpBatchDissectBusy"
                :disabled="!hasEnabledHttpDissector || proxyHttpBatchDissectBusy"
                @click="runProxyHttpBatchDissect"
              >
                <el-icon><Finished /></el-icon>
              </el-button>
            </el-tooltip>

            <el-tooltip content="全局搜索：URL、Header 与正文" placement="bottom">
              <el-button class="toolbar-icon-btn" size="small" aria-label="全局搜索" @click="sniffSearchOpen = true">
                <el-icon><Search /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip content="改包规则" placement="bottom">
              <el-button class="toolbar-icon-btn" size="small" aria-label="改包规则" @click="openSniffSettings('rules')">
                <el-icon><EditPen /></el-icon>
              </el-button>
            </el-tooltip>
            <el-button v-if="pausedFlows.length" size="small" type="warning" @click="breakpointDialogOpen = true">
              断点 {{ pausedFlows.length }}
            </el-button>
            <el-dropdown trigger="click" @command="proxyExportCommand">
              <el-button class="toolbar-icon-btn" size="small" title="导出">
                <el-icon><Download /></el-icon>
              </el-button>
              <template #dropdown>
                <el-dropdown-menu>
                  <el-dropdown-item command="json-all">导出全部会话 JSON</el-dropdown-item>
                  <el-dropdown-item command="json-filtered">导出当前筛选列表</el-dropdown-item>
                  <el-dropdown-item command="har">导出 HAR（Chrome DevTools / Charles）</el-dropdown-item>
                  <el-dropdown-item command="har-redacted">导出脱敏 HAR 摘要…</el-dropdown-item>
                </el-dropdown-menu>
              </template>
            </el-dropdown>
            <el-button
              class="toolbar-icon-btn"
              size="small"
              title="导入会话 JSON"
              @click="proxyImportSessions"
            >
              <el-icon><FolderOpened /></el-icon>
            </el-button>
            <el-button class="toolbar-icon-btn" size="small" title="清除" @click="proxyClearData">
              <el-icon><Delete /></el-icon>
            </el-button>
          </div>
        </div>
      </template>
      <div v-else class="subbar-filters">
        <el-radio-group v-model="tcpKindFilter" size="small">
          <el-radio-button value="all">全部</el-radio-button>
          <el-radio-button value="http">HTTP</el-radio-button>
          <el-radio-button value="tls">TLS</el-radio-button>
          <el-radio-button value="tcp">TCP</el-radio-button>
          <el-radio-button value="udp">UDP</el-radio-button>
        </el-radio-group>
        <div class="nic-search-group">
          <el-input
            v-model="nicFilterText"
            size="small"
            class="nic-filter-input"
            placeholder="搜索 IP / 端口..."
            clearable
            :prefix-icon="Search"
          />
        <span
          v-if="nicConnectionCount > 0 || nicPacketCount > 0"
          class="subbar-metrics"
          :title="`${nicConnectionCount}连接·${nicPacketCount}包`"
        >
          {{ nicConnectionCount }}连接·{{ nicPacketCount }}包
        </span>
          <el-button
            class="toolbar-icon-btn"
            :class="{ 'is-filter-active': nicCaptureFilterActive }"
            size="small"
            title="捕获筛选"
            @click="openNicCaptureFilter"
          >
            <el-icon><Filter /></el-icon>
          </el-button>
          <div class="workbench-proxy-actions nic-tools-actions">
            <el-button
              class="toolbar-icon-btn"
              size="small"
              title="导出 pcap（保存到文件）"
              :disabled="nicPacketCount <= 0"
              @click="nicExportPcap"
            >
              <el-icon><Download /></el-icon>
            </el-button>
            <el-button
              class="toolbar-icon-btn"
              size="small"
              title="导入 pcap（打开文件）"
              :disabled="nicIsRunning"
              @click="nicImportPcap"
            >
              <el-icon><FolderOpened /></el-icon>
            </el-button>
            <el-button class="toolbar-icon-btn" size="small" title="清除" @click="nicClearData">
              <el-icon><Delete /></el-icon>
            </el-button>
          </div>
        </div>
      </div>
    </div>

    <CaptureHealthPanel
      v-model="healthOpen"
      :port="proxyRef?.displayPort"
      :configured-ssl="proxySslEnabled"
    />

    <DissectorManagerDialog
      v-model:visible="dissectorManagerVisible"
      @changed="onDissectorsChanged"
    />

    <SniffSearchDialog v-model="sniffSearchOpen" @select="(hit) => proxyApi()?.openSearchMatch?.(hit)" />

    <CaptureProxy
      ref="proxyRef"
      v-show="captureView === 'http'"
      :active="captureView === 'http'"
      class="proxy-panel"
      :active-filter="httpActiveFilter"
      :search-text="httpSearchText"
      @update:running="onProxyRunning"
      @update:transparent-running="onTransparentRunning"
      @update:transparent-mode="onTransparentMode"
      @update:active-filter="httpActiveFilter = $event"
      @update:search-text="httpSearchText = $event"
      @return-search="sniffSearchOpen = true"
      @navigate="$emit('navigate', $event)"
    />
    <CaptureNic
      ref="nicRef"
      v-show="captureView === 'tcp'"
      :active="captureView === 'tcp'"
      :proxy-running="proxyIsRunning"
      :filter-text="nicFilterText"
      :kind-filter="tcpKindFilter"
      :capture-view="captureView"
      class="nic-panel"
      @update:running="onNicRunning"
      @update:filter-text="nicFilterText = $event"
      @update:capture-filter-active="nicCaptureFilterActive = $event"
      @update:stats="onNicStats"
      @update:devices="onNicDevices"
    />
  </div>
</template>

<script setup>
import { ref, computed, watch, onMounted, nextTick } from 'vue';
import ModuleSubNav from '@/components/ui/ModuleSubNav.vue'
import {
  VideoPlay,
  VideoPause,
  Search,
  Filter,
  Setting,
  Delete,
  FirstAidKit,
  Refresh,
  Bottom,
  Cpu,
  MagicStick,
  Finished,
  Download,
  FolderOpened,
  EditPen,
} from '@element-plus/icons-vue';
import { sniffSessions } from '@/composables/useSniffSessions';
import { getPrefSection, patchPrefSection } from '@/utils/preferencesStore';
import * as GoApp from '@/desktop/api';
import CaptureProxy from './capture/CaptureProxy.vue';
import CaptureNic from './capture/CaptureNic.vue';
import CaptureHealthPanel from './capture/CaptureHealthPanel.vue';
import CaptureTasks from './capture/CaptureTasks.vue';
import DissectorManagerDialog from './capture/DissectorManagerDialog.vue';
import HttpFilterBar from './capture/HttpFilterBar.vue';
import { useCommandTarget } from '@/composables/useCommandPalette';
import { COMPONENTS } from '@/constants';
import SniffSearchDialog from './capture/SniffSearchDialog.vue';
import { breakpointDialogOpen, openSniffSettings, pausedFlows } from '@/composables/useSniffSettings';
import './capture/capture-common.css';
import './capture/capture-shell.css';

defineEmits(['navigate']);

const proxyRef = ref(null);
const sniffSearchOpen = ref(false);
const dissectorManagerVisible = ref(false);
const nicRef = ref(null);

const capturePrefs = getPrefSection('capture') || {};

const captureView = ref(capturePrefs.view === 'tcp' ? 'tcp' : 'http');
useCommandTarget(COMPONENTS.CAPTURE, async ({ session }) => {
  captureView.value = 'http';
  sniffSearchOpen.value = session === undefined;
  if (session?.id) {
    await nextTick();
    await proxyRef.value?.openSession(session.id, session);
  }
});
const captureViewItems = [
  { key: 'tcp', label: 'TCP / UDP' },
  { key: 'http', label: 'HTTP / HTTPS' },
]
const proxyIsRunning = ref(false);
const transparentIsRunning = ref(false);
const transparentMode = ref(false);
const nicIsRunning = ref(false);
const analysisBusy = ref(false);
const analysisAction = ref(null);
const transparentBusy = ref(false);
const isElevated = ref(false);
const proxyUiTick = ref(0);

const proxyApi = () => proxyRef.value;

const proxySslEnabled = computed(() => {
  void proxyUiTick.value;
  return Boolean(proxyApi()?.sslEnabled);
});
const proxySslTooltip = computed(() => {
  void proxyUiTick.value;
  return proxyApi()?.sslTooltip || 'SSL';
});
const proxyCertStatus = computed(() => {
  void proxyUiTick.value;
  return proxyApi()?.certStatus || { exists: false, installed: false };
});
const proxyAddrDraft = computed({
  get() {
    void proxyUiTick.value;
    const api = proxyApi();
    if (!api) return '127.0.0.1:8888';
    if (api.isRunning) return api.displayAddr || '127.0.0.1:8888';
    return api.addrDraft || api.displayAddr || '127.0.0.1:8888';
  },
  set(v) {
    proxyApi()?.setAddrDraft?.(v);
    proxyUiTick.value += 1;
  },
});

const syncProxyUi = () => {
  proxyUiTick.value += 1;
};

const applyProxyAddr = () => {
  proxyApi()?.applyAddr?.(proxyAddrDraft.value);
  syncProxyUi();
};
const onProxySslToggle = async (on) => {
  if (proxyIsRunning.value) return;
  if (Boolean(proxySslEnabled.value) === Boolean(on)) return;
  await proxyApi()?.onSslClick?.();
  syncProxyUi();
};
const proxyInstallCert = async () => {
  await proxyApi()?.installCert?.();
  syncProxyUi();
};
const proxyRegenerateCert = async () => {
  await proxyApi()?.regenerateCert?.();
  syncProxyUi();
};
const proxyOpenCertDir = async () => {
  await proxyApi()?.openCertDir?.();
};
const proxySettings = ref(null);
const healthOpen = ref(false);
const proxyRunDiagnose = () => {
  proxySettings.value?.hide?.();
  healthOpen.value = true;
};
const proxyClearData = () => {
  proxyApi()?.clearData?.();
};
const proxyExportSessions = () => {
  proxyApi()?.exportSniffSessions?.();
};
const proxyExportFilteredSessions = () => {
  proxyApi()?.exportFilteredSessions?.();
};
const proxyExportHAR = (redacted = false) => {
  proxyApi()?.exportSniffHAR?.(redacted);
};
const proxyExportCommand = (command) => {
  if (command === 'json-all') proxyExportSessions();
  else if (command === 'json-filtered') proxyExportFilteredSessions();
  else if (command === 'har') proxyExportHAR();
  else if (command === 'har-redacted') proxyExportHAR(true);
};
const proxyImportSessions = () => {
  proxyApi()?.importSniffSessions?.();
};
const httpDissectors = ref([]);

const hasEnabledHttpDissector = computed(() =>
  (httpDissectors.value || []).some(
    (d) => d?.enabled && (d.match?.bindings || []).includes('http-exchange'),
  ),
);

const proxyHttpAutoDissect = computed(() => {
  void proxyUiTick.value;
  return Boolean(proxyApi()?.httpAutoDissect);
});

const proxyPersistBodies = computed(() => {
  void proxyUiTick.value;
  return proxyApi()?.persistBodies !== false;
});

const proxyFilterCounts = computed(() => {
  void proxyUiTick.value;
  void httpSessionCount.value;
  return proxyApi()?.filterCounts || {};
});

const proxyFollowTail = computed(() => {
  void proxyUiTick.value;
  return proxyApi()?.followTail !== false;
});

const proxyPaused = computed(() => {
  void proxyUiTick.value;
  return Boolean(proxyApi()?.paused);
});

const proxyToggleFollow = () => {
  proxyApi()?.toggleFollow?.();
  syncProxyUi();
};

const proxyTogglePause = () => {
  proxyApi()?.togglePause?.();
  syncProxyUi();
};

const onProxyPersistBodiesToggle = async (on) => {
  await proxyApi()?.onPersistBodiesToggle?.(on);
  syncProxyUi();
};

const httpAutoDissectTooltip = computed(() => {
  if (!hasEnabledHttpDissector.value) {
    return '请先配置并启用带 HTTP 投递的解析器';
  }
  return proxyHttpAutoDissect.value
    ? '自动解析已开启（仅新流量；历史请用一键解析）'
    : '自动解析：仅投递新流量中 match 命中的 HTTP';
});

const proxyHttpBatchDissectBusy = ref(false);

const refreshHttpDissectors = async () => {
  try {
    const raw = await GoApp.ListDissectors();
    httpDissectors.value = JSON.parse(raw || '[]');
  } catch {
    httpDissectors.value = [];
  }
  if (!hasEnabledHttpDissector.value && proxyHttpAutoDissect.value) {
    const api = proxyApi();
    if (api?.setHTTPAutoDissectEnabled) {
      await api.setHTTPAutoDissectEnabled(false);
      syncProxyUi();
    }
  }
};

const toggleProxyHttpAutoDissect = async () => {
  const api = proxyApi();
  if (!api?.setHTTPAutoDissectEnabled) return;
  if (!proxyHttpAutoDissect.value && !hasEnabledHttpDissector.value) return;
  await api.setHTTPAutoDissectEnabled(!api.httpAutoDissect);
  syncProxyUi();
};

const runProxyHttpBatchDissect = async () => {
  const api = proxyApi();
  if (!api?.batchHTTPDissect || !hasEnabledHttpDissector.value || proxyHttpBatchDissectBusy.value) return;
  proxyHttpBatchDissectBusy.value = true;
  try {
    await api.batchHTTPDissect();
  } finally {
    proxyHttpBatchDissectBusy.value = false;
    syncProxyUi();
  }
};

const nicDevices = ref([]);
const nicSelectedInterface = ref('');
const nicPacketCount = ref(0);
const nicConnectionCount = ref(0);

const nicApi = () => nicRef.value;

const onNicStats = ({ packetCount = 0, connectionCount = 0 } = {}) => {
  nicPacketCount.value = packetCount;
  nicConnectionCount.value = connectionCount;
};

const onNicDevices = ({ devices = [], selectedInterface = '' } = {}) => {
  nicDevices.value = Array.isArray(devices) ? devices : [];
  nicSelectedInterface.value = selectedInterface || '';
};

const setNicInterface = (name) => {
  nicApi()?.setSelectedInterface?.(name);
  nicSelectedInterface.value = name || '';
};

const nicRefreshDevices = async () => {
  await nicApi()?.refreshDevices?.();
};

const openDissectorManager = () => {
  dissectorManagerVisible.value = true;
};

const onDissectorsChanged = () => {
  nicApi()?.reloadDissectors?.();
  void refreshHttpDissectors();
};

const nicClearData = () => {
  nicApi()?.clearData?.();
};

const nicExportPcap = () => {
  nicApi()?.exportNicPcap?.();
};

const nicImportPcap = () => {
  nicApi()?.importNicPcap?.();
};
// 搜索框不跨重启保留，避免上次 IP 过滤把新会话「滤没」
const nicFilterText = ref('');
const tcpKindFilter = ref(capturePrefs.kindFilter || 'all');
const nicCaptureFilterActive = ref(false);
const httpActiveFilter = ref('all');
const httpSearchText = ref('');

if (capturePrefs.filterText) {
  patchPrefSection('capture', { filterText: '' });
}

const httpSessionCount = computed(() => sniffSessions.value.length);

watch(captureView, (view) => {
  patchPrefSection('capture', { view });
  if (view === 'http') requestAnimationFrame(syncProxyUi);
});

watch(tcpKindFilter, (kindFilter) => {
  patchPrefSection('capture', { kindFilter });
});

const openNicCaptureFilter = () => {
  nicRef.value?.openCaptureFilter();
};

const currentModeRunning = computed(() =>
  captureView.value === 'http' ? proxyIsRunning.value : nicIsRunning.value,
);

const startButtonLabel = computed(() => {
  if (analysisBusy.value) return '启动中...';
  return '网卡抓包';
});

const stopButtonLabel = computed(() => {
  if (analysisBusy.value) return '停止中...';
  return '停止网卡';
});

const showStartButton = computed(() => {
  if (analysisBusy.value) return analysisAction.value === 'start';
  return !currentModeRunning.value;
});

const showStopButton = computed(() => {
  if (analysisBusy.value) return analysisAction.value === 'stop';
  return currentModeRunning.value;
});

/** 显式代理捕获（改了系统代理）；透明独占时本地 MITM 虽在跑，但不算「代理捕获」 */
const explicitProxyRunning = computed(
  () => proxyIsRunning.value && !transparentMode.value,
);
const httpCaptureActive = computed(
  () => explicitProxyRunning.value || transparentIsRunning.value,
);

const showProxyStartButton = computed(() => !explicitProxyRunning.value);
const showProxyStopButton = computed(() => explicitProxyRunning.value);
const showTransparentStartButton = computed(() => !transparentIsRunning.value);
const showTransparentStopButton = computed(() => transparentIsRunning.value);

const transparentTooltip = computed(() => {
  void proxyUiTick.value;
  const helperReady = Boolean(proxyApi()?.globalRedirectStatus?.helperConnected);
  if (isElevated.value || helperReady) {
    return '不改系统代理，通过 WinDivert 双栈捕获 TCP 连接（端口、进程与 QUIC 阻断见抓包设置）';
  }
  return '不改系统代理，首次点击会按需请求一次 UAC 启动后台抓包助手（主界面无需管理员运行，不影响文件拖拽）';
});

const proxyStartDisabledReason = computed(() => {
  if (proxyRef.value?.restoreBusy) return '请等待系统代理恢复完成';
  if (transparentIsRunning.value) return '请先停止透明捕获，再启动代理捕获';
  return '';
});

onMounted(async () => {
  try {
    isElevated.value = Boolean(await GoApp.IsElevated());
  } catch {
    isElevated.value = false;
  }
  // 子组件 expose 就绪后刷新顶栏代理控件
  requestAnimationFrame(syncProxyUi);
  void refreshHttpDissectors();
});

const waitForModeState = (expectRunning, timeoutMs = 4000) =>
  new Promise((resolve) => {
    const start = Date.now();
    const tick = () => {
      if (currentModeRunning.value === expectRunning) {
        resolve();
        return;
      }
      if (Date.now() - start >= timeoutMs) {
        resolve();
        return;
      }
      setTimeout(tick, 40);
    };
    tick();
  });

const onProxyRunning = (v) => {
  proxyIsRunning.value = v;
  syncProxyUi();
};

const onTransparentRunning = (v) => {
  transparentIsRunning.value = v;
  syncProxyUi();
};

const onTransparentMode = (v) => {
  transparentMode.value = v;
  syncProxyUi();
};

const onNicRunning = (v) => {
  nicIsRunning.value = v;
};

const startProxyAnalysis = async () => {
  analysisBusy.value = true;
  analysisAction.value = 'start-proxy';
  try {
    if (!proxyIsRunning.value) {
      await proxyRef.value?.startCapture();
    }
    await waitForModeState(true);
  } finally {
    analysisBusy.value = false;
    analysisAction.value = null;
  }
};

const stopProxyAnalysis = async () => {
  analysisBusy.value = true;
  analysisAction.value = 'stop-proxy';
  try {
    if (proxyIsRunning.value) {
      await proxyRef.value?.stopCapture();
    }
    await waitForModeState(false);
  } finally {
    analysisBusy.value = false;
    analysisAction.value = null;
  }
};

const startTransparentAnalysis = async () => {
  transparentBusy.value = true;
  try {
    const fn = proxyRef.value?.startTransparentCapture;
    if (typeof fn !== 'function') {
      console.error('startTransparentCapture unavailable');
      return;
    }
    await fn();
  } catch (e) {
    console.error('startTransparentAnalysis failed', e);
  } finally {
    transparentBusy.value = false;
  }
};

const stopTransparentAnalysis = async () => {
  transparentBusy.value = true;
  try {
    const fn = proxyRef.value?.stopTransparentCapture;
    if (typeof fn !== 'function') {
      console.error('stopTransparentCapture unavailable');
      return;
    }
    await fn();
  } catch (e) {
    console.error('stopTransparentAnalysis failed', e);
  } finally {
    transparentBusy.value = false;
  }
};

const startAnalysis = async () => {
  analysisBusy.value = true;
  analysisAction.value = 'start';
  try {
    if (!nicIsRunning.value) {
      const started = await nicRef.value?.startCapture();
      if (!started) return;
    }
    await waitForModeState(true);
  } finally {
    analysisBusy.value = false;
    analysisAction.value = null;
  }
};

const stopAnalysis = async () => {
  analysisBusy.value = true;
  analysisAction.value = 'stop';
  try {
    if (nicIsRunning.value) {
      await nicRef.value?.stopCapture();
    }
    await waitForModeState(false);
  } finally {
    analysisBusy.value = false;
    analysisAction.value = null;
  }
};
</script>

<style scoped>
.capture-warning {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 12px;
  background: var(--status-warning-bg);
  color: var(--status-warning-fg);
  border-bottom: 1px solid var(--status-warning-border);
  font-size: var(--sniff-fs-xs, 12px);
  overflow-wrap: anywhere;
}
.view-dot.has-warning { background: var(--el-color-warning); }
.workbench-header:has(.capture-task-tools) { flex-wrap: wrap; row-gap: 4px; }
.workbench-head-right:has(.capture-task-tools) { flex-wrap: wrap; margin-left: auto; }
.workbench-head-right:has(.capture-task-tools) > .el-button { margin-left: 0; }
@media (max-width: 640px) {
  /* The same action stays available in the proxy settings popover. */
  .capture-container .capture-health-trigger { display: none; }
}
</style>
