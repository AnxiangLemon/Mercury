import { ElMessageBox } from 'element-plus'
import { Browser } from '@/desktop/runtime'
import { reportOperationError } from '@/utils/notification'
import { formatError } from '@/utils/errorMessage'

const NPCAP_URL = 'https://npcap.com/#download'
const GUIDE_CLASS = 'mercury-message-box sniff-start-guide'

/**
 * @typedef {'cert' | 'port' | 'sysproxy' | 'npcap' | 'admin' | 'iface' | 'generic'} SniffGuideKind
 * @typedef {{
 *   kind: SniffGuideKind,
 *   title: string,
 *   body: string,
 *   confirmText: string,
 *   showCancel?: boolean,
 *   cancelText?: string,
 *   action?: 'installCert' | 'openCertDir' | 'openNpcap' | null,
 * }} SniffGuide
 */

/**
 * @param {unknown} error
 * @param {{ mode?: 'http' | 'nic' }} [ctx]
 * @returns {SniffGuide}
 */
function classifySniffStartError(error, ctx = {}) {
  const detail = formatError(error)
  const lower = detail.toLowerCase()
  const mode = ctx.mode === 'nic' ? 'nic' : 'http'

  if (
    detail.includes('根证书') ||
    detail.includes('信任库') ||
    lower.includes('certificate') ||
    detail.includes('生成根证书')
  ) {
    return {
      kind: 'cert',
      title: 'HTTPS 解密需要根证书',
      body: [
        detail,
        '',
        '建议：',
        '1. 点击「安装证书」写入系统信任库',
        '2. 若仍失败，打开证书目录手动安装 Mercury-root.crt',
        '3. 或暂时关闭 SSL，仅用隧道模式抓 HTTP',
      ].join('\n'),
      confirmText: '安装证书',
      showCancel: true,
      cancelText: '关闭',
      action: 'installCert',
    }
  }

  if (
    (detail.includes('端口') && (detail.includes('占用') || detail.includes('监听'))) ||
    lower.includes('address already in use') ||
    lower.includes('only one usage') ||
    (lower.includes('bind') && lower.includes('fail'))
  ) {
    return {
      kind: 'port',
      title: '代理端口不可用',
      body: [
        detail,
        '',
        '建议：',
        '1. 在 Sniff → HTTP 面板修改代理端口',
        '2. 关闭占用端口的 Clash / Fiddler / 其它本地代理',
        '3. 改完后再点「代理抓包」',
      ].join('\n'),
      confirmText: '知道了',
      action: null,
    }
  }

  if (detail.includes('系统代理')) {
    return {
      kind: 'sysproxy',
      title: '系统代理设置失败',
      body: [
        detail,
        '',
        '建议：',
        '1. 以管理员身份重新运行 Mercury',
        '2. 检查是否有安全软件拦截代理设置',
        '3. 手动将系统代理设为 127.0.0.1:当前端口 后重试',
      ].join('\n'),
      confirmText: '知道了',
      action: null,
    }
  }

  if (
    detail.includes('Npcap') ||
    detail.includes('枚举网卡') ||
    detail.includes('打开网卡') ||
    lower.includes('npcap') ||
    lower.includes('wpcap') ||
    lower.includes('pcap')
  ) {
    return {
      kind: 'npcap',
      title: '网卡捕获无法启动',
      body: [
        detail,
        '',
        '建议：',
        '1. 安装 Npcap（安装时勾选 WinPcap API 兼容）',
        '2. 安装后重启 Mercury，并以管理员运行',
        '3. 回到 TCP/UDP 视图刷新网卡列表后再启动',
      ].join('\n'),
      confirmText: '打开 Npcap 下载页',
      showCancel: true,
      cancelText: '关闭',
      action: 'openNpcap',
    }
  }

  if (
    detail.includes('已取消管理员授权') ||
    detail.includes('管理员') ||
    lower.includes('access is denied') ||
    lower.includes('permission denied') ||
    lower.includes('privilege')
  ) {
    return {
      kind: 'admin',
      title: '需要授权后台抓包助手',
      body: [
        detail,
        '',
        '建议：',
        '1. 重新点击启动，并在弹出的 Windows UAC 提示框中选择「是」授权后台抓包助手',
        '2. 授权一次即可在本轮会话内持续使用，主窗口无需以管理员身份启动',
      ].join('\n'),
      confirmText: '知道了',
      action: null,
    }
  }

  if (
    detail.includes('网卡') ||
    detail.includes('接口') ||
    lower.includes('interface') ||
    mode === 'nic'
  ) {
    return {
      kind: 'iface',
      title: mode === 'nic' ? '网卡捕获启动失败' : '启动失败',
      body: [
        detail,
        '',
        '建议：',
        mode === 'nic'
          ? '1. 确认已选择网卡，并刷新网卡列表\n2. 安装 Npcap 并以管理员运行\n3. 换一块有 IP 的物理/虚拟网卡再试'
          : '1. 查看上方错误详情\n2. 检查端口、证书与系统代理后重试',
      ].join('\n'),
      confirmText: mode === 'nic' ? '打开 Npcap 下载页' : '知道了',
      showCancel: mode === 'nic',
      cancelText: '关闭',
      action: mode === 'nic' ? 'openNpcap' : null,
    }
  }

  return {
    kind: 'generic',
    title: '代理启动失败',
    body: [
      detail,
      '',
      '建议：',
      mode === 'http'
        ? '1. 检查端口是否被占用\n2. HTTPS 解密需先安装根证书\n3. 启动后可用「诊断」排查'
        : '1. 安装 Npcap 并以管理员运行\n2. 刷新并重选网卡\n3. 仍失败时查看底部状态栏详情',
    ].join('\n'),
    confirmText: '知道了',
    action: null,
  }
}

/**
 * 启动失败：状态栏 + toast + 引导对话框（可选动作）
 * @param {unknown} error
 * @param {{
 *   mode?: 'http' | 'nic',
 *   actionLabel?: string,
 *   onInstallCert?: () => Promise<void>,
 *   onOpenCertDir?: () => Promise<void>,
 * }} [ctx]
 */
export async function showSniffStartGuide(error, ctx = {}) {
  if (error === 'cancel') return

  const actionLabel = ctx.actionLabel || (ctx.mode === 'nic' ? '启动捕获' : '启动代理')
  reportOperationError(actionLabel, error)

  const guide = classifySniffStartError(error, ctx)

  try {
    await ElMessageBox.confirm(guide.body, guide.title, {
      appendTo: document.body,
      confirmButtonText: guide.confirmText,
      cancelButtonText: guide.cancelText || '关闭',
      showCancelButton: !!guide.showCancel,
      type: 'warning',
      customClass: GUIDE_CLASS,
      dangerouslyUseHTMLString: false,
    })
  } catch {
    return
  }

  try {
    if (guide.action === 'installCert' && ctx.onInstallCert) {
      await ctx.onInstallCert()
    } else if (guide.action === 'openCertDir' && ctx.onOpenCertDir) {
      await ctx.onOpenCertDir()
    } else if (guide.action === 'openNpcap') {
      await Browser.OpenURL(NPCAP_URL)
    }
  } catch (e) {
    reportOperationError('处理引导操作', e)
  }
}
