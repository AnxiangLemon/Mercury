import { ref, computed, watch } from 'vue';
import { ElMessageBox } from 'element-plus';
import { showNotification, toastWarning, toastInfo, toastError } from '@/utils/notification';
import { showSniffStartGuide } from '@/utils/sniffStartGuide';
import { STATUS_TYPE } from '@/composables/appStatus';
import { confirmDialog } from '@/utils/confirm';
import { Events } from '@/desktop/runtime';
import * as GoApp from '@/desktop/api';
import { loadSniffConfig, saveSniffConfig, resolveEnableMITM, parseListenAddr, formatListenAddr } from '@/composables/useSniffConfig';
import { loadSniffSessionsFromBackend } from '@/composables/useSniffSessions';
import { formatBytes } from '@/utils/sniff';

function formatTransparentError(err, fallback = '启动透明捕获失败') {
  const raw = String(err?.message || err || '').trim();
  if (!raw) return fallback;
  const text = raw.replace(/^Error:\s*/i, '');
  if (/已取消管理员授权|UAC/i.test(text)) {
    return '已取消管理员授权（UAC）：透明抓包需授权一次后台抓包助手';
  }
  if (/access is denied|需要管理员|管理员权限|privilege/i.test(text)) {
    return '请在弹出的系统 UAC 窗口中允许授权后台抓包助手';
  }
  if (/找不到 WinDivert|未找到 WinDivert|WinDivert\.dll|WinDivert64\.sys|file not found/i.test(text)) {
    return '未找到 WinDivert 组件，请将 WinDivert.dll 与 WinDivert64.sys 放到程序目录下的 drv 文件夹';
  }
  if (/HTTPS|SSL|证书/i.test(text)) {
    return text.length > 80 ? '请先启用 SSL 并安装根证书' : text;
  }
  const short = text
    .replace(/启动 WinDivert 失败[:：]?\s*/i, '')
    .replace(/WinDivert 未就绪[:：]?\s*/i, '')
    .replace(/（可先仅启动垫片[\s\S]*）/g, '')
    .trim();
  return short.length > 100 ? `${short.slice(0, 100)}…` : short || fallback;
}

/** 代理控制：监听地址、证书与 SSL、启停、透明捕获、状态轮询与抓包事件。 */
export function useSniffProxyControl({ applySessionBatch }) {
  const sniffCfg = loadSniffConfig();
  const listenHost = ref(sniffCfg.host || '127.0.0.1');
  const proxyPort = ref(sniffCfg.port);
  const portDraft = ref(sniffCfg.port);
  const addrDraft = ref(formatListenAddr(sniffCfg.host || '127.0.0.1', sniffCfg.port));
  /** 用户手动关闭 SSL 时为 false；null 表示随证书自动 */
  const mitmUserOff = ref(sniffCfg.enableMITM === false);
  const enableMITM = ref(false);
  const isRunning = ref(false);
  const transparentRunning = ref(false);
  const transparentBusy = ref(false);
  /** HTTP 列表自动投递解析器（宿主按 match 过滤） */
  const httpAutoDissect = ref(!!sniffCfg.httpAutoDissect);

  /** 是否把请求/响应正文写入磁盘 */
  const persistBodies = ref(sniffCfg.persistBodies !== false);

  const proxyStatus = ref({
    running: false,
    host: '127.0.0.1',
    port: 8888,
    mitmEnabled: false,
    requestCount: 0,
    systemProxyEnabled: false,
    systemProxyServer: '',
    transparentMode: false,
    winHttpSyncLimited: false,
    listenAddr: '127.0.0.1',
    storeBytes: 0,
    storeLimit: 0,
    storeFull: false,
    persistBodies: true,
  });
  const transparentMode = computed(() => Boolean(proxyStatus.value.transparentMode));
  const storeUsageLabel = computed(() => {
    const used = proxyStatus.value.storeBytes || 0;
    const limit = proxyStatus.value.storeLimit || 0;
    if (!limit) return '';
    return `${formatBytes(used)} / ${formatBytes(limit)}`;
  });

  const certStatus = ref({
    exists: false,
    installed: false,
    certDir: '',
    certPath: '',
    commonName: 'Mercury Rust Root CA',
    thumbprint: '',
  });
  const globalRedirectStatus = ref({
    shimRunning: false,
    shimAddr: '0.0.0.0:8889',
    windivertReady: false,
    proxyRunning: false,
    proxyPort: 8888,
    helperConnected: false,
  });
  const displayPort = computed(() =>
    isRunning.value ? proxyStatus.value.port || proxyPort.value : proxyPort.value
  );
  const displayHost = computed(() =>
    isRunning.value ? proxyStatus.value.host || listenHost.value : listenHost.value
  );
  const displayAddr = computed(() => formatListenAddr(displayHost.value, displayPort.value));

  const sslEnabled = computed(
    () => certStatus.value.installed && enableMITM.value
  );

  const sslTooltip = computed(() => {
    if (!certStatus.value.installed) {
      return certStatus.value.exists ? '证书未信任，点击安装并启用 SSL' : '未安装根证书，点击安装';
    }
    return sslEnabled.value ? 'SSL已启用（HTTPS 解密）' : 'SSL已关闭，点击开启';
  });

  let refreshInterval = null;
  let unsubscribeSniff = null;

  async function onPersistBodiesToggle(on) {
    const enabled = !!on;
    persistBodies.value = enabled;
    persistSniffConfig();
    try {
      const msg = await GoApp.SetSniffPersistBodies(enabled);
      proxyStatus.value.persistBodies = enabled;
      if (msg) toastInfo(msg);
    } catch (e) {
      // A cleanup error may leave storage safely disabled. Use the backend's
      // effective state rather than re-enabling persistence on the next launch.
      const actual = await GoApp.GetCaptureStatus().catch(() => null);
      persistBodies.value = actual?.persistBodies ?? false;
      persistSniffConfig();
      toastError(String(e?.message || e || '设置失败'));
    }
  }

  async function setHTTPAutoDissectEnabled(on) {
    const enabled = !!on;
    httpAutoDissect.value = enabled;
    persistSniffConfig();
    try {
      await GoApp.SetHTTPAutoDissect(enabled);
      if (enabled) toastInfo('已开启 HTTP 自动解析（仅投递 match 命中，不含历史）');
    } catch (e) {
      toastError(String(e?.message || e || '设置失败'));
    }
  }

  const syncMITMFromCert = () => {
    enableMITM.value = resolveEnableMITM(certStatus.value.installed, mitmUserOff.value ? false : null);
  };

  const persistSniffConfig = () => {
    saveSniffConfig({
      host: listenHost.value,
      port: proxyPort.value,
      enableMITM: certStatus.value.installed && !enableMITM.value ? false : null,
      httpAutoDissect: httpAutoDissect.value,
      persistBodies: persistBodies.value,
    });
    mitmUserOff.value = certStatus.value.installed && !enableMITM.value;
  };

  const syncAddrDraft = () => {
    addrDraft.value = formatListenAddr(listenHost.value, proxyPort.value);
    portDraft.value = proxyPort.value;
  };

  const applyPort = () => {
    applyAddr(formatListenAddr(listenHost.value, portDraft.value));
  };

  const applyAddr = (text = addrDraft.value) => {
    const parsed = parseListenAddr(text);
    if (!parsed) {
      toastWarning('地址格式应为 host:port，例如 127.0.0.1:8888');
      syncAddrDraft();
      return;
    }
    const host = String(parsed.host || '').trim();
    const p = Number(parsed.port);
    if (!host) {
      toastWarning('请填写监听 IP 或主机名');
      syncAddrDraft();
      return;
    }
    if (!Number.isFinite(p) || p < 1024 || p > 65535) {
      toastWarning('端口范围 1024–65535');
      syncAddrDraft();
      return;
    }
    const changed = host !== listenHost.value || p !== proxyPort.value;
    listenHost.value = host;
    proxyPort.value = p;
    syncAddrDraft();
    if (!changed) return;
    persistSniffConfig();
    showNotification({
      message: `代理地址已保存: ${formatListenAddr(host, p)}`,
      type: STATUS_TYPE.SUCCESS,
    });
  };

  const onSslClick = async () => {
    if (isRunning.value) return;
    if (!certStatus.value.installed) {
      try {
        await confirmDialog('安装并信任根证书后将自动启用 SSL（HTTPS 解密）。是否继续？', '启用 SSL', {
          type: 'info',
          confirmButtonText: '安装证书',
        });
        await installCert();
      } catch (e) {
        if (e !== 'cancel') toastError(String(e));
      }
      return;
    }
    enableMITM.value = !enableMITM.value;
    persistSniffConfig();
    showNotification({
      message: enableMITM.value ? 'SSL 已启用' : 'SSL 已关闭（隧道模式）',
      type: STATUS_TYPE.SUCCESS,
    });
  };

  const loadCertStatus = async () => {
    try {
      certStatus.value = await GoApp.GetCertStatus();
      syncMITMFromCert();
      persistSniffConfig();
    } catch (e) {
      console.error(e);
    }
  };

  const refreshProxyStatus = async () => {
    try {
      const st = await GoApp.GetCaptureStatus();
      proxyStatus.value = { ...proxyStatus.value, ...st };
      isRunning.value = st.running;
    } catch (e) {
      console.error(e);
    }
  };

  const refreshGlobalRedirectStatus = async () => {
    try {
      const st = await GoApp.GetGlobalRedirectStatus();
      globalRedirectStatus.value = { ...globalRedirectStatus.value, ...st };
      transparentRunning.value = Boolean(st.shimRunning && st.windivertReady);
    } catch (e) {
      console.error(e);
    }
  };

  let unsubscribeSniffWarn = null;
  let unsubscribeSniffImported = null;

  const bindSniffEvents = () => {
    if (unsubscribeSniff) return;
    unsubscribeSniff = Events.On('sniff-session-batch', ({ data: batch }) => applySessionBatch(batch));
    unsubscribeSniffWarn = Events.On('sniff-capture-warn', ({ data: msg }) => {
      if (msg) toastWarning(String(msg));
      void refreshProxyStatus();
    });
    unsubscribeSniffImported = Events.On('sniff-sessions-imported', () => {
      void loadSniffSessionsFromBackend();
      void refreshProxyStatus();
    });
  };

  const unbindSniffEvents = () => {
    if (unsubscribeSniff) {
      unsubscribeSniff();
      unsubscribeSniff = null;
    }
    if (unsubscribeSniffWarn) {
      unsubscribeSniffWarn();
      unsubscribeSniffWarn = null;
    }
    if (unsubscribeSniffImported) {
      unsubscribeSniffImported();
      unsubscribeSniffImported = null;
    }
  };

  const startAutoRefresh = () => {
    stopAutoRefresh();
    bindSniffEvents();
    refreshInterval = setInterval(() => {
      void refreshProxyStatus();
      void refreshGlobalRedirectStatus();
    }, 2000);
  };

  const stopAutoRefresh = () => {
    unbindSniffEvents();
    if (refreshInterval) {
      clearInterval(refreshInterval);
      refreshInterval = null;
    }
  };

  const installCert = async () => {
    try {
      showNotification({ message: await GoApp.InstallRootCert(), type: STATUS_TYPE.SUCCESS });
      await loadCertStatus();
      if (certStatus.value.installed) {
        mitmUserOff.value = false;
        enableMITM.value = true;
        persistSniffConfig();
        showNotification({ message: '证书已信任，SSL 已自动启用', type: STATUS_TYPE.SUCCESS });
      }
    } catch (e) {
      toastError(String(e));
    }
  };

  const regenerateCert = async () => {
    if (isRunning.value) {
      toastWarning('请先停止当前捕获再重置根证书');
      return;
    }
    try {
      await confirmDialog(
        '将重新生成一张全新的「Mercury Rust Root CA」根证书并导入系统信任库（不会影响旧版或其它软件的证书）。是否继续？',
        '重置并安装根证书',
        { type: 'warning', confirmButtonText: '重新生成并安装', confirmButtonType: 'primary' },
      );
      const msg = await GoApp.RegenerateRootCert();
      showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
      await loadCertStatus();
      if (certStatus.value.installed) {
        mitmUserOff.value = false;
        enableMITM.value = true;
        persistSniffConfig();
      }
    } catch (e) {
      if (e !== 'cancel') toastError(String(e));
    }
  };

  const openCertDir = async () => {
    try {
      toastInfo(`证书目录: ${await GoApp.OpenCertDirectory()}`);
    } catch (e) {
      toastError(String(e));
    }
  };

  const startCapture = async () => {
    try {
      if (enableMITM.value && !certStatus.value.installed) {
        await confirmDialog(
          'HTTPS 解密需要安装并信任根证书。是否现在安装？',
          '安装根证书',
          { type: 'warning', confirmButtonText: '安装并启动', confirmButtonType: 'primary' },
        );
        const msg = await GoApp.InstallRootCert();
        showNotification({ message: msg, type: STATUS_TYPE.SUCCESS });
        await loadCertStatus();
        if (!certStatus.value.installed) return;
        mitmUserOff.value = false;
        enableMITM.value = true;
        persistSniffConfig();
      }
      const result = await GoApp.StartCapture(listenHost.value, proxyPort.value, enableMITM.value);
      isRunning.value = true;
      proxyStatus.value = {
        ...proxyStatus.value,
        running: true,
        host: listenHost.value,
        port: proxyPort.value,
        mitmEnabled: enableMITM.value,
      };
      showNotification({ message: result, type: STATUS_TYPE.SUCCESS });
      startAutoRefresh();
      // 状态与历史列表不阻塞启停按钮
      void refreshProxyStatus();
      void loadSniffSessionsFromBackend();
    } catch (e) {
      await showSniffStartGuide(e, {
        mode: 'http',
        actionLabel: '启动代理',
        onInstallCert: installCert,
        onOpenCertDir: openCertDir,
      });
    }
  };

  const stopCapture = async () => {
    try {
      const result = await GoApp.StopCapture();
      isRunning.value = false;
      transparentRunning.value = false;
      proxyStatus.value = { ...proxyStatus.value, running: false };
      stopAutoRefresh();
      showNotification({ message: result || '代理已停止', type: STATUS_TYPE.SUCCESS });
      void refreshProxyStatus();
    } catch (e) {
      toastError(String(e));
    }
  };

  const startTransparentCapture = async () => {
    transparentBusy.value = true;
    try {
      if (!isRunning.value) {
        if (!certStatus.value.installed) {
          await confirmDialog(
            '透明 HTTPS 捕获需要安装并信任根证书「Mercury Rust Root CA」。是否现在安装？',
            '启动透明捕获',
            { type: 'warning', confirmButtonText: '安装并启动', confirmButtonType: 'primary' },
          );
          const certMessage = await GoApp.InstallRootCert();
          showNotification({ message: certMessage, type: STATUS_TYPE.SUCCESS });
          await loadCertStatus();
          if (!certStatus.value.installed) return;
        }
        mitmUserOff.value = false;
        enableMITM.value = true;
        persistSniffConfig();
        const result = await GoApp.StartTransparentCapture(listenHost.value, proxyPort.value, 8889);
        isRunning.value = true;
        await Promise.all([refreshGlobalRedirectStatus(), refreshProxyStatus()]);
        startAutoRefresh();
        void loadSniffSessionsFromBackend();
        showNotification({ message: result, type: STATUS_TYPE.SUCCESS });
        return;
      }
      if (!sslEnabled.value) {
        toastWarning('透明 HTTPS 捕获需要启用 SSL 并信任根证书');
        return;
      }
      const result = await GoApp.StartGlobalRedirect(8889, true);
      await Promise.all([refreshGlobalRedirectStatus(), refreshProxyStatus()]);
      showNotification({ message: result, type: STATUS_TYPE.SUCCESS });
    } catch (e) {
      if (e !== 'cancel') toastError(formatTransparentError(e));
    } finally {
      transparentBusy.value = false;
    }
  };

  const stopTransparentCapture = async () => {
    transparentBusy.value = true;
    try {
      const result = await GoApp.StopGlobalRedirect();
      transparentRunning.value = false;
      await Promise.all([refreshGlobalRedirectStatus(), refreshProxyStatus()]);
      showNotification({ message: result, type: STATUS_TYPE.SUCCESS });
    } catch (e) {
      toastError(formatTransparentError(e, '停止透明捕获失败'));
    } finally {
      transparentBusy.value = false;
    }
  };

  const runDiagnose = async () => {
    try {
      const result = await GoApp.DiagnoseHTTPSProxy();
      ElMessageBox.alert(result, '嗅探诊断', {
        confirmButtonText: '知道了',
        customClass: 'diagnose-message-box',
      });
    } catch (e) {
      toastError(String(e));
    }
  };

  watch([listenHost, proxyPort], () => {
    syncAddrDraft();
    if (!isRunning.value) persistSniffConfig();
  });

  watch(enableMITM, () => {
    if (!isRunning.value) persistSniffConfig();
  });

  const initSniffView = async () => {
    syncMITMFromCert();
    await loadCertStatus();
    await refreshProxyStatus();
    await refreshGlobalRedirectStatus();
    // Migrate an older local opt-out. Enabling body persistence always requires
    // an explicit toggle, including after a failed or stale status read.
    if (proxyStatus.value.persistBodies === false) {
      persistBodies.value = false;
      persistSniffConfig();
    } else if (!persistBodies.value) {
      await onPersistBodiesToggle(false);
    }
    await loadSniffSessionsFromBackend();
    try {
      await GoApp.SetHTTPAutoDissect(!!httpAutoDissect.value);
    } catch {
      /* 后端未就绪时忽略 */
    }
    if (isRunning.value) {
      startAutoRefresh();
    }
  };

  return {
    listenHost, portDraft, addrDraft, enableMITM, isRunning, transparentRunning, transparentBusy,
    httpAutoDissect, persistBodies, proxyStatus, transparentMode, storeUsageLabel, certStatus,
    globalRedirectStatus, displayPort, displayHost, displayAddr, sslEnabled, sslTooltip,
    onPersistBodiesToggle, setHTTPAutoDissectEnabled, applyPort, applyAddr, onSslClick,
    refreshProxyStatus, startAutoRefresh, stopAutoRefresh, installCert, regenerateCert,
    openCertDir, startCapture, stopCapture, startTransparentCapture, stopTransparentCapture,
    runDiagnose, initSniffView,
  };
}
