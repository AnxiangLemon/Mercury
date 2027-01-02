pub mod breakpoints;
pub mod cert;
pub mod dissect;
pub mod helper;
pub mod nic;
pub mod process;
pub mod proxy;
pub mod redir;
pub mod rules;
pub mod settings;
pub mod storage;
pub mod sysproxy;
mod tasks;
pub mod types;

use crate::breakpoints::PausedFlow;
use crate::dissect::DissectManager;
use crate::nic::NicManager;
use crate::process::{is_elevated, listener_process};
use crate::proxy::CaptureManager;
use crate::redir::GlobalRedirectManager;
use crate::redir::filter::RedirectFilter;
use crate::settings::SniffSettings;
use crate::storage::har::HarSelection;
use crate::storage::search::{MAX_DECODED_BODY_BYTES, SearchQuery, decode_for_capture};
use crate::types::{DEFAULT_PROXY_PORT, DEFAULT_SHIM_PORT};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use mercury_core::Context;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use url::Url;

pub const METHODS: &[&str] = &[
    // Proxy / MITM / Transparent Capture
    "StartCapture",
    "StartTransparentCapture",
    "StopCapture",
    "StartGlobalRedirect",
    "StopGlobalRedirect",
    "GetGlobalRedirectStatus",
    "GetCaptureHealth",
    "GetCaptureMonitor",
    "GetCaptureStatus",
    "StartCaptureTask",
    "ListCaptureTasks",
    "GetCaptureTaskPage",
    "GetCaptureTaskPreview",
    "StopCaptureTask",
    "DeleteCaptureTask",
    "DiagnoseHTTPSProxy",
    "RetrySystemProxyRestore",
    "IsElevated",
    // Root Cert
    "GetCertStatus",
    "InstallRootCert",
    "RegenerateRootCert",
    "OpenCertDirectory",
    // Sessions / History / Search / Export
    "GetCaptures",
    "GetCapturePage",
    "GetCaptureDiagnosticPage",
    "GetCaptureChanges",
    "GetCaptureWsPage",
    "GetCaptureSummary",
    "GetCaptureWorkspaceSummaries",
    "GetCaptureDetail",
    "GetCapturePartChunk",
    "GetSniffRequestBody",
    "DeleteCapture",
    "ClearCaptures",
    "SetSniffPersistBodies",
    "GetHistoryLimit",
    "SetHistoryLimit",
    "HistoryLoadError",
    "SearchSniffSessions",
    "CancelSniffSearch",
    "ExportSniffSessionsToPath",
    "ExportSniffSessionsByIDs",
    "ImportSniffSessionsPath",
    "ExportSniffHARToPath",
    "ExportRedactedSniffHARToPath",
    "ExportRedactedSniffHARSelectionToPath",
    // Settings / Rules / Breakpoints
    "GetSniffSettings",
    "SaveSniffSettings",
    "BypassSniffHost",
    "ListBreakpoints",
    "ResolveBreakpoint",
    "ReleaseBreakpoints",
    // NIC Packet Capture
    "GetPacketDevices",
    "StartPacketCapture",
    "StopPacketCapture",
    "SetPacketCaptureFilter",
    "GetPacketStatus",
    "GetNicConnections",
    "GetConnectionPackets",
    "GetPacketLayerTree",
    "ExportConnectionHex",
    "ClearPackets",
    "SetNicPacketStreamEnabled",
    "ExportNicPcapToPath",
    "ExportNicConnectionPcapToPath",
    "ImportNicPcapPath",
    // Dissectors (TCP + HTTP)
    "ListDissectors",
    "SaveDissector",
    "DeleteDissector",
    "PingDissector",
    "GetDissectorsDir",
    "DissectPbDecode",
    "StartDissectSession",
    "StopDissectSession",
    "SetHTTPAutoDissect",
    "StartHTTPDissect",
    "BatchHTTPDissect",
];

#[derive(Clone)]
pub struct CaptureService {
    ctx: Context,
    isolated: bool,
    transitioning: Arc<tokio::sync::Mutex<()>>,
    tasks: Arc<tasks::CaptureTasks>,
    pub proxy: Arc<CaptureManager>,
    pub redir: Arc<GlobalRedirectManager>,
    pub nic: Arc<NicManager>,
    pub dissect: Arc<DissectManager>,
}

// The redirect may be waiting for user consent when the invoking task is
// cancelled. Only undo the listener this command actually started.
struct PendingListener<'a> {
    proxy: &'a CaptureManager,
    epoch: u64,
    armed: bool,
}
impl Drop for PendingListener<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.proxy.rollback_start(self.epoch);
        }
    }
}

impl CaptureService {
    pub fn new(ctx: Context) -> Self {
        let proxy = CaptureManager::new(ctx.clone());
        Self::with_proxy(ctx, proxy, false)
    }

    /// Loopback tests use an in-memory proxy configuration and never install a CA.
    pub fn isolated(ctx: Context) -> Self {
        let proxy = CaptureManager::isolated(ctx.clone());
        Self::with_proxy(ctx, proxy, true)
    }

    fn with_proxy(ctx: Context, proxy: Arc<CaptureManager>, isolated: bool) -> Self {
        let redir = Arc::new(GlobalRedirectManager::new());
        let nic = NicManager::new(ctx.clone());
        let dissect = DissectManager::new(ctx.clone());

        // Wire capture manager callbacks to Tauri events & HTTP auto-dissect
        {
            let emit_ctx = ctx.clone();
            let proxy_weak = Arc::downgrade(&proxy);
            let dissect_ref = dissect.clone();
            proxy.set_on_batch(move |batch| {
                emit_ctx.emit("sniff-session-batch", json!(batch));
                if dissect_ref.is_http_auto_dissect()
                    && let Some(p) = proxy_weak.upgrade()
                    && let Some(rt) = p.runtime_handle()
                {
                    for s in batch {
                        let ready = s.status_code > 0 || s.response_size > 0 || !s.error.is_empty();
                        if ready
                            && !s.streaming
                            && (s.request_size > 0 || s.response_size > 0)
                            && s.dissect_status.is_empty()
                        {
                            let d = dissect_ref.clone();
                            let p2 = p.clone();
                            let id = s.id.clone();
                            rt.spawn(async move {
                                let _ = d.dissect_http_session(&p2, &id, "", false).await;
                            });
                        }
                    }
                }
            });
        }
        {
            let emit_ctx = ctx.clone();
            proxy.set_on_warn(move |msg| {
                emit_ctx.emit("sniff-capture-warn", json!(msg));
            });
        }
        {
            let emit_ctx = ctx.clone();
            proxy.breakpoints.set_on_change(move |flows| {
                emit_ctx.emit("sniff-breakpoints", json!(flows));
            });
        }
        {
            let emit_ctx = ctx.clone();
            proxy.store.set_on_pruned(move |ids| {
                emit_ctx.emit("sniff-history-pruned", json!(ids));
            });
        }
        {
            let d = dissect.clone();
            nic.set_on_packet_stored(move |conn_key, pkt| {
                d.on_nic_packet(conn_key, pkt);
            });
        }
        {
            let r = redir.clone();
            proxy.set_external_draining(move || r.draining());
        }

        Self {
            ctx,
            isolated,
            transitioning: Arc::default(),
            tasks: Arc::default(),
            proxy,
            redir,
            nic,
            dissect,
        }
    }

    /// Graceful shutdown: restore system proxy, stop WinDivert / Helper, stop NIC capture, flush DBs.
    pub fn shutdown(&self) {
        self.tasks.shutdown();
        let redir_shutdown = self.redir.begin_shutdown();
        self.proxy.stop_for_shutdown_with(redir_shutdown);
        let _ = self.nic.stop();
        self.dissect.stop_all("shutdown");
        if !self.isolated {
            crate::helper::global_helper().shutdown();
        }
    }

    /// Returns the local HTTP proxy URL if the Mercury proxy is currently running.
    pub fn active_proxy_url(&self) -> Option<String> {
        if self.proxy.is_running() {
            Some(format!("http://{}", self.proxy.local_endpoint()))
        } else {
            None
        }
    }

    fn build_redirect_filter(&self) -> RedirectFilter {
        let s = self.proxy.settings();
        let mut filter = RedirectFilter {
            ports: s.redirect.ports,
            include: s.redirect.include_processes,
            exclude: s.redirect.exclude_processes,
            block_quic: s.redirect.block_quic,
            ipv4_only: false,
            excluded_pids: vec![std::process::id()],
        };
        if s.upstream.enabled
            && let Some(proc_name) = local_proxy_process(&s.upstream.url)
            && !proc_name.is_empty()
        {
            filter.exclude.push(proc_name);
        }
        filter
    }

    async fn nic_command<T: Send + 'static>(
        &self,
        command: impl FnOnce(Arc<NicManager>) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let nic = self.nic.clone();
        tokio::task::spawn_blocking(move || command(nic))
            .await
            .map_err(|e| format!("网卡任务异常: {e}"))?
    }

    pub async fn dispatch(&self, method: &str, args: &[Value]) -> Result<Value, String> {
        // Do not queue a stale start while a previous start is waiting for consent.
        // Stop can always cancel an in-flight redirect or listener start.
        let _transition = matches!(
            method,
            "StartCapture"
                | "StartTransparentCapture"
                | "StartGlobalRedirect"
                | "RetrySystemProxyRestore"
        )
        .then(|| {
            self.transitioning
                .try_lock()
                .map_err(|_| "代理正在切换或导入会话，请稍后重试".to_owned())
        })
        .transpose()?;
        let epoch = self.proxy.epoch();
        if self.isolated
            && matches!(
                method,
                "InstallRootCert"
                    | "RegenerateRootCert"
                    | "OpenCertDirectory"
                    | "GetCertStatus"
                    | "StartPacketCapture"
                    | "GetPacketDevices"
                    | "StartGlobalRedirect"
                    | "StartTransparentCapture"
            )
        {
            return Err("隔离实例不提供系统集成功能".into());
        }
        match method {
            "StartCaptureTask" => {
                let options = serde_json::from_value(args.first().cloned().unwrap_or(Value::Null))
                    .map_err(|_| "请检查临时任务名称、端口和选项")?;
                Ok(json!(self.tasks.start(&self.proxy, options).await?))
            }
            "ListCaptureTasks" => Ok(json!(self.tasks.list())),
            "GetCaptureTaskPage" => {
                let id = str_arg(args, 0).ok_or("需要指定临时任务")?;
                let before = args.get(1).and_then(Value::as_i64).unwrap_or_default();
                let limit = usize_arg(args, 2).unwrap_or(100);
                Ok(json!(self.tasks.page(id, before, limit)?))
            }
            "GetCaptureTaskPreview" => {
                let id = str_arg(args, 0).ok_or("需要指定临时任务")?;
                let session = str_arg(args, 1).ok_or("需要指定临时会话")?;
                Ok(json!(self.tasks.preview(id, session)?))
            }
            "StopCaptureTask" => {
                self.tasks
                    .stop(str_arg(args, 0).ok_or("需要指定临时任务")?)
                    .await?;
                Ok(json!(true))
            }
            "DeleteCaptureTask" => {
                self.tasks
                    .delete(str_arg(args, 0).ok_or("需要指定临时任务")?)?;
                Ok(json!(true))
            }
            "StartCapture" => {
                let host = str_arg(args, 0).unwrap_or("127.0.0.1");
                let port = u16_arg(args, 1).unwrap_or(DEFAULT_PROXY_PORT);
                let mitm = bool_arg(args, 2).unwrap_or(true);
                let msg = self.proxy.start(host, port, mitm, false).await?;
                Ok(json!(msg))
            }
            "StartTransparentCapture" => {
                let host = str_arg(args, 0).unwrap_or("127.0.0.1");
                let port = u16_arg(args, 1).unwrap_or(DEFAULT_PROXY_PORT);
                let shim_port = u16_arg(args, 2).unwrap_or(DEFAULT_SHIM_PORT);
                let started_here = !self.proxy.is_running();
                if started_here {
                    self.proxy.start(host, port, true, true).await?;
                } else if !self.proxy.mitm_enabled() {
                    return Err("当前代理未启用 HTTPS 解密，请先停止后重新启动透明捕获".into());
                }
                let mut rollback = PendingListener {
                    proxy: &self.proxy,
                    epoch,
                    armed: started_here,
                };
                let filter = self.build_redirect_filter();
                match self
                    .redir
                    .start(self.proxy.clone(), shim_port, true, filter)
                    .await
                {
                    Ok(msg) => {
                        if let Err(e) = self.proxy.set_system_proxy_for_session(epoch, false) {
                            let cleanup = self.redir.stop_and_wait().await;
                            rollback.armed = false;
                            if started_here {
                                self.proxy.stop_epoch_and_wait(Some(epoch)).await?;
                            }
                            cleanup?;
                            return Err(format!("恢复系统代理失败: {e}"));
                        }
                        rollback.armed = false;
                        Ok(json!(msg))
                    }
                    Err(e) => {
                        rollback.armed = false;
                        if started_here {
                            self.proxy.stop_epoch_and_wait(Some(epoch)).await?;
                        }
                        Err(e)
                    }
                }
            }
            "StopCapture" => {
                let (redirect, msg) =
                    tokio::join!(self.redir.stop_and_wait(), self.proxy.stop_and_wait());
                let msg = msg?;
                redirect?;
                Ok(json!(msg))
            }
            "StartGlobalRedirect" => {
                let shim_port = u16_arg(args, 0).unwrap_or(DEFAULT_SHIM_PORT);
                let use_wd = bool_arg(args, 1).unwrap_or(true);
                if !self.proxy.is_running() {
                    return Err("请先启动 HTTP 代理嗅探（并启用 HTTPS 解密 + 安装根证书）".into());
                }
                if !self.proxy.mitm_enabled() {
                    return Err("全局嗅探需要启用 HTTPS 解密".into());
                }
                let filter = self.build_redirect_filter();
                let msg = self
                    .redir
                    .start(self.proxy.clone(), shim_port, use_wd, filter)
                    .await?;
                if !self.proxy.is_running() || self.proxy.epoch() != epoch {
                    self.redir.stop_and_wait().await?;
                    return Err("代理会话已停止或变更".into());
                }
                if use_wd && let Err(e) = self.proxy.set_system_proxy_for_session(epoch, false) {
                    self.redir.stop_and_wait().await?;
                    return Err(format!("恢复系统代理失败: {e}"));
                }
                Ok(json!(msg))
            }
            "StopGlobalRedirect" => {
                let was_wd = self.redir.uses_windivert();
                let stopped = self.redir.stop_and_wait().await;
                if stopped.as_ref().copied().unwrap_or(was_wd) && self.proxy.is_running() {
                    let transparent = self.proxy.started_transparent();
                    let cleanup = if transparent {
                        self.proxy
                            .stop_epoch_and_wait(Some(epoch))
                            .await
                            .map(|_| ())
                    } else {
                        self.proxy.set_system_proxy_for_session(epoch, true)
                    };
                    if let (Err(stop), Err(recover)) = (&stopped, &cleanup) {
                        return Err(format!("{stop}，恢复代理状态失败: {recover}"));
                    }
                    cleanup?;
                    stopped?;
                    if transparent {
                        return Ok(json!("透明捕获及本地代理已停止"));
                    }
                } else {
                    stopped?;
                }
                Ok(json!("全局重定向已停止"))
            }
            "GetGlobalRedirectStatus" => Ok(json!(
                self.redir
                    .status(self.proxy.is_running(), self.proxy.port())
            )),
            "GetCaptureHealth" => {
                let configured_port = u16_arg(args, 0).filter(|&port| port > 0);
                let proxy = self.proxy.clone();
                let redir = self.redir.clone();
                tokio::task::spawn_blocking(move || proxy.health(configured_port, &redir))
                    .await
                    .map_err(|_| "抓包诊断暂不可用".to_owned())
            }
            "GetCaptureStatus" => Ok(json!(self.proxy.status())),
            "GetCaptureMonitor" => {
                let proxy = self.proxy.clone();
                tokio::task::spawn_blocking(move || proxy.monitor_snapshot())
                    .await
                    .map_err(|_| "抓包监控暂不可用".to_owned())
            }
            "DiagnoseHTTPSProxy" => Ok(json!(self.proxy.diagnose_https_proxy())),
            "RetrySystemProxyRestore" => {
                self.proxy.retry_system_proxy_restore()?;
                Ok(json!("系统代理恢复检查已完成"))
            }
            "IsElevated" => Ok(json!(is_elevated())),

            // Root Cert
            "GetCertStatus" => {
                let cm = cert::global_cert_manager()?;
                Ok(json!(cm.status()))
            }
            "InstallRootCert" => Ok(json!(cert::install_root_cert()?)),
            "RegenerateRootCert" => Ok(json!(cert::regenerate_and_install_root_cert()?)),
            "OpenCertDirectory" => Ok(json!(cert::open_cert_dir()?)),

            // Sessions
            "GetCaptures" => Ok(json!(self.proxy.get_captures())),
            "GetCaptureDiagnosticPage" => {
                let before = i64_arg(args, 0).unwrap_or(0);
                let limit = usize_arg(args, 1).unwrap_or(500);
                let focus = str_arg(args, 2).unwrap_or("").to_owned();
                let store = self.proxy.store.clone();
                tokio::task::spawn_blocking(move || {
                    json!(store.diagnostic_page(before, limit, &focus))
                })
                .await
                .map_err(|_| "读取抓包摘要失败".to_owned())
            }
            "GetCapturePage" => {
                let before = i64_arg(args, 0).unwrap_or(0);
                let limit = usize_arg(args, 1).unwrap_or(500);
                let host = str_arg(args, 2).unwrap_or("");
                Ok(json!(self.proxy.get_page(before, limit, host)))
            }
            "GetCaptureChanges" => {
                let since = args.first().and_then(Value::as_u64).unwrap_or(0);
                let limit = usize_arg(args, 1).unwrap_or(0);
                Ok(json!(self.proxy.store.changes_after(since, limit)))
            }
            "GetCaptureWsPage" => {
                let id = str_arg(args, 0).unwrap_or("");
                let after = usize_arg(args, 1);
                let limit = usize_arg(args, 2).unwrap_or(0);
                Ok(json!(self.proxy.store.ws_page(id, after, limit)?))
            }
            "GetCaptureSummary" => {
                let id = str_arg(args, 0).unwrap_or("");
                Ok(json!(self.proxy.get_summary(id)?))
            }
            "GetCaptureWorkspaceSummaries" => {
                let keys = args
                    .first()
                    .and_then(Value::as_array)
                    .ok_or("缺少工作区会话引用")?;
                Ok(json!(self.proxy.store.workspace_summaries(keys)?))
            }
            "GetCaptureDetail" => {
                let id = str_arg(args, 0).unwrap_or("");
                // Retain the complete result for callers of the original command.
                if bool_arg(args, 1).unwrap_or(true) {
                    Ok(json!(self.proxy.get_detail(id)?))
                } else {
                    Ok(json!(self.proxy.store.get_detail_without_ws(id)?))
                }
            }
            "GetCapturePartChunk" => {
                let id = str_arg(args, 0).unwrap_or("");
                let part = str_arg(args, 1).unwrap_or("");
                let index = usize_arg(args, 2).unwrap_or(0);
                let offset = i64_arg(args, 3).unwrap_or(0);
                let limit = usize_arg(args, 4).unwrap_or(0);
                Ok(json!(
                    self.proxy.get_part_chunk(id, part, index, offset, limit)?
                ))
            }
            "GetSniffRequestBody" => {
                let id = str_arg(args, 0).unwrap_or("");
                let req = self
                    .proxy
                    .store
                    .get_raw_session(id)
                    .ok_or_else(|| "会话不存在或已过期".to_owned())?;
                if req.request_body_truncated {
                    return Err("请求正文只保留了部分内容，无法作为完整请求打开".into());
                }
                if req.request_body_decode_failed {
                    return Err("请求正文解压失败，无法作为已解压请求打开".into());
                }
                let mut body = self.proxy.store.read_full_body(&req, false)?;
                if body.len() > MAX_DECODED_BODY_BYTES {
                    return Err("请求正文超过 32 MiB".into());
                }
                // Earlier v3 sessions may hold either encoded bytes or already
                // decoded content with the original HTTP headers. New captures
                // tag the latter explicitly, including gzip files sent via gzip.
                if !req.request_body_decoded {
                    if body.is_empty() && req.request_size > 0 && req.protocol != "WebSocket" {
                        return Err("历史记录未保存请求正文，无法作为完整请求打开".into());
                    }
                    if let Ok(Some((decoded, truncated))) = decode_for_capture(&body, &req.headers)
                    {
                        if truncated {
                            return Err("解压后的请求正文超过 32 MiB，无法完整打开".into());
                        }
                        body = decoded;
                    }
                }
                Ok(json!(B64.encode(body)))
            }
            "DeleteCapture" => {
                let id = str_arg(args, 0).unwrap_or("");
                if !self.proxy.delete_capture(id) {
                    return Err("会话不存在或已过期".into());
                }
                Ok(json!("已删除会话"))
            }
            "ClearCaptures" => {
                self.proxy.clear_captures()?;
                Ok(json!("已清空所有捕获数据"))
            }
            "SetSniffPersistBodies" => {
                let enabled = bool_arg(args, 0).unwrap_or(true);
                self.proxy.store.set_persist_bodies(enabled)?;
                let msg = if enabled {
                    "已开启抓包正文落盘（仅对新会话生效）"
                } else {
                    "已关闭抓包正文落盘，已落盘会话已移除正文并脱敏敏感头"
                };
                Ok(json!(msg))
            }
            "GetHistoryLimit" => Ok(json!(self.proxy.store.get_history_limit()?)),
            "SetHistoryLimit" => {
                let limit = usize_arg(args, 0).unwrap_or(0);
                self.proxy.store.set_history_limit(limit)?;
                Ok(Value::Null)
            }
            "HistoryLoadError" => Ok(json!(self.proxy.store.history_load_error())),
            "SearchSniffSessions" => {
                let query: SearchQuery =
                    serde_json::from_value(args.first().cloned().unwrap_or(Value::Null))
                        .map_err(|e| format!("搜索参数无效: {e}"))?;
                let proxy = self.proxy.clone();
                let res = tokio::task::spawn_blocking(move || proxy.search(&query))
                    .await
                    .map_err(|e| e.to_string())??;
                Ok(json!(res))
            }
            "CancelSniffSearch" => {
                self.proxy.cancel_search();
                Ok(Value::Null)
            }
            "ExportSniffSessionsToPath"
            | "ExportSniffSessionsByIDs"
            | "ExportSniffHARToPath"
            | "ExportRedactedSniffHARToPath"
            | "ExportRedactedSniffHARSelectionToPath" => {
                let by_id = method == "ExportSniffSessionsByIDs";
                let selection = (method == "ExportRedactedSniffHARSelectionToPath")
                    .then(|| HarSelection::parse(args.first()))
                    .transpose()?;
                let har = matches!(
                    method,
                    "ExportSniffHARToPath" | "ExportRedactedSniffHARToPath"
                );
                let redacted = selection.is_some() || method == "ExportRedactedSniffHARToPath";
                let ids: Option<Vec<String>> = if by_id {
                    Some(
                        serde_json::from_value(args.first().cloned().unwrap_or_else(|| json!([])))
                            .map_err(|e| format!("ID 列表无效: {e}"))?,
                    )
                } else {
                    None
                };
                let path = str_arg(args, usize::from(by_id || selection.is_some()))
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if path.is_empty() {
                    return Err("路径为空".into());
                }
                let proxy = self.proxy.clone();
                tokio::task::spawn_blocking(move || {
                    let n = if let Some(selection) = selection {
                        selection.write(&proxy.store, Path::new(&path))?
                    } else if har {
                        proxy.export_har(Path::new(&path), redacted)?
                    } else {
                        proxy
                            .store
                            .write_snapshot_to_file(Path::new(&path), ids.as_deref())?
                    };
                    let label = if redacted { "脱敏会话" } else { "会话" };
                    Ok(json!(format!("已导出 {n} 条{label}到 {path}")))
                })
                .await
                .map_err(|e| format!("导出会话失败：{e}"))?
            }
            "ImportSniffSessionsPath" => {
                let path = str_arg(args, 0).unwrap_or("").trim();
                if path.is_empty() {
                    return Err("路径为空".into());
                }
                // Keep the gate until SQLite finishes even if the caller closes
                // its window. Never mix the previous run's final writes into the import.
                let gate = self
                    .transitioning
                    .clone()
                    .try_lock_owned()
                    .map_err(|_| "代理正在切换或导入会话，请稍后重试".to_string())?;
                self.redir.wait_until_stopped().await?;
                self.proxy.wait_until_stopped().await?;
                let path = path.to_owned();
                let store = self.proxy.store.clone();
                let ctx = self.ctx.clone();
                tokio::task::spawn_blocking(move || {
                    let _gate = gate;
                    let (imported, _) = store.read_snapshot_from_file(Path::new(&path))?;
                    ctx.emit("sniff-sessions-imported", json!(imported));
                    Ok(json!(format!("已导入 {imported} 条会话")))
                })
                .await
                .map_err(|e| format!("导入会话失败：{e}"))?
            }

            // Settings / Rules / Breakpoints
            "GetSniffSettings" => Ok(json!(self.proxy.settings())),
            "SaveSniffSettings" => {
                let s: SniffSettings =
                    serde_json::from_value(args.first().cloned().unwrap_or(Value::Null))
                        .map_err(|e| format!("抓包设置格式无效: {e}"))?;
                let proxy = self.proxy.clone();
                let saved = tokio::task::spawn_blocking(move || proxy.save_settings(s))
                    .await
                    .map_err(|e| format!("保存抓包设置失败: {e}"))??;
                Ok(json!(saved))
            }
            "BypassSniffHost" => {
                let host = str_arg(args, 0).unwrap_or("").to_owned();
                let proxy = self.proxy.clone();
                let saved = tokio::task::spawn_blocking(move || proxy.bypass_host(&host))
                    .await
                    .map_err(|e| format!("保存主机范围失败: {e}"))??;
                Ok(json!(saved))
            }
            "ListBreakpoints" => Ok(json!(self.proxy.list_breakpoints())),
            "ResolveBreakpoint" => {
                let id = str_arg(args, 0).unwrap_or("");
                let abort = bool_arg(args, 1).unwrap_or(false);
                let modified = bool_arg(args, 2).unwrap_or(false);
                let edited: PausedFlow = args
                    .get(3)
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                self.proxy.resolve_breakpoint(id, abort, modified, edited)?;
                Ok(Value::Null)
            }
            "ReleaseBreakpoints" => {
                self.proxy.release_breakpoints();
                Ok(Value::Null)
            }

            // NIC Packet Capture
            "GetPacketDevices" => Ok(json!(self.nic_command(|nic| nic.get_devices()).await?)),
            "StartPacketCapture" => {
                let iface = str_arg(args, 0).unwrap_or("").to_owned();
                let bpf = str_arg(args, 1).unwrap_or("").to_owned();
                Ok(json!(
                    self.nic_command(move |nic| nic.start(&iface, &bpf)).await?
                ))
            }
            "StopPacketCapture" => {
                let msg = self.nic_command(|nic| nic.stop()).await?;
                self.dissect.stop_all("capture_stopped");
                Ok(json!(msg))
            }
            "SetPacketCaptureFilter" => {
                let bpf = str_arg(args, 0).unwrap_or("").to_owned();
                self.nic_command(move |nic| nic.set_filter(&bpf)).await?;
                Ok(Value::Null)
            }
            "GetPacketStatus" => Ok(json!(self.nic.status())),
            "GetNicConnections" => Ok(json!(self.nic.get_connections())),
            "GetConnectionPackets" => {
                let conn_key = str_arg(args, 0).unwrap_or("");
                let offset = i64_arg(args, 1).unwrap_or(0);
                let limit = usize_arg(args, 2).unwrap_or(500);
                Ok(json!(
                    self.nic.get_connection_packets(conn_key, offset, limit)
                ))
            }
            "GetPacketLayerTree" => {
                let packet_id = str_arg(args, 0).unwrap_or("");
                Ok(json!(self.nic.get_packet_layer_tree(packet_id)?))
            }
            "ExportConnectionHex" => {
                let conn_key = str_arg(args, 0).unwrap_or("");
                Ok(json!(self.nic.export_connection_hex(conn_key)?))
            }
            "ClearPackets" => {
                self.dissect.stop_all("packets_cleared");
                Ok(json!(self.nic_command(|nic| nic.clear_packets()).await?))
            }
            "SetNicPacketStreamEnabled" => {
                let enabled = bool_arg(args, 0).unwrap_or(true);
                self.nic
                    .set_packet_stream_enabled(enabled, bool_arg(args, 1).unwrap_or(false));
                Ok(Value::Null)
            }
            "ExportNicPcapToPath" => {
                let path = str_arg(args, 0).unwrap_or("").trim();
                if path.is_empty() {
                    return Err("路径为空".into());
                }
                let n = self.nic.export_pcap(Path::new(path), None)?;
                Ok(json!(format!("已导出 {n} 个包到 {path}")))
            }
            "ExportNicConnectionPcapToPath" => {
                let conn_key = str_arg(args, 0).unwrap_or("").trim();
                let path = str_arg(args, 1).unwrap_or("").trim();
                if conn_key.is_empty() || path.is_empty() {
                    return Err("参数无效".into());
                }
                let n = self.nic.export_pcap(Path::new(path), Some(conn_key))?;
                Ok(json!(format!("已导出 {n} 个包到 {path}")))
            }
            "ImportNicPcapPath" => {
                let path = str_arg(args, 0).unwrap_or("").trim().to_owned();
                if path.is_empty() {
                    return Err("路径为空".into());
                }
                let nic = self.nic.clone();
                let msg = tokio::task::spawn_blocking(move || nic.import_pcap(Path::new(&path)))
                    .await
                    .map_err(|e| e.to_string())??;
                Ok(json!(msg))
            }

            // Dissectors
            "ListDissectors" => Ok(json!(self.dissect.list_dissectors()?)),
            "SaveDissector" => {
                let raw = str_arg(args, 0).unwrap_or("");
                Ok(json!(self.dissect.save_dissector(raw)?))
            }
            "DeleteDissector" => {
                let id = str_arg(args, 0).unwrap_or("");
                Ok(json!(self.dissect.delete_dissector(id)?))
            }
            "PingDissector" => {
                let id = str_arg(args, 0).unwrap_or("");
                Ok(json!(self.dissect.ping_dissector(id).await?))
            }
            "GetDissectorsDir" => Ok(json!(self.dissect.get_dissectors_dir())),
            "DissectPbDecode" => {
                let did = str_arg(args, 0).unwrap_or("");
                let hex_data = str_arg(args, 1).unwrap_or("");
                let cgi = i64_arg(args, 2).unwrap_or(0) as i32;
                let dir = str_arg(args, 3).unwrap_or("");
                Ok(json!(
                    self.dissect.pb_decode(did, hex_data, cgi, dir).await?
                ))
            }
            "StartDissectSession" => {
                let conn_key = str_arg(args, 0).unwrap_or("");
                let did = str_arg(args, 1).unwrap_or("");
                Ok(json!(
                    self.dissect
                        .start_nic_session(&self.nic, conn_key, did)
                        .await?
                ))
            }
            "StopDissectSession" => {
                let sid = str_arg(args, 0).unwrap_or("");
                Ok(json!(self.dissect.stop_session(sid, "user_stop")?))
            }
            "SetHTTPAutoDissect" => {
                let enabled = bool_arg(args, 0).unwrap_or(false);
                Ok(json!(self.dissect.set_http_auto_dissect(enabled)))
            }
            "StartHTTPDissect" => {
                let cid = str_arg(args, 0).unwrap_or("");
                let did = str_arg(args, 1).unwrap_or("");
                let val = self
                    .dissect
                    .dissect_http_session(&self.proxy, cid, did, true)
                    .await?;
                Ok(json!(val.to_string()))
            }
            "BatchHTTPDissect" => Ok(json!(self.dissect.batch_http_dissect(&self.proxy).await?)),

            other => Err(format!("未知抓包命令：{other}")),
        }
    }
}

fn local_proxy_process(raw: &str) -> Option<String> {
    let with_scheme = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("http://{raw}")
    };
    let u = Url::parse(&with_scheme).ok()?;
    let host = u.host_str()?;
    if !crate::settings::is_loopback_host(host) {
        return None;
    }
    let port = u.port_or_known_default()?;
    Some(listener_process(port))
}

fn str_arg(args: &[Value], i: usize) -> Option<&str> {
    args.get(i).and_then(Value::as_str)
}
fn bool_arg(args: &[Value], i: usize) -> Option<bool> {
    args.get(i).and_then(Value::as_bool)
}
fn i64_arg(args: &[Value], i: usize) -> Option<i64> {
    args.get(i).and_then(Value::as_i64)
}
fn u16_arg(args: &[Value], i: usize) -> Option<u16> {
    args.get(i)
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
}
fn usize_arg(args: &[Value], i: usize) -> Option<usize> {
    args.get(i).and_then(Value::as_u64).map(|v| v as usize)
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::types::CaptureRequest;
    use std::time::{Duration, Instant};

    fn fixture() -> (tempfile::TempDir, CaptureService, u16) {
        let tmp = tempfile::tempdir().unwrap();
        let service = CaptureService::isolated(Context::new(tmp.path().to_owned()));
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        (tmp, service, port)
    }

    #[tokio::test]
    async fn redacted_har_selection_requires_all_original_sessions_and_keeps_capture_order() {
        let (tmp, svc, _) = fixture();
        let path = tmp.path().join("selection.har");
        let method = "ExportRedactedSniffHARSelectionToPath";
        let mut keys = Vec::new();
        for (seq, status_code) in [(1, 201), (2, 302), (3, 404)] {
            let row = svc
                .proxy
                .store
                .upsert(CaptureRequest {
                    id: format!("private-id-{seq}"),
                    seq,
                    host: format!("private-{seq}.invalid"),
                    url: format!("https://private-{seq}.invalid/private-path?key=private-query"),
                    method: "POST".into(),
                    req_body_raw: b"private-request".to_vec(),
                    resp_body_raw: b"private-response".to_vec(),
                    error: "private-error".into(),
                    status_code,
                    ..Default::default()
                })
                .unwrap();
            keys.push(json!({"id":row.id, "seq":row.seq, "timestamp":row.timestamp}));
        }
        let selection = json!([keys[2], keys[0]]);
        svc.dispatch(method, &[selection.clone(), json!(path)])
            .await
            .unwrap();
        let output = std::fs::read_to_string(&path).unwrap();
        assert!(!output.contains("private-"));
        let data: Value = serde_json::from_str(&output).unwrap();
        let entries = data["log"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        for (entry, status, host) in [(&entries[0], 201, 1), (&entries[1], 404, 2)] {
            assert_eq!(entry["response"]["status"], status);
            assert_eq!(
                entry["request"]["url"],
                format!("https://host-{host}.example.invalid/")
            );
            assert!(entry["request"].get("postData").is_none());
            assert!(entry["response"]["content"].get("text").is_none());
        }

        let mut wrong_seq = keys[2].clone();
        wrong_seq["seq"] = json!(4);
        let mut wrong_time = keys[2].clone();
        wrong_time["timestamp"] = json!("2001-02-03T04:05:06Z");
        std::fs::write(&path, "keep original").unwrap();
        for invalid in [
            Value::Null,
            json!([]),
            json!([{"id":"private-input"}]),
            json!([keys[0], keys[0]]),
            json!([keys[0], wrong_seq]),
            json!([keys[0], wrong_time]),
        ] {
            let error = svc
                .dispatch(method, &[invalid, json!(path)])
                .await
                .unwrap_err();
            assert!(!error.contains("private-"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep original");
        }
        assert!(svc.proxy.delete_capture("private-id-3"));
        assert!(
            svc.dispatch(method, &[selection, json!(path)])
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "keep original");
    }

    #[tokio::test]
    async fn restore_and_import_cannot_replace_a_running_capture() {
        let (tmp, svc, port) = fixture();
        let path = tmp.path().join("empty.json");
        svc.proxy.store.write_snapshot_to_file(&path, None).unwrap();
        svc.proxy
            .store
            .upsert(CaptureRequest {
                id: "retained".into(),
                ..Default::default()
            })
            .unwrap();
        svc.dispatch(
            "StartCapture",
            &[json!("127.0.0.1"), json!(port), json!(false)],
        )
        .await
        .unwrap();
        let running = svc.dispatch("GetCaptureStatus", &[]).await.unwrap();
        assert_eq!(running["systemProxyState"], "active");
        assert_eq!(running["systemProxyEnabled"], true);
        let health = svc.dispatch("GetCaptureHealth", &[json!(1)]).await.unwrap();
        assert_eq!(health["port"], port);
        assert_eq!(health["systemProxyState"], "active");
        assert_eq!(health["requestCount"], 0);
        assert!(health["lastRequestAt"].is_null());
        assert_eq!(health["historyCount"], 1);
        assert!(svc.dispatch("RetrySystemProxyRestore", &[]).await.is_err());
        assert!(
            svc.dispatch("ImportSniffSessionsPath", &[json!(path)])
                .await
                .is_err()
        );
        assert!(svc.proxy.status().system_proxy_enabled);
        assert!(svc.proxy.get_summary("retained").is_ok());
        svc.dispatch("StopCapture", &[]).await.unwrap();
        svc.dispatch("RetrySystemProxyRestore", &[]).await.unwrap();
        let stopped = svc.dispatch("GetCaptureStatus", &[]).await.unwrap();
        assert_eq!(stopped["systemProxyState"], "inactive");
        assert_eq!(stopped["systemProxyEnabled"], false);
        svc.dispatch("ImportSniffSessionsPath", &[json!(path)])
            .await
            .unwrap();
        assert!(svc.proxy.get_captures().is_empty());
    }

    #[tokio::test]
    async fn a_request_preview_is_not_a_complete_replay_body() {
        let (_tmp, svc, _) = fixture();
        let mut req = CaptureRequest {
            id: "preview".into(),
            request_size: 12,
            request_body_truncated: true,
            request_body_decoded: true,
            req_body_raw: b"first part".to_vec(),
            ..Default::default()
        };
        svc.proxy.store.upsert(req.clone()).unwrap();
        let result = svc
            .dispatch("GetSniffRequestBody", &[json!("preview")])
            .await;
        assert!(result.unwrap_err().contains("部分"));
        // Before the flags existed, v3 also stored plain content under its
        // original encoding header. It must stay readable after the upgrade.
        req.request_body_truncated = false;
        req.request_body_decoded = false;
        req.headers.insert("Content-Encoding".into(), "gzip".into());
        svc.proxy.store.upsert(req).unwrap();
        assert_eq!(
            svc.dispatch("GetSniffRequestBody", &[json!("preview")])
                .await
                .unwrap(),
            B64.encode(b"first part")
        );
    }

    #[tokio::test]
    async fn cancelled_start_only_rolls_back_its_own_listener() {
        let (_tmp, svc, port) = fixture();
        let epoch = svc.proxy.epoch();
        svc.proxy
            .start("127.0.0.1", port, false, true)
            .await
            .unwrap();
        let pending = PendingListener {
            proxy: &svc.proxy,
            epoch,
            armed: true,
        };
        drop(pending);
        assert!(!svc.proxy.is_running());
        svc.proxy
            .start("127.0.0.1", port, false, false)
            .await
            .unwrap();
        assert!(svc.proxy.status().system_proxy_enabled);
        assert!(
            svc.proxy
                .set_system_proxy_for_session(epoch, false)
                .is_err()
        );
        assert!(svc.proxy.stop_epoch_and_wait(Some(epoch)).await.is_err());
        assert!(svc.proxy.status().system_proxy_enabled);
        svc.dispatch("StopCapture", &[]).await.unwrap();
        assert!(svc.proxy.enable_system_proxy().is_err());
        assert!(svc.proxy.status().system_proxy_server.is_empty());
        let _rebound = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn overlapping_starts_publish_only_one_listener() {
        let (_tmp, svc, port) = fixture();
        let (first, second) = tokio::join!(
            svc.proxy.start("127.0.0.1", port, false, true),
            svc.proxy.start("127.0.0.1", port, false, true)
        );
        assert!(first.is_ok() && second.is_ok());
        assert!(svc.proxy.is_running());
        svc.proxy.stop_and_wait().await.unwrap();
        let _rebound = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
    }

    #[test]
    fn ipv6_endpoint_is_unambiguous_in_memory() {
        let config = sysproxy::SystemProxy::isolated();
        config.set_proxy("::1", 12001).unwrap();
        assert_eq!(
            config.read_current().unwrap().server,
            "http=[::1]:12001;https=[::1]:12001"
        );
        config.restore().unwrap();
        assert!(!config.read_current().unwrap().enabled);
    }

    #[test]
    fn one_hot_session_does_not_postpone_ui_batches_forever() {
        let (_tmp, svc, _) = fixture();
        let (tx, rx) = std::sync::mpsc::channel();
        svc.proxy.set_on_batch(move |batch| {
            let _ = tx.send(batch);
        });
        let mut summary = CaptureRequest {
            id: "active".to_string(),
            ..Default::default()
        }
        .to_summary();
        let start = Instant::now();
        let batch = loop {
            summary.response_size += 1;
            svc.proxy.enqueue_summary(summary.clone());
            if let Ok(batch) = rx.recv_timeout(Duration::from_millis(5)) {
                break batch;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
        };
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].id, "active");
        assert!(batch[0].response_size > 0);
    }
}
