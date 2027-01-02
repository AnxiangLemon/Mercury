mod body;
mod health;
mod monitor;
mod prefix;
pub(crate) mod session;
mod sse;
mod trust;
use body::{CapturedBody, Prepared, Sample};
use prefix::looks_like_http_method;
pub mod upstream;
pub mod ws;
mod ws_writer;

use crate::breakpoints::{BreakpointHub, PausedFlow};
use crate::cert::{global_cert_manager, init_cert_storage_dir};
use crate::process::lookup_tcp_client_process;
use crate::proxy::upstream::{TlsProfiles, UpstreamPool};
use crate::redir::sni::{ClientHelloInfo, extract_http_host};
use crate::rules::trace::{BodyResult, Phase, PhaseTrace, RuleTrace};
use crate::rules::{CompiledEdit, RequestRuleOutcome, edit_body, plan_request, plan_response};
use crate::settings::{
    ActiveSettings, SniffSettings, compile_settings, load_settings, save_settings, strip_port,
};
use crate::storage::search::{SearchQuery, SearchResult, search_captures};
use crate::storage::{CaptureStore, StreamProgress};
use crate::sysproxy::SystemProxy;
use crate::types::{
    CapturePage, CapturePartChunk, CaptureRequest, CaptureStatus, CaptureSummary,
    DEFAULT_PROXY_PORT, DissectPatch, MAX_CAPTURE_STORE_BYTES, content_category,
    encode_body_preview, is_binary_body, status_class,
};
use bytes::Bytes;
use chrono::Utc;
use http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri, Version,
};
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::body::{Body, Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use mercury_core::Context;
use parking_lot::{Mutex, RwLock};
use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

type ProxyBody = BoxBody<Bytes, std::io::Error>;

/// Threshold above which non-intercepted responses stream directly chunk-by-chunk (1 MiB).
const STREAM_DIRECT_THRESHOLD: u64 = 1 << 20;
/// Maximum bytes buffered for capture storage during real-time streaming (16 MiB).
const MAX_STREAM_CAPTURE_BYTES: usize = 16 << 20;

fn full_body(bytes: impl Into<Bytes>) -> ProxyBody {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed()
}

fn error_response(status: StatusCode, message: impl Into<Bytes>) -> Response<ProxyBody> {
    let mut response = Response::new(full_body(message));
    *response.status_mut() = status;
    response
}

/// Original destination & owning client process resolved by WinDivert transparent redirection.
#[derive(Debug, Clone)]
pub struct TransparentTarget {
    pub orig_ip: IpAddr,
    pub orig_port: u16,
    pub pid: u32,
    pub app_name: String,
}

type BatchCallback = Arc<dyn Fn(Vec<CaptureSummary>) + Send + Sync>;
type WarnCallback = Arc<dyn Fn(String) + Send + Sync>;
type DrainingCallback = Arc<dyn Fn() -> bool + Send + Sync>;
pub(crate) type ShutdownTask = (
    Option<tokio::runtime::Handle>,
    Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>,
);

#[derive(Default)]
struct LastRequest {
    description: String,
    latest_at: Option<chrono::DateTime<Utc>>,
}

pub struct CaptureManager {
    ctx: Context,
    pub store: Arc<CaptureStore>,
    pub breakpoints: Arc<BreakpointHub>,
    pub upstream_pool: Arc<UpstreamPool>,
    sysproxy: Arc<SystemProxy>,
    body_budget: body::Budget,
    ws_budget: Arc<tokio::sync::Semaphore>,
    store_writer: Arc<tokio::sync::Mutex<()>>,
    settings: RwLock<Arc<ActiveSettings>>,
    settings_writer: Mutex<()>,
    auto_pinned_hosts: RwLock<HashSet<String>>,
    host: RwLock<String>,
    port: AtomicU16,
    running: AtomicBool,
    transparent: AtomicBool,
    mitm_enabled: AtomicBool,
    request_count: AtomicU64,
    monitor: Arc<monitor::Counters>,
    last_request: RwLock<LastRequest>,
    session: Mutex<Option<session::Session>>,
    start_gate: tokio::sync::Mutex<()>,
    stop_epoch: AtomicU64,
    isolated: bool,
    search_cancel: Mutex<Option<CancellationToken>>,
    runtime_handle: Mutex<Option<tokio::runtime::Handle>>,
    batch_wake: std::sync::mpsc::SyncSender<()>,
    summaries: Arc<Mutex<BTreeMap<String, CaptureSummary>>>,
    on_batch: Mutex<Option<BatchCallback>>,
    on_warn: Mutex<Option<WarnCallback>>,
    external_draining: Mutex<Option<DrainingCallback>>,
}

impl CaptureManager {
    pub fn new(ctx: Context) -> Arc<Self> {
        // Bind Root CA storage to Mercury Rust's own isolated data directory
        init_cert_storage_dir(&ctx.data_dir);
        let sysproxy = SystemProxy::for_data_dir(&ctx.data_dir);
        Self::with_system_proxy(ctx, sysproxy, false)
    }

    pub fn isolated(ctx: Context) -> Arc<Self> {
        Self::with_system_proxy(ctx, SystemProxy::isolated(), true)
    }

    fn with_system_proxy(ctx: Context, sysproxy: SystemProxy, isolated: bool) -> Arc<Self> {
        let store = CaptureStore::open(ctx.clone());
        let active = load_settings(&ctx).unwrap_or_default();
        Self::from_parts(ctx, sysproxy, isolated, store, active)
    }

    /// A private listener has its own store, lifecycle, connection pool and callbacks.
    /// It never borrows the OS proxy journal or subscribes to automatic dissection.
    pub(crate) fn temporary(
        &self,
        id: &str,
        limits: crate::storage::temporary::TaskLimits,
    ) -> Result<Arc<Self>, String> {
        let ctx = Context::new(self.ctx.data_dir.join("temporary-jobs").join(id));
        let store = CaptureStore::temporary(ctx.clone(), limits);
        let mut settings = self.settings();
        settings.rules_enabled = false;
        settings.rules.clear();
        Ok(Self::from_parts(
            ctx,
            SystemProxy::isolated(),
            self.isolated,
            store,
            compile_settings(settings)?,
        ))
    }

    fn from_parts(
        ctx: Context,
        sysproxy: SystemProxy,
        isolated: bool,
        store: CaptureStore,
        mut active: ActiveSettings,
    ) -> Arc<Self> {
        let store = Arc::new(store);
        let breakpoints = Arc::new(BreakpointHub::new());
        let profiles = TlsProfiles::for_capture(isolated, &active.settings.ssl.upstream_ca_pem)
            .unwrap_or_else(|err| {
                // An expired local CA must not reset unrelated host or proxy rules.
                active.settings.ssl.upstream_ca_pem.clear();
                ctx.emit(
                    "sniff-capture-warn",
                    serde_json::json!(format!("未加载附加上游 CA，{err}")),
                );
                TlsProfiles::for_capture(isolated, "").expect("ring TLS defaults")
            });
        let upstream_pool = Arc::new(UpstreamPool::from_profiles(profiles));
        let (batch_wake, batch_rx) = std::sync::mpsc::sync_channel(1);
        let summaries = Arc::new(Mutex::new(BTreeMap::new()));

        let mgr = Arc::new(Self {
            ctx,
            store,
            breakpoints,
            upstream_pool,
            sysproxy: Arc::new(sysproxy),
            body_budget: body::Budget::default(),
            ws_budget: Arc::new(tokio::sync::Semaphore::new(ws_writer::QUEUE_BYTES)),
            store_writer: Arc::default(),
            settings: RwLock::new(Arc::new(active)),
            settings_writer: Mutex::new(()),
            auto_pinned_hosts: RwLock::new(HashSet::new()),
            host: RwLock::new("127.0.0.1".into()),
            port: AtomicU16::new(DEFAULT_PROXY_PORT),
            running: AtomicBool::new(false),
            transparent: AtomicBool::new(false),
            mitm_enabled: AtomicBool::new(true),
            request_count: AtomicU64::new(0),
            monitor: Arc::default(),
            last_request: RwLock::default(),
            session: Mutex::new(None),
            start_gate: tokio::sync::Mutex::new(()),
            stop_epoch: AtomicU64::new(0),
            isolated,
            search_cancel: Mutex::new(None),
            runtime_handle: Mutex::new(tokio::runtime::Handle::try_current().ok()),
            batch_wake,
            summaries: summaries.clone(),
            on_batch: Mutex::new(None),
            on_warn: Mutex::new(None),
            external_draining: Mutex::new(None),
        });

        // A task is queried explicitly. Do not queue its URLs or start a batch publisher.
        if mgr.store.is_temporary() {
            return mgr;
        }

        // Clean up any stale local proxy left over from a previous unexpected exit
        if let Err(err) = mgr.sysproxy.recover_stale() {
            mgr.ctx.emit("sniff-capture-warn", serde_json::json!(err));
        }

        // Background 50ms throttled batch flusher on a lightweight OS thread
        let weak = Arc::downgrade(&mgr);
        let _ = std::thread::Builder::new()
            .name("sniff-batch-flush".into())
            .spawn(move || {
                while batch_rx.recv().is_ok() {
                    // The deadline is measured from the first update, never reset by a hot SSE.
                    let deadline = Instant::now() + Duration::from_millis(50);
                    while summaries.lock().len() < 64 && Instant::now() < deadline {
                        if batch_rx
                            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                            .is_err()
                        {
                            break;
                        }
                    }
                    let Some(mgr) = weak.upgrade() else { break };
                    let pending = std::mem::take(&mut *summaries.lock());
                    let mut batch: Vec<_> = pending.into_values().collect();
                    batch.sort_by_key(|s| s.seq);
                    mgr.emit_batch(batch);
                }
            });

        mgr
    }

    pub fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
        self.runtime_handle
            .lock()
            .clone()
            .or_else(|| tokio::runtime::Handle::try_current().ok())
    }

    pub fn set_on_batch(&self, cb: impl Fn(Vec<CaptureSummary>) + Send + Sync + 'static) {
        *self.on_batch.lock() = Some(Arc::new(cb));
    }

    pub fn set_on_warn(&self, cb: impl Fn(String) + Send + Sync + 'static) {
        *self.on_warn.lock() = Some(Arc::new(cb));
    }

    pub(crate) fn set_external_draining(&self, cb: impl Fn() -> bool + Send + Sync + 'static) {
        *self.external_draining.lock() = Some(Arc::new(cb));
    }

    pub(super) fn has_draining_work(&self, session: Option<&session::Session>) -> bool {
        session.is_some_and(session::Session::draining)
            || self
                .external_draining
                .lock()
                .as_ref()
                .is_some_and(|check| check())
    }

    fn emit_batch(&self, batch: Vec<CaptureSummary>) {
        if batch.is_empty() {
            return;
        }
        let callback = self.on_batch.lock().clone();
        if let Some(cb) = callback {
            cb(batch);
        }
    }

    pub fn emit_warn(&self, msg: impl Into<String>) {
        let msg = msg.into();
        if msg.is_empty() {
            return;
        }
        let callback = self.on_warn.lock().clone();
        if let Some(cb) = callback {
            cb(msg);
        }
    }

    pub fn enqueue_summary(&self, summary: CaptureSummary) {
        if self.store.is_temporary() {
            return;
        }
        let mut pending = self.summaries.lock();
        // UI notifications are best effort. CaptureStore remains the source of truth.
        if pending.len() >= 1024 && !pending.contains_key(&summary.id) {
            pending.pop_first();
        }
        // A late callback must not displace a newer committed row in this batch.
        if pending
            .get(&summary.id)
            .is_some_and(|old| old.revision > summary.revision)
        {
            return;
        }
        pending.insert(summary.id.clone(), summary);
        drop(pending);
        let _ = self.batch_wake.try_send(());
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn mitm_enabled(&self) -> bool {
        self.mitm_enabled.load(Ordering::Relaxed)
    }

    pub fn started_transparent(&self) -> bool {
        self.transparent.load(Ordering::Relaxed)
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    pub fn host(&self) -> String {
        self.host.read().clone()
    }

    fn connect_host(host: &str) -> &str {
        match host {
            "0.0.0.0" => "127.0.0.1",
            "::" => "::1",
            other => other,
        }
    }

    pub(crate) fn local_endpoint(&self) -> String {
        upstream::format_host_port(Self::connect_host(&self.host()), self.port())
    }

    pub fn listen_addr(&self) -> String {
        upstream::format_host_port(&self.host(), self.port())
    }

    pub fn settings(&self) -> SniffSettings {
        self.settings.read().settings.clone()
    }

    pub fn active_settings(&self) -> Arc<ActiveSettings> {
        self.settings.read().clone()
    }

    pub fn save_settings(&self, s: SniffSettings) -> Result<SniffSettings, String> {
        self.update_settings(|| s)
    }

    fn update_settings(
        &self,
        change: impl FnOnce() -> SniffSettings,
    ) -> Result<SniffSettings, String> {
        // Read-modify-write operations must see the most recent CA selection.
        // Do not call breakpoint callbacks while holding the writer.
        let saved = {
            let _writer = self.settings_writer.lock();
            let compiled = compile_settings(change())?;
            let saved = compiled.settings.clone();
            let profiles = (self.active_settings().settings.ssl.upstream_ca_pem
                != saved.ssl.upstream_ca_pem)
                .then(|| TlsProfiles::for_capture(self.isolated, &saved.ssl.upstream_ca_pem))
                .transpose()?;
            save_settings(&self.ctx, &saved)?;
            let mut settings = self.settings.write();
            self.upstream_pool
                .reconfigure(&settings, &compiled, self.port(), profiles);
            *settings = Arc::new(compiled);
            saved
        };
        if !saved.rules_enabled {
            self.breakpoints.release_all();
        }
        if !saved.ssl.auto_bypass_pinning {
            self.auto_pinned_hosts.write().clear();
        }
        Ok(saved)
    }

    pub fn bypass_host(&self, host: &str) -> Result<SniffSettings, String> {
        if host.trim().is_empty() {
            return Err("主机为空".into());
        }
        self.update_settings(|| self.settings().bypass_host(host))
    }

    fn is_auto_pinned(&self, host: &str) -> bool {
        let clean = strip_port(host);
        self.auto_pinned_hosts.read().contains(&clean)
    }

    // Check both the CONNECT authority and, when available, the server name.
    // The task's narrower host choice must also apply before any TLS inspection.
    fn allows_decryption(&self, settings: &ActiveSettings, host: &str) -> bool {
        self.store.accepts_host(host) && settings.should_decrypt(host) && !self.is_auto_pinned(host)
    }

    fn mark_auto_pinned(&self, host: &str) {
        let clean = strip_port(host);
        if !clean.is_empty() {
            let mut set = self.auto_pinned_hosts.write();
            if set.len() > 2048 {
                set.clear();
            }
            set.insert(clean);
        }
    }

    pub async fn start(
        self: &Arc<Self>,
        host: &str,
        port: u16,
        enable_mitm: bool,
        transparent: bool,
    ) -> Result<String, String> {
        let epoch = self.stop_epoch.load(Ordering::Acquire);
        let _start = self.start_gate.lock().await;
        if self.isolated && enable_mitm {
            return Err("隔离实例不使用系统根证书".into());
        }
        let port = if port == 0 { DEFAULT_PROXY_PORT } else { port };
        let host = if host.trim().is_empty() {
            "127.0.0.1"
        } else {
            host.trim()
        };

        if self.is_running() {
            return Ok(format!("嗅探服务已在 {} 运行", self.listen_addr()));
        }

        let previous = self.session.lock().clone();
        if let Some(previous) = previous {
            previous.drain().await?;
        }
        if enable_mitm {
            let cm = global_cert_manager()?;
            let status = cm.status();
            if !status.installed {
                return Err(format!(
                    "HTTPS 解密需要先安装并信任「{}」（Sniff → 代理设置 → 安装根证书）",
                    status.common_name
                ));
            }
        }

        let bind_addr = upstream::format_host_port(host, port);
        if self.isolated && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) {
            return Err("隔离实例仅支持回环地址".into());
        }
        let listener = TcpListener::bind(&bind_addr)
            .await
            .map_err(|e| format!("绑定代理端口 {bind_addr} 失败: {e}"))?;

        // Refresh the system trust view on each real start, including after
        // the user installed a development CA while the GUI was open.
        if !self.isolated {
            let mgr = self.clone();
            tokio::task::spawn_blocking(move || {
                let _writer = mgr.settings_writer.lock();
                let active = mgr.active_settings();
                let profiles =
                    TlsProfiles::for_capture(false, &active.settings.ssl.upstream_ca_pem)?;
                mgr.upstream_pool.reset(Some(profiles));
                Ok::<_, String>(())
            })
            .await
            .map_err(|e| format!("刷新上游信任根失败: {e}"))??;
        }

        let mut active = self.session.lock();
        if epoch != self.stop_epoch.load(Ordering::Acquire) {
            return Err("代理启动已取消".into());
        }
        self.auto_pinned_hosts.write().clear();
        self.upstream_pool.clear();
        *self.host.write() = host.to_owned();
        self.port.store(port, Ordering::Relaxed);
        self.mitm_enabled.store(enable_mitm, Ordering::Relaxed);
        self.transparent.store(transparent, Ordering::Relaxed);

        if !transparent {
            let proxy_host = Self::connect_host(host);
            if let Err(e) = self.sysproxy.set_proxy(proxy_host, port) {
                return Err(format!("设置系统代理失败: {e}"));
            }
        }

        self.reset_request_stats();
        let session = session::Session::default();
        *active = Some(session.clone());
        *self.runtime_handle.lock() = tokio::runtime::Handle::try_current().ok();
        self.running.store(true, Ordering::Relaxed);

        let mgr = self.clone();
        session.spawn(async move {
            loop {
                let accepted = if let Some(quota) = mgr.store.task_quota() {
                    tokio::select! {
                        biased;
                        _ = quota.wait() => break,
                        accepted = listener.accept() => accepted,
                    }
                } else {
                    listener.accept().await
                };
                match accepted {
                    Ok((stream, peer_addr)) => {
                        let _ = stream.set_nodelay(true);
                        let mgr_conn = mgr.clone();
                        session::spawn(async move {
                            mgr_conn.handle_client_connection(stream, peer_addr).await;
                        });
                    }
                    Err(e) => {
                        mgr.emit_warn(format!("代理接受连接异常: {e}"));
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        });

        let mode = if transparent {
            "透明代理服务"
        } else {
            "HTTP 代理"
        };
        let lan_note = if host == "0.0.0.0" || host == "::" {
            "（已开放局域网）"
        } else {
            ""
        };
        let mitm_note = if enable_mitm {
            "，HTTPS 解密已启用"
        } else {
            "，HTTPS 为隧道模式（不解密）"
        };
        Ok(format!("{mode}已启动: {bind_addr}{lan_note}{mitm_note}"))
    }

    pub fn stop(&self) -> Result<String, String> {
        self.begin_stop(None).0
    }

    // Desktop close/exit callbacks are synchronous. Let the application's
    // worker runtime finish queued writes before it is torn down.
    pub(crate) fn stop_for_shutdown(&self) {
        self.stop_for_shutdown_with(None);
    }

    pub(crate) fn stop_for_shutdown_with(&self, extra: Option<ShutdownTask>) {
        use tokio::runtime::{Handle, RuntimeFlavor};
        let (result, previous) = self.begin_stop(None);
        if let Err(err) = result {
            self.emit_warn(err);
        }
        let (extra_rt, extra_drain) = match extra {
            Some((rt, fut)) => (rt, Some(fut)),
            None => (None, None),
        };
        if previous.is_none() && extra_drain.is_none() {
            return;
        }
        let Some(runtime) = self.runtime_handle().or(extra_rt) else {
            return;
        };
        // A synchronous caller cannot pump its own single-thread executor.
        // Async owners of that executor use stop_and_wait().
        if !matches!(runtime.runtime_flavor(), RuntimeFlavor::MultiThread) {
            return;
        }
        let (done, wait) = std::sync::mpsc::sync_channel(1);
        runtime.spawn(async move {
            let (proxy_res, extra_res) = tokio::join!(
                async {
                    match previous {
                        Some(run) => run.drain().await,
                        None => Ok(()),
                    }
                },
                async {
                    match extra_drain {
                        Some(fut) => fut.await,
                        None => Ok(()),
                    }
                },
            );
            let _ = done.send(proxy_res.and(extra_res));
        });
        let finish = || wait.recv_timeout(std::time::Duration::from_secs(6));
        let drained = match Handle::try_current() {
            Ok(h) if matches!(h.runtime_flavor(), RuntimeFlavor::MultiThread) => {
                tokio::task::block_in_place(finish)
            }
            _ => finish(),
        };
        match drained {
            Ok(Ok(())) => {}
            Ok(Err(err)) => self.emit_warn(err),
            Err(_) => self.emit_warn("关闭时未能确认抓包记录已写入"),
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.stop_epoch.load(Ordering::Acquire)
    }

    pub(crate) fn rollback_start(&self, epoch: u64) {
        if let Err(error) = self.begin_stop(Some(epoch)).0
            && self.epoch() == epoch.wrapping_add(1)
        {
            self.emit_warn(error);
        }
    }

    fn begin_stop(
        &self,
        expected: Option<u64>,
    ) -> (Result<String, String>, Option<session::Session>) {
        let active = self.session.lock();
        if expected.is_some_and(|epoch| self.epoch() != epoch) {
            return (Err("代理会话已变更".to_owned()), None);
        }
        let previous = active.clone();
        self.stop_epoch.fetch_add(1, Ordering::Release);
        let running = self.running.swap(false, Ordering::AcqRel);
        self.transparent.store(false, Ordering::Relaxed);
        if let Some(run) = active.as_ref() {
            run.stop();
        }
        self.upstream_pool.clear();
        self.auto_pinned_hosts.write().clear();
        let restored = self.sysproxy.restore();
        drop(active);
        self.breakpoints.release_all();
        let result = restored
            .map(|_| {
                if running {
                    "嗅探服务已停止"
                } else {
                    "嗅探服务未运行"
                }
                .to_owned()
            })
            .map_err(|e| format!("恢复系统代理失败: {e}"));
        (result, previous)
    }

    pub async fn stop_and_wait(&self) -> Result<String, String> {
        self.stop_epoch_and_wait(None).await
    }

    /// The quota is committed before the last response is written to the
    /// client. The job's supervisor bounds this grace period for long streams.
    pub(crate) async fn finish_task_responses(&self) {
        let session = self.session.lock().clone();
        if let Some(run) = session {
            run.finish_responses().await;
        }
    }

    pub(crate) async fn wait_until_stopped(&self) -> Result<(), String> {
        let previous = self.session.lock().clone();
        if self.is_running() {
            return Err("请先停止抓包再导入会话".into());
        }
        if let Some(run) = previous {
            run.drain().await?;
        }
        Ok(())
    }

    pub(crate) async fn stop_epoch_and_wait(
        &self,
        expected: Option<u64>,
    ) -> Result<String, String> {
        let (result, previous) = self.begin_stop(expected);
        if let Some(run) = previous {
            run.drain().await?;
        }
        result
    }

    pub fn restore_system_proxy_for_transparent(&self) -> Result<(), String> {
        self.set_system_proxy_for_session(self.epoch(), false)
    }

    pub fn enable_system_proxy(&self) -> Result<(), String> {
        self.set_system_proxy_for_session(self.epoch(), true)
    }

    pub(crate) fn set_system_proxy_for_session(
        &self,
        epoch: u64,
        enable: bool,
    ) -> Result<(), String> {
        let _active = self.session.lock();
        if self.epoch() != epoch || !self.is_running() {
            return Err("代理会话已停止或变更".to_owned());
        }
        if !enable {
            return self.sysproxy.restore();
        }
        let host = self.host();
        let proxy_host = Self::connect_host(&host);
        self.sysproxy.set_proxy(proxy_host, self.port())
    }

    pub(crate) fn retry_system_proxy_restore(&self) -> Result<(), String> {
        let _active = self.session.lock();
        if self.is_running() {
            return Err("请先停止抓包再恢复系统代理".into());
        }
        self.sysproxy.retry_restore()
    }

    pub fn status(&self) -> CaptureStatus {
        let sys = self.sysproxy.status();
        let running = self.is_running();
        let host = self.host();
        // A stop timeout only ends the caller's wait. Finalizers can still
        // commit data, so a stopped listener need not imply a final snapshot.
        let session = self.session.lock().clone();
        let draining = !running && self.has_draining_work(session.as_ref());
        let (request_count, last_request) = {
            let last = self.last_request.read();
            (
                self.request_count.load(Ordering::Relaxed),
                last.description.clone(),
            )
        };
        CaptureStatus {
            revision: self.store.revision(),
            draining,
            running,
            port: self.port(),
            mitm_enabled: self.mitm_enabled(),
            request_count,
            last_request,
            system_proxy_enabled: running && sys.state == "active",
            system_proxy_server: sys.server,
            system_proxy_state: sys.state.to_owned(),
            system_proxy_message: sys.message,
            transparent_mode: running && self.started_transparent(),
            win_http_sync_limited: running && self.sysproxy.winhttp_sync_failed(),
            host: host.clone(),
            listen_addr: host,
            store_bytes: self.store.store_bytes(),
            store_limit: MAX_CAPTURE_STORE_BYTES,
            store_full: self.store.store_full(),
            persist_bodies: self.store.persist_bodies(),
        }
    }

    pub fn diagnose_https_proxy(&self) -> String {
        let sys = self.sysproxy.status();
        if !self.is_running() {
            return if sys.message.is_empty() {
                "× 代理未运行".into()
            } else {
                format!("× 代理未运行 · ! {}", sys.message)
            };
        }
        let mut results = Vec::new();
        let port = self.port();
        results.push(format!("OK 代理 :{port}"));

        match sys.state {
            "active" => results.push(format!("OK 系统代理 {}", sys.server)),
            "inactive" if self.started_transparent() => {
                results.push("OK 透明直连模式（不修改系统代理）".into());
            }
            "inactive" => results.push("i 未接管系统代理".into()),
            _ => results.push(format!("! {}", sys.message)),
        }

        if self.mitm_enabled() {
            match global_cert_manager() {
                Err(e) => results.push(format!("× 证书: {e}")),
                Ok(cm) => {
                    let st = cm.status();
                    let short_fp = &st.thumbprint[..st.thumbprint.len().min(10)];
                    if !st.exists {
                        results.push("× 根证书未生成".into());
                    } else if !st.installed {
                        results.push(format!("× 根证书未信任 ({short_fp}…)"));
                    } else {
                        results.push(format!("OK 根证书已信任 ({short_fp}…)"));
                    }
                }
            }
        } else {
            results.push("i SSL 解密关闭".into());
        }

        let pinned_cnt = self.auto_pinned_hosts.read().len();
        if pinned_cnt > 0 {
            results.push(format!("i 已自动透传 {pinned_cnt} 个 Pinning 域名"));
        }

        if sys.state == "active" && self.sysproxy.pac_enabled() == Some(true) {
            results.push("! 系统已配置 PAC 自动脚本，可能优先于本地代理生效".into());
        }

        if sys.state == "active"
            && let Ok(out) = self.sysproxy.show_winhttp_proxy()
            && out.contains("Direct access")
        {
            results.push("i WinHTTP 直连（命令行程序建议用透明抓包）".into());
        }

        let count = self.request_count.load(Ordering::Relaxed);
        if count == 0 {
            results.push("! 暂无请求".into());
        } else {
            results.push(format!("OK 已捕获 {count} 条"));
        }

        results.join(" · ")
    }

    pub fn search(&self, query: &SearchQuery) -> Result<SearchResult, String> {
        let cancel = CancellationToken::new();
        {
            let mut guard = self.search_cancel.lock();
            if let Some(prev) = guard.replace(cancel.clone()) {
                prev.cancel();
            }
        }
        search_captures(&self.store, query, &cancel)
    }

    pub fn cancel_search(&self) {
        if let Some(prev) = self.search_cancel.lock().take() {
            prev.cancel();
        }
    }

    pub fn get_captures(&self) -> Vec<CaptureSummary> {
        self.store.list_summaries()
    }

    pub fn get_page(&self, before: i64, limit: usize, host: &str) -> CapturePage {
        self.store.get_page(before, limit, host)
    }

    pub fn get_summary(&self, id: &str) -> Result<CaptureSummary, String> {
        self.store.get_summary(id)
    }

    pub fn get_detail(&self, id: &str) -> Result<CaptureRequest, String> {
        self.store.get_detail(id)
    }

    pub fn get_part_chunk(
        &self,
        id: &str,
        part: &str,
        index: usize,
        offset: i64,
        limit: usize,
    ) -> Result<CapturePartChunk, String> {
        self.store.get_part_chunk(id, part, index, offset, limit)
    }

    pub fn delete_capture(&self, id: &str) -> bool {
        self.store.delete(id)
    }

    pub fn clear_captures(&self) -> Result<(), String> {
        self.auto_pinned_hosts.write().clear();
        self.store.clear()
    }

    pub fn patch_dissect(&self, id: &str, patch: DissectPatch) -> bool {
        if let Some(summary) = self.store.patch_dissect(id, patch) {
            self.enqueue_summary(summary);
            true
        } else {
            false
        }
    }

    pub fn export_har(&self, path: &Path, redacted: bool) -> Result<usize, String> {
        crate::storage::har::write_har_to_file(&self.store, path, redacted)
    }

    pub fn list_breakpoints(&self) -> Vec<PausedFlow> {
        self.breakpoints.list()
    }

    pub fn resolve_breakpoint(
        &self,
        id: &str,
        abort: bool,
        modified: bool,
        edited: PausedFlow,
    ) -> Result<(), String> {
        let opt = if modified { Some(edited) } else { None };
        self.breakpoints.resolve(id, abort, opt)
    }

    pub fn release_breakpoints(&self) {
        self.breakpoints.release_all();
    }

    // ── Direct Transparent TCP Connection Entry (Zero Shim Hop) ─────────────

    /// Handle a raw TCP stream redirected by WinDivert (or a direct transparent redirector)
    /// without going through an extra HTTP CONNECT loopback hop.
    pub async fn handle_transparent_connection(
        self: Arc<Self>,
        stream: TcpStream,
        peer_addr: SocketAddr,
        nat_target: Option<TransparentTarget>,
    ) {
        let mut stream = self.monitor.connect(stream);
        let (peek_buf, hello) = match prefix::read_prefix(&mut stream).await {
            Ok(value) => value,
            Err(e) => {
                self.emit_warn(e);
                return;
            }
        };

        let app_name = nat_target
            .as_ref()
            .map(|t| t.app_name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                let port = stream.socket.local_addr().map(|a| a.port()).unwrap_or(0);
                lookup_tcp_client_process(peer_addr, port).1
            });

        let orig_host = nat_target.as_ref().map(|t| t.orig_ip.to_string());
        let orig_port = nat_target.as_ref().map(|t| t.orig_port);

        let prefixed = PrefixedStream::new(peek_buf.clone(), stream);

        if let Some(hello) = hello {
            let fallback_host = orig_host.unwrap_or_else(|| "localhost".into());
            let target_port = orig_port.unwrap_or(443);
            self.serve_mitm_or_tunnel_stream(
                prefixed,
                hello,
                fallback_host,
                target_port,
                peer_addr,
                app_name,
            )
            .await;
        } else if peek_buf.starts_with(b"CONNECT ") {
            // Also support Proxifier / explicit HTTP CONNECT clients pointed at the transparent port
            let io = TokioIo::new(prefixed);
            let mgr = self.clone();
            let svc = service_fn(move |req: Request<Incoming>| {
                let mgr = mgr.clone();
                let app = app_name.clone();
                async move { Ok::<_, hyper::Error>(mgr.handle_proxy_request(req, peer_addr, app).await) }
            });
            let mut builder = hyper::server::conn::http1::Builder::new();
            builder.preserve_header_case(true);
            builder.title_case_headers(false);
            let _ = builder.serve_connection(io, svc).with_upgrades().await;
        } else if looks_like_http_method(&peek_buf) {
            let default_port = orig_port.unwrap_or(80);
            let (target_host, target_port) = match extract_http_host(&peek_buf) {
                Some(h) => split_authority(&h, default_port),
                None => (
                    orig_host.unwrap_or_else(|| "localhost".into()),
                    default_port,
                ),
            };
            let default_origin = DefaultOrigin {
                scheme: "http".into(),
                host: target_host,
                port: target_port,
            };
            let mgr_inner = self.clone();
            let svc = service_fn(move |inner_req: Request<Incoming>| {
                let mgr_req = mgr_inner.clone();
                let origin = default_origin.clone();
                let app = app_name.clone();
                async move {
                    Ok::<_, hyper::Error>(
                        mgr_req
                            .proxy_http_request(inner_req, Some(origin), peer_addr, app)
                            .await,
                    )
                }
            });
            let mut h1 = hyper::server::conn::http1::Builder::new();
            h1.preserve_header_case(true);
            let _ = h1
                .serve_connection(TokioIo::new(prefixed), svc)
                .with_upgrades()
                .await;
        } else if let (Some(raw_host), Some(raw_port)) = (orig_host, orig_port) {
            // Non-HTTP raw TCP protocol over transparent port: splice transparently
            let cur_settings = self.active_settings();
            let up = cur_settings.upstream_for(&raw_host, self.port()).cloned();
            if let Ok((mut up_stream, _)) = self
                .upstream_pool
                .dial_tcp(&raw_host, raw_port, up.as_ref())
                .await
            {
                let mut p = prefixed;
                let _ = tokio::io::copy_bidirectional(&mut p, &mut up_stream).await;
            }
        }
    }

    // ── Explicit HTTP Proxy Connection Handling ─────────────────────────────

    async fn serve_until_quota<F: Future>(
        &self,
        connection: F,
        shutdown: impl FnOnce(Pin<&mut F>),
    ) {
        tokio::pin!(connection);
        if let Some(quota) = self.store.task_quota() {
            tokio::select! {
                biased;
                _ = quota.wait() => shutdown(connection.as_mut()),
                _ = &mut connection => return,
            }
        }
        let _ = connection.await;
    }

    // A single poll can finish a response and dispatch another request before
    // the connection driver observes the quota, especially with HTTP pipelining.
    fn task_limit_response(&self) -> Option<Response<ProxyBody>> {
        self.store
            .task_quota()?
            .full()
            .then(|| error_response(StatusCode::SERVICE_UNAVAILABLE, "Capture task completed"))
    }

    async fn handle_client_connection(self: Arc<Self>, stream: TcpStream, peer_addr: SocketAddr) {
        let (_, app_name) = lookup_tcp_client_process(peer_addr, self.port());
        let io = TokioIo::new(self.monitor.connect(stream));
        let mgr = self.clone();
        let svc = service_fn(move |req: Request<Incoming>| {
            let mgr = mgr.clone();
            let app = app_name.clone();
            async move { Ok::<_, hyper::Error>(mgr.handle_proxy_request(req, peer_addr, app).await) }
        });

        let mut builder = hyper::server::conn::http1::Builder::new();
        builder.preserve_header_case(true);
        builder.title_case_headers(false);
        let connection = builder.serve_connection(io, svc).with_upgrades();
        self.serve_until_quota(connection, |c| c.graceful_shutdown())
            .await;
    }

    async fn handle_proxy_request(
        self: Arc<Self>,
        req: Request<Incoming>,
        peer_addr: SocketAddr,
        app_name: String,
    ) -> Response<ProxyBody> {
        if req.method() == Method::CONNECT {
            return self.handle_connect(req, peer_addr, app_name).await;
        }
        self.proxy_http_request(req, None, peer_addr, app_name)
            .await
    }

    async fn handle_connect(
        self: Arc<Self>,
        req: Request<Incoming>,
        peer_addr: SocketAddr,
        app_name: String,
    ) -> Response<ProxyBody> {
        if let Some(response) = self.task_limit_response() {
            return response;
        }
        let authority = req.uri().to_string();
        let (target_host, target_port) = split_authority(&authority, 443);
        let settings = self.active_settings();
        let do_mitm = self.mitm_enabled() && self.allows_decryption(&settings, &target_host);

        if !do_mitm {
            let upstream = settings.upstream_for(&target_host, self.port()).cloned();
            let started = Instant::now();
            let (mut upstream_stream, server_ip) = match self
                .upstream_pool
                .dial_tcp(&target_host, target_port, upstream.as_ref())
                .await
            {
                Ok(v) => v,
                Err(e) => {
                    return Response::builder()
                        .status(StatusCode::BAD_GATEWAY)
                        .body(full_body(format!("Tunnel connect failed: {e}")))
                        .unwrap();
                }
            };

            let mgr = self.clone();
            let auth_clone = authority.clone();
            let host_clone = target_host.clone();
            let app_clone = app_name.clone();

            session::spawn(async move {
                let Ok(upgraded) = hyper::upgrade::on(req).await else {
                    return;
                };
                let mut client_io = TokioIo::new(upgraded);
                let (c2s, s2c) =
                    tokio::io::copy_bidirectional(&mut client_io, &mut upstream_stream)
                        .await
                        .unwrap_or((0, 0));

                let mut cap = CaptureRequest {
                    id: Uuid::new_v4().to_string(),
                    seq: mgr.store.next_seq(),
                    method: "CONNECT".into(),
                    url: format!("https://{auth_clone}"),
                    host: host_clone,
                    path: auth_clone,
                    scheme: "https".into(),
                    protocol: "HTTPS".into(),
                    http_version: "HTTP1".into(),
                    status_code: 200,
                    status_class: "2xx".into(),
                    timestamp: Utc::now(),
                    duration: started.elapsed().as_millis() as i64,
                    tunneled: true,
                    server_ip,
                    client_addr: peer_addr.to_string(),
                    app_name: app_clone,
                    request_size: c2s as usize,
                    response_size: s2c as usize,
                    total_size: (c2s + s2c) as usize,
                    ..Default::default()
                };
                cap.stored_bytes = cap.estimate_stored_bytes();
                mgr.record_capture(cap).await;
            });

            return Response::builder()
                .status(StatusCode::OK)
                .body(full_body(Bytes::new()))
                .unwrap();
        }

        // MITM mode: reply 200 and upgrade the connection, peek ClientHello to handle TLS vs plain HTTP
        let mgr = self.clone();
        let target_host_clone = target_host.clone();
        let app_clone = app_name.clone();

        session::spawn(async move {
            let Ok(upgraded) = hyper::upgrade::on(req).await else {
                return;
            };
            let mut client_io = TokioIo::new(upgraded);

            let (peek_buf, hello) = match prefix::read_prefix(&mut client_io).await {
                Ok(value) => value,
                Err(e) => {
                    mgr.emit_warn(e);
                    return;
                }
            };
            let prefixed = PrefixedStream::new(peek_buf.clone(), client_io);

            if let Some(hello) = hello {
                mgr.serve_mitm_or_tunnel_stream(
                    prefixed,
                    hello,
                    target_host_clone,
                    target_port,
                    peer_addr,
                    app_clone,
                )
                .await;
            } else if looks_like_http_method(&peek_buf) {
                let default_origin = DefaultOrigin {
                    scheme: "http".into(),
                    host: target_host_clone,
                    port: target_port,
                };
                let mgr_inner = mgr.clone();
                let svc = service_fn(move |inner_req: Request<Incoming>| {
                    let mgr_req = mgr_inner.clone();
                    let origin = default_origin.clone();
                    let app = app_clone.clone();
                    async move {
                        Ok::<_, hyper::Error>(
                            mgr_req
                                .proxy_http_request(inner_req, Some(origin), peer_addr, app)
                                .await,
                        )
                    }
                });
                let mut h1 = hyper::server::conn::http1::Builder::new();
                h1.preserve_header_case(true);
                let connection = h1
                    .serve_connection(TokioIo::new(prefixed), svc)
                    .with_upgrades();
                mgr.serve_until_quota(connection, |c| c.graceful_shutdown())
                    .await;
            } else {
                let cur_settings = mgr.active_settings();
                let up = cur_settings
                    .upstream_for(&target_host_clone, mgr.port())
                    .cloned();
                if let Ok((mut up_stream, _)) = mgr
                    .upstream_pool
                    .dial_tcp(&target_host_clone, target_port, up.as_ref())
                    .await
                {
                    let mut p = prefixed;
                    let _ = tokio::io::copy_bidirectional(&mut p, &mut up_stream).await;
                }
            }
        });

        Response::builder()
            .status(StatusCode::OK)
            .body(full_body(Bytes::new()))
            .unwrap()
    }

    /// Unified TLS MITM termination with upstream ALPN alignment, SSL exclude re-check,
    /// and SSL Pinning failure diagnostics + automatic passthrough fallback.
    async fn serve_mitm_or_tunnel_stream<S>(
        self: Arc<Self>,
        mut prefixed: PrefixedStream<S>,
        hello: ClientHelloInfo,
        fallback_host: String,
        target_port: u16,
        peer_addr: SocketAddr,
        app_name: String,
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let sni = hello.sni.unwrap_or(fallback_host);
        let client_offers_h2 = hello.alpn.iter().any(|p| p == b"h2");

        let cur_settings = self.active_settings();
        let should_mitm = self.mitm_enabled() && self.allows_decryption(&cur_settings, &sni);

        if !should_mitm {
            let up = cur_settings.upstream_for(&sni, self.port()).cloned();
            if let Ok((mut up_stream, server_ip)) = self
                .upstream_pool
                .dial_tcp(&sni, target_port, up.as_ref())
                .await
            {
                let started = Instant::now();
                let (c2s, s2c) = tokio::io::copy_bidirectional(&mut prefixed, &mut up_stream)
                    .await
                    .unwrap_or((0, 0));
                let mut cap = CaptureRequest {
                    id: Uuid::new_v4().to_string(),
                    seq: self.store.next_seq(),
                    method: "CONNECT".into(),
                    url: format!("https://{sni}:{target_port}"),
                    host: sni.clone(),
                    path: format!("{sni}:{target_port}"),
                    scheme: "https".into(),
                    protocol: "HTTPS".into(),
                    http_version: "HTTP1".into(),
                    status_code: 200,
                    status_class: "2xx".into(),
                    timestamp: Utc::now(),
                    duration: started.elapsed().as_millis() as i64,
                    tunneled: true,
                    server_ip,
                    client_addr: peer_addr.to_string(),
                    app_name,
                    request_size: c2s as usize,
                    response_size: s2c as usize,
                    total_size: (c2s + s2c) as usize,
                    ..Default::default()
                };
                cap.stored_bytes = cap.estimate_stored_bytes();
                self.record_capture(cap).await;
            }
            return;
        }

        let Ok(cm) = global_cert_manager() else {
            return;
        };

        // Pre-probe & warm upstream ALPN so we never offer `h2` when upstream only speaks `http/1.1`
        let up_proxy = cur_settings.upstream_for(&sni, self.port()).cloned();
        let allow_h2 = if client_offers_h2 {
            self.upstream_pool
                .probe_https_alpn(&sni, target_port, up_proxy.as_ref(), true)
                .await
                .unwrap_or_else(|e| {
                    if self
                        .upstream_pool
                        .should_warn_probe(&sni, target_port, up_proxy.as_ref())
                    {
                        let endpoint = upstream::format_host_port(&sni, target_port);
                        self.emit_warn(format!(
                            "上游 {endpoint} ALPN 探测失败，尝试 HTTP/1.1（{e}）"
                        ));
                    }
                    false
                })
        } else {
            false
        };

        let Ok(server_cfg) = cm.server_config_for_host(&sni, allow_h2) else {
            return;
        };
        let handshake_started = Instant::now();
        let acceptor = TlsAcceptor::from(server_cfg);
        let tls_stream = match acceptor.accept(prefixed).await {
            Ok(s) => s,
            Err(tls_err) => {
                self.record_tls_handshake_failure(
                    &sni,
                    target_port,
                    &tls_err,
                    handshake_started.elapsed().as_millis() as i64,
                    peer_addr,
                    app_name,
                    &cur_settings,
                    &cm,
                )
                .await;
                return;
            }
        };

        let default_origin = DefaultOrigin {
            scheme: "https".into(),
            host: sni,
            port: target_port,
        };
        let mgr_inner = self.clone();
        let svc = service_fn(move |inner_req: Request<Incoming>| {
            let mgr_req = mgr_inner.clone();
            let origin = default_origin.clone();
            let app = app_name.clone();
            async move {
                Ok::<_, hyper::Error>(
                    mgr_req
                        .proxy_http_request(inner_req, Some(origin), peer_addr, app)
                        .await,
                )
            }
        });

        let mut auto = AutoServerBuilder::new(session::SessionExecutor);
        auto.http1().preserve_header_case(true);
        let connection = auto.serve_connection_with_upgrades(TokioIo::new(tls_stream), svc);
        self.serve_until_quota(connection, |c| c.graceful_shutdown())
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_tls_handshake_failure(
        self: &Arc<Self>,
        sni: &str,
        target_port: u16,
        err: &std::io::Error,
        duration_ms: i64,
        peer_addr: SocketAddr,
        app_name: String,
        settings: &ActiveSettings,
        cm: &crate::cert::CertManager,
    ) {
        let raw_msg = err.to_string();
        let lower = raw_msg.to_ascii_lowercase();
        let cert_rejection = lower.contains("certificate")
            || lower.contains("unknown ca")
            || lower.contains("unknown_ca")
            || lower.contains("bad_certificate")
            || lower.contains("access_denied")
            || lower.contains("decrypt_error")
            || lower.contains("unexpected eof")
            || lower.contains("connection reset");

        let root_installed = cm.status().installed;
        let mut detail = if !root_installed {
            format!(
                "TLS 握手失败：系统尚未信任「{}」，请在代理设置中点击「安装根证书」（{raw_msg}）",
                crate::cert::ROOT_COMMON_NAME
            )
        } else if cert_rejection && settings.settings.ssl.auto_bypass_pinning {
            self.mark_auto_pinned(sni);
            format!(
                "TLS 握手失败：客户端拒绝代理证书（疑似 SSL Pinning / 独立证书库），已自动对 {sni} 启用本轮隧道透传，客户端重连即可恢复（{raw_msg}）"
            )
        } else {
            format!("TLS 握手失败：{raw_msg}（可右键选择「不再解密此 Host」放行）")
        };
        if detail.len() > 512 {
            detail.truncate(detail.floor_char_boundary(512));
        }

        let url = if target_port == 443 {
            format!("https://{sni}")
        } else {
            format!("https://{sni}:{target_port}")
        };
        let mut cap = CaptureRequest {
            id: Uuid::new_v4().to_string(),
            seq: self.store.next_seq(),
            method: "TLS".into(),
            url,
            host: sni.to_owned(),
            path: "/ (TLS Handshake)".into(),
            scheme: "https".into(),
            protocol: "HTTPS".into(),
            http_version: "TLS".into(),
            status_code: 0,
            timestamp: Utc::now(),
            duration: duration_ms,
            error: detail,
            client_addr: peer_addr.to_string(),
            app_name,
            ..Default::default()
        };
        cap.stored_bytes = cap.estimate_stored_bytes();
        self.record_capture(cap).await;
    }

    async fn proxy_http_request(
        self: Arc<Self>,
        mut req: Request<Incoming>,
        origin: Option<DefaultOrigin>,
        peer_addr: SocketAddr,
        app_name: String,
    ) -> Response<ProxyBody> {
        if let Some(response) = self.task_limit_response() {
            return response;
        }
        let activity = self.monitor.request();
        let started = Instant::now();
        let timestamp = Utc::now();
        let http_version = if req.version() == Version::HTTP_2 {
            "HTTP2".to_owned()
        } else {
            "HTTP1".to_owned()
        };

        let is_ws_upgrade = is_websocket_upgrade(req.headers());
        let mut method_str = req.method().as_str().to_owned();
        let mut full_url = build_full_url(req.uri(), req.headers(), origin.as_ref());
        let initial_url = full_url.clone();
        let mut req_headers = header_map_to_btree(req.headers());
        let initial_host_hdr = find_header(&req_headers, "host");

        let client_upgrade = if is_ws_upgrade {
            Some(hyper::upgrade::on(&mut req))
        } else {
            None
        };

        let settings = self.active_settings();
        let original_req_headers = std::mem::take(req.headers_mut());
        let mut rule_trace = RuleTrace::new(
            settings.settings.rules_enabled,
            settings.rules.len(),
            is_ws_upgrade,
        );
        let mut edits = Vec::new();
        let outcome = if settings.settings.rules_enabled && !is_ws_upgrade {
            rule_trace.measure(Phase::Request, |trace| {
                plan_request(
                    &settings.rules,
                    &method_str,
                    &mut full_url,
                    &mut req_headers,
                    &mut edits,
                    trace,
                )
            })
        } else {
            RequestRuleOutcome::Continue { breakpoint: false }
        };
        let req_bp = matches!(outcome, RequestRuleOutcome::Continue { breakpoint: true });
        let mut upload_budget = None;
        let request_body = if is_ws_upgrade {
            Prepared::Complete(Vec::new())
        } else {
            let body = req.into_body().map_err(std::io::Error::other).boxed();
            let editing = req_bp || !edits.is_empty();
            upload_budget = body::reserve(
                &self.body_budget,
                &body,
                editing,
                original_req_headers.contains_key(http::header::CONTENT_ENCODING),
                false,
            );
            if upload_budget.is_none() {
                self.emit_warn("并发正文暂存已满，仅转发请求并记录大小");
            }
            match body::prepare(body, editing, upload_budget.is_none()).await {
                Ok(b) => b,
                Err(e) => {
                    return error_response(
                        StatusCode::BAD_REQUEST,
                        format!("Read request body failed: {e}"),
                    );
                }
            }
        };
        let (mut req_body_bytes, upload) = match request_body {
            Prepared::Complete(bytes) => (bytes, None),
            Prepared::Stream(stream) => (Vec::new(), Some(stream)),
        };
        let (mut editable_request, mut request_changed) = if req_bp || !edits.is_empty() {
            rule_trace.measure(Phase::Request, |trace| {
                self.editable_body(
                    &req_body_bytes,
                    &original_req_headers,
                    &edits,
                    upload.is_some(),
                    trace.filter(|_| matches!(outcome, RequestRuleOutcome::Continue { .. })),
                )
            })
        } else {
            (None, false)
        };
        match outcome {
            RequestRuleOutcome::Respond(short) => {
                // A local rule has no origin consuming the upload. Retain only
                // a bounded prefix while draining it for connection reuse.
                let mut size = req_body_bytes.len();
                if let Some(mut incoming) = upload {
                    let mut sample = Sample::new(upload_budget.as_ref());
                    while let Some(frame) = incoming.frame().await {
                        match frame {
                            Ok(frame) => {
                                if let Some(data) = frame.data_ref()
                                    && sample.push(data)
                                {
                                    self.emit_warn("并发正文暂存额度不足，仅保留请求前缀");
                                }
                            }
                            Err(err) => {
                                return error_response(StatusCode::BAD_REQUEST, err.to_string());
                            }
                        }
                    }
                    size = sample.total;
                    req_body_bytes = sample.bytes;
                }
                let mut request = CapturedBody::capture(req_body_bytes, &req_headers, size, false);
                if body::account_capture(&mut upload_budget, &mut request) {
                    self.emit_warn("并发正文暂存额度不足，仅保留请求前缀");
                }
                let mut resp_headers = BTreeMap::new();
                resp_headers.insert("Content-Type".into(), short.content_type.clone());
                resp_headers.insert("Content-Length".into(), short.body.len().to_string());
                let parsed = Url::parse(&full_url).ok();
                let cap = build_completed_capture(
                    self.store.next_seq(),
                    &method_str,
                    &full_url,
                    parsed.as_ref(),
                    &http_version,
                    false,
                    false,
                    req_headers,
                    request,
                    short.status as i32,
                    resp_headers,
                    CapturedBody {
                        bytes: short.body.clone(),
                        wire_size: short.body.len(),
                        ..Default::default()
                    },
                    timestamp,
                    started.elapsed().as_millis() as i64,
                    String::new(),
                    String::new(),
                    peer_addr.to_string(),
                    app_name,
                    rule_trace,
                );
                self.record_capture_for_run(cap, activity.run).await;
                let mut builder = Response::builder()
                    .status(StatusCode::from_u16(short.status).unwrap_or(StatusCode::BAD_GATEWAY));
                if let Ok(v) = HeaderValue::from_str(&short.content_type) {
                    builder = builder.header(http::header::CONTENT_TYPE, v);
                }
                return builder.body(full_body(short.body)).unwrap();
            }
            RequestRuleOutcome::Continue { .. } => {}
        }

        if req_bp {
            let decision = self
                .breakpoints
                .pause_optional(
                    "request",
                    &method_str,
                    &full_url,
                    0,
                    &req_headers,
                    editable_request.as_deref(),
                )
                .await;
            if decision.abort {
                return Response::builder()
                    .status(StatusCode::FORBIDDEN)
                    .body(full_body("Aborted at request breakpoint"))
                    .unwrap();
            }
            if let Some(edited) = decision.edited {
                method_str = edited.method.trim().to_uppercase();
                full_url = edited.url.trim().to_owned();
                req_headers = edited.headers_map();
                if editable_request.is_some()
                    && let Some(body) = edited.decoded_body()
                {
                    request_changed |= editable_request.as_ref() != Some(&body);
                    editable_request = Some(body);
                }
            }
        }
        if request_changed && let Some(data) = editable_request.take() {
            req_body_bytes = data;
            remove_header_ci(&mut req_headers, "content-encoding");
            remove_header_ci(&mut req_headers, "content-length");
            req_headers.insert("Content-Length".into(), req_body_bytes.len().to_string());
        }
        drop(editable_request);

        let parsed_url = match Url::parse(&full_url) {
            Ok(u) => u,
            Err(e) => {
                return Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(full_body(format!("Invalid URL {full_url}: {e}")))
                    .unwrap();
            }
        };

        let target_scheme = parsed_url.scheme().to_owned();
        let target_host = match parsed_url.host() {
            Some(url::Host::Domain(name)) => name.to_owned(),
            Some(url::Host::Ipv4(ip)) => ip.to_string(),
            Some(url::Host::Ipv6(ip)) => ip.to_string(),
            None => return error_response(StatusCode::BAD_REQUEST, "缺少上游主机名"),
        };
        let target_port = parsed_url
            .port_or_known_default()
            .unwrap_or(if target_scheme == "https" { 443 } else { 80 });
        let upstream_proxy = settings.upstream_for(&target_host, self.port()).cloned();

        let path_and_query = match parsed_url.query() {
            Some(q) => format!("{}?{q}", parsed_url.path()),
            None => parsed_url.path().to_owned(),
        };
        let uri: Uri = path_and_query
            .parse()
            .unwrap_or_else(|_| Uri::from_static("/"));
        let hyper_method = Method::from_bytes(method_str.as_bytes()).unwrap_or(Method::GET);

        let mut out_req_builder = Request::builder().method(hyper_method).uri(uri);
        let default_authority = match (target_scheme.as_str(), target_port) {
            ("http", 80) | ("https", 443) if target_host.contains(':') => {
                format!("[{target_host}]")
            }
            ("http", 80) | ("https", 443) => target_host.clone(),
            _ => upstream::format_host_port(&target_host, target_port),
        };
        let url_authority_changed = Url::parse(&initial_url).ok().map(|u| {
            let h = u.host_str().unwrap_or("").trim_matches(['[', ']']);
            (
                h.to_ascii_lowercase(),
                u.port_or_known_default()
                    .unwrap_or(if u.scheme() == "https" { 443 } else { 80 }),
            )
        }) != Some((target_host.to_ascii_lowercase(), target_port));
        let edited_host_hdr = find_header(&req_headers, "host");
        let host_explicitly_edited = edited_host_hdr != initial_host_hdr;
        let mut headers = wire_headers(&original_req_headers, &req_headers, is_ws_upgrade);
        for key in [
            "proxy-connection",
            "proxy-authorization",
            "content-length",
            "transfer-encoding",
        ] {
            headers.remove(key);
        }
        // When a rule remaps the target URL without overriding Host, derive Host
        // from the new target. Preserve explicit Host edits and virtual-host headers.
        if !is_ws_upgrade && url_authority_changed && !host_explicitly_edited {
            headers.remove(http::header::HOST);
            remove_header_ci(&mut req_headers, "host");
            req_headers.insert("Host".into(), default_authority.clone());
        }
        let has_custom_host = headers
            .get(http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|h| !h.trim().eq_ignore_ascii_case(&default_authority));
        if upload.is_some()
            && let Some(len) = original_req_headers.get(http::header::CONTENT_LENGTH)
        {
            headers.insert(http::header::CONTENT_LENGTH, len.clone());
        }
        if let Some(h) = out_req_builder.headers_mut() {
            *h = headers;
        }
        let allow_h2 = target_scheme == "https"
            && !is_ws_upgrade
            && http_version == "HTTP2"
            && !has_custom_host;
        let mut upload_size = req_body_bytes.len();
        let upstream = if let Some(stream) = upload {
            let sample = Arc::new(Mutex::new(Sample::new(upload_budget.as_ref())));
            let result = self
                .upstream_pool
                .send_stream_request(
                    &target_scheme,
                    &target_host,
                    target_port,
                    upstream_proxy.as_ref(),
                    allow_h2,
                    is_ws_upgrade,
                    out_req_builder,
                    Sample::wrap(stream, sample.clone()),
                )
                .await;
            let mut state = sample.lock();
            upload_size = state.total;
            req_body_bytes = state.finish();
            let exhausted = state.budget_exhausted();
            drop(state);
            if exhausted {
                self.emit_warn("并发正文暂存额度不足，仅保留请求前缀");
            }
            result
        } else {
            self.upstream_pool
                .send_request(
                    &target_scheme,
                    &target_host,
                    target_port,
                    upstream_proxy.as_ref(),
                    allow_h2,
                    is_ws_upgrade,
                    out_req_builder,
                    &req_body_bytes,
                )
                .await
        };
        let upload_truncated = upload_size > req_body_bytes.len()
            || original_req_headers
                .get(http::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()?.parse::<usize>().ok())
                .is_some_and(|len| !request_changed && len > upload_size);
        let capture_upload = |headers: &BTreeMap<String, String>| {
            let mut request =
                CapturedBody::capture(req_body_bytes, headers, upload_size, upload_truncated);
            if body::account_capture(&mut upload_budget, &mut request) {
                self.emit_warn("并发正文暂存额度不足，仅保留请求前缀");
            }
            request
        };
        let (mut upstream_resp, server_ip) = match upstream {
            Ok(v) => v,
            Err(e) => {
                let request = capture_upload(&req_headers);
                let cap = build_completed_capture(
                    self.store.next_seq(),
                    &method_str,
                    &full_url,
                    Some(&parsed_url),
                    &http_version,
                    is_ws_upgrade,
                    false,
                    req_headers,
                    request,
                    0,
                    BTreeMap::new(),
                    CapturedBody::default(),
                    timestamp,
                    started.elapsed().as_millis() as i64,
                    e.clone(),
                    String::new(),
                    peer_addr.to_string(),
                    app_name,
                    rule_trace,
                );
                self.record_capture_for_run(cap, activity.run).await;
                return Response::builder()
                    .status(StatusCode::BAD_GATEWAY)
                    .body(full_body(e))
                    .unwrap();
            }
        };

        let headers_ms = started.elapsed().as_millis() as u64;
        let mut timing = upstream_resp
            .extensions_mut()
            .remove::<upstream::ExchangeTiming>();
        let mut resp_status = upstream_resp.status().as_u16();
        let original_resp_headers = std::mem::take(upstream_resp.headers_mut());
        let mut resp_headers = header_map_to_btree(&original_resp_headers);
        let resp_ct = find_header(&resp_headers, "content-type").unwrap_or_default();

        // ── WebSocket 101 Switching Protocols ──
        if is_ws_upgrade && resp_status == 101 {
            let server_upgrade = hyper::upgrade::on(&mut upstream_resp);
            let request = capture_upload(&req_headers);
            let session_id = Uuid::new_v4().to_string();
            let mut ws_cap = build_completed_capture(
                self.store.next_seq(),
                &method_str,
                &full_url,
                Some(&parsed_url),
                &http_version,
                true,
                false,
                req_headers,
                request,
                101,
                resp_headers.clone(),
                CapturedBody::default(),
                timestamp,
                started.elapsed().as_millis() as i64,
                String::new(),
                server_ip,
                peer_addr.to_string(),
                app_name,
                rule_trace,
            );
            ws_cap.id = session_id.clone();
            ws_cap.timings = timing.map(|t| t.phases(started, ws_cap.duration));
            let ws_seq = ws_cap.seq;
            let admitted = self.record_capture_for_run(ws_cap, activity.run).await;

            let ws_deflate = ws::WsDeflateConfig::from_response_headers(&original_resp_headers);
            let mgr = self.clone();
            if let Some(client_up) = client_upgrade {
                session::spawn(async move {
                    let _activity = activity;
                    if let (Ok(c_io), Ok(s_io)) = tokio::join!(client_up, server_upgrade) {
                        let writer = admitted.then(|| ws_writer::start(mgr, session_id, ws_seq));
                        ws::relay_websocket_with_deflate(
                            TokioIo::new(c_io),
                            TokioIo::new(s_io),
                            ws_deflate,
                            move |frame| {
                                if let Some(writer) = &writer {
                                    writer.push(frame);
                                }
                            },
                        )
                        .await;
                    }
                });
            }

            let mut response = Response::new(full_body(Bytes::new()));
            *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
            *response.headers_mut() = original_resp_headers;
            return response;
        }

        // ── SSE (text/event-stream) Real-Time Streaming ──
        let is_sse = resp_ct.to_ascii_lowercase().contains("text/event-stream");
        let mut edits = Vec::new();
        let resp_bp = settings.settings.rules_enabled
            && rule_trace.measure(Phase::Response, |trace| {
                plan_response(
                    &settings.rules,
                    &method_str,
                    &full_url,
                    &mut resp_status,
                    &mut resp_headers,
                    &mut edits,
                    trace,
                )
            });
        let body = upstream_resp
            .into_body()
            .map_err(std::io::Error::other)
            .boxed();
        let editing = resp_bp || !edits.is_empty();
        let mut download_budget = body::reserve(
            &self.body_budget,
            &body,
            editing,
            original_resp_headers.contains_key(http::header::CONTENT_ENCODING),
            is_sse,
        );
        if download_budget.is_none() {
            self.emit_warn("并发正文暂存已满，仅转发响应并记录大小");
        }
        let prepared =
            body::prepare_observed(body, editing, is_sse || download_budget.is_none(), || {
                if let Some(t) = timing.as_mut() {
                    t.observe_body();
                }
            })
            .await;
        // Keep time spent decoding previews or waiting for storage out of HAR.
        let duration = started.elapsed().as_millis() as i64;
        let request = capture_upload(&req_headers);
        let (mut wire, stream) = match prepared {
            Ok(Prepared::Complete(bytes)) => (bytes, None),
            Ok(Prepared::Stream(body)) => (Vec::new(), Some(body)),
            Err(e) => {
                let error = format!("读取响应正文失败: {e}");
                let mut cap = build_completed_capture(
                    self.store.next_seq(),
                    &method_str,
                    &full_url,
                    Some(&parsed_url),
                    &http_version,
                    false,
                    is_sse,
                    req_headers,
                    request,
                    resp_status as i32,
                    resp_headers,
                    CapturedBody::default(),
                    timestamp,
                    duration,
                    error.clone(),
                    server_ip,
                    peer_addr.to_string(),
                    app_name,
                    rule_trace,
                );
                cap.timings = timing.map(|t| t.phases(started, duration));
                self.record_capture_for_run(cap, activity.run).await;
                return error_response(StatusCode::BAD_GATEWAY, error);
            }
        };
        if !edits.is_empty() || resp_bp {
            let (mut editable, mut changed) = rule_trace.measure(Phase::Response, |trace| {
                self.editable_body(
                    &wire,
                    &original_resp_headers,
                    &edits,
                    stream.is_some(),
                    trace,
                )
            });
            if resp_bp {
                let decision = self
                    .breakpoints
                    .pause_optional(
                        "response",
                        &method_str,
                        &full_url,
                        resp_status,
                        &resp_headers,
                        editable.as_deref(),
                    )
                    .await;
                if decision.abort {
                    return error_response(
                        StatusCode::BAD_GATEWAY,
                        "Aborted at response breakpoint",
                    );
                }
                if let Some(edited) = decision.edited {
                    resp_status = edited.status_code;
                    resp_headers = edited.headers_map();
                    if editable.is_some()
                        && let Some(data) = edited.decoded_body()
                    {
                        changed |= editable.as_ref() != Some(&data);
                        editable = Some(data);
                    }
                }
            }
            if changed && let Some(data) = editable {
                wire = data;
                remove_header_ci(&mut resp_headers, "content-encoding");
                remove_header_ci(&mut resp_headers, "content-length");
                resp_headers.insert("Content-Length".into(), wire.len().to_string());
            }
        }
        let headers = wire_headers(&original_resp_headers, &resp_headers, false);
        let display_resp = if stream.is_some() {
            CapturedBody::default()
        } else {
            let mut captured =
                CapturedBody::capture(wire.as_slice(), &resp_headers, wire.len(), false);
            if body::account_capture(&mut download_budget, &mut captured) {
                self.emit_warn("并发正文暂存额度不足，仅保留响应前缀");
            }
            captured
        };
        let mut cap = build_completed_capture(
            self.store.next_seq(),
            &method_str,
            &full_url,
            Some(&parsed_url),
            &http_version,
            false,
            is_sse,
            req_headers,
            request,
            resp_status as i32,
            resp_headers,
            display_resp,
            timestamp,
            duration,
            String::new(),
            server_ip,
            peer_addr.to_string(),
            app_name,
            rule_trace,
        );
        cap.timings = timing.map(|t| t.phases(started, duration));
        if is_sse {
            let encoded = original_resp_headers
                .get_all(http::header::CONTENT_ENCODING)
                .iter()
                .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"));
            cap.sse_stats = Some(Box::new(crate::types::SseStats {
                headers_ms: cap
                    .timings
                    .map_or(headers_ms, |t| (duration - t.receive) as u64),
                encoded,
                ..Default::default()
            }));
        }
        let mut response = if let Some(stream) = stream {
            cap.streaming = true;
            Response::new(self.stream_response(
                stream,
                cap,
                started,
                timing,
                (upload_budget, download_budget),
                activity,
            ))
        } else {
            self.record_capture_for_run(cap, activity.run).await;
            Response::new(full_body(wire))
        };
        *response.status_mut() =
            StatusCode::from_u16(resp_status).unwrap_or(StatusCode::BAD_GATEWAY);
        *response.headers_mut() = headers;
        response
    }

    fn editable_body(
        &self,
        wire: &[u8],
        original: &HeaderMap,
        edits: &[&CompiledEdit],
        streamed: bool,
        trace: Option<&mut PhaseTrace>,
    ) -> (Option<Vec<u8>>, bool) {
        if streamed {
            if !edits.is_empty() {
                self.emit_warn("流式传输或正文超限，已跳过正文修改");
            }
            return (None, false);
        }
        let headers = header_map_to_btree(original);
        let original =
            match crate::storage::search::decode_for_edit(wire, &headers, MAX_STREAM_CAPTURE_BYTES)
            {
                Ok(data) => data,
                Err(e) => {
                    self.emit_warn(format!("已跳过正文编辑: {e}"));
                    return (None, false);
                }
            };
        let result = edit_body(&original, edits, MAX_STREAM_CAPTURE_BYTES);
        if let Some(trace) = trace
            && !edits.is_empty()
        {
            trace.body = Some(match &result {
                Ok(Some(_)) => BodyResult::Changed,
                Ok(None) => BodyResult::Unchanged,
                Err(_) => BodyResult::Skipped,
            });
        }
        match result {
            Ok(Some(changed)) => (Some(changed), true),
            Ok(None) => (Some(original), false),
            Err(e) => {
                self.emit_warn(format!("已跳过正文编辑: {e}"));
                (Some(original), false)
            }
        }
    }

    fn stream_response(
        self: &Arc<Self>,
        mut body: ProxyBody,
        cap: CaptureRequest,
        started: Instant,
        mut timing: Option<upstream::ExchangeTiming>,
        budgets: (Option<body::Reservation>, Option<body::Reservation>),
        activity: monitor::RequestActivity,
    ) -> ProxyBody {
        // A small bounded queue propagates downstream backpressure. Stop polling the
        // origin immediately if an idle SSE client goes away.
        let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, std::io::Error>>(2);
        let mgr = self.clone();
        session::spawn_finalizing(move |cancel| async move {
            // Register and finalize in the same tracked task. Cancellation while
            // waiting for SQLite must not leave a permanently live history row.
            let id = cap.id.clone();
            let seq = cap.seq;
            let is_sse = cap.protocol == "SSE";
            let mut observer = cap.sse_stats.clone().map(sse::Observer::new);
            let response_headers = cap.response_headers.clone();
            let mut error = String::new();
            // History owns the upload after admission. Do not retain a second
            // decoded copy (or its lease) for the lifetime of a response.
            let admitted = mgr.record_capture_for_run(cap, activity.run).await;
            let _activity = activity;
            if !admitted {
                observer = None;
            }
            let (upload, download) = budgets;
            drop(upload);
            let mut sample = Sample::new(download.as_ref().filter(|_| admitted));
            drop(download);
            let mut dirty = false;
            let mut next_progress = tokio::time::Instant::now() + Duration::from_millis(250);
            loop {
                let frame = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => { error = "捕获已停止".into(); break; },
                    _ = tx.closed() => {
                        if !body.is_end_stream() { error = "客户端断开".into(); }
                        break;
                    },
                    _ = tokio::time::sleep_until(next_progress), if dirty => {
                        let progress = StreamProgress {
                            duration: started.elapsed().as_millis() as i64,
                            wire_bytes: sample.total,
                            truncated: sample.total > sample.bytes.len(),
                            preview: is_sse.then_some(sample.bytes.as_slice()),
                            stats: observer.as_ref().map(|o| o.stats.as_ref()),
                            first_body: timing.and_then(|t| t.first_body_ms(started)),
                        };
                        if let Some(summary) = mgr.store.update_stream_progress(&id, progress) {
                            mgr.enqueue_summary(summary);
                            dirty = false;
                        }
                        next_progress = tokio::time::Instant::now() + Duration::from_millis(250);
                        continue;
                    },
                    next = body.frame() => next,
                };
                let Some(frame) = frame else { break };
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(e) => {
                        error = e.to_string();
                        tokio::select! { _ = tx.send(Err(e)) => {}, _=cancel.cancelled()=>{} }
                        break;
                    }
                };
                if let Some(chunk) = frame.data_ref() {
                    if let Some(observer) = observer.as_mut() {
                        observer.push(chunk, started.elapsed().as_millis() as u64);
                    } else if !chunk.is_empty()
                        && let Some(t) = timing.as_mut()
                    {
                        t.observe_body();
                    }
                    if sample.push(chunk) {
                        mgr.emit_warn("并发正文暂存额度不足，仅保留响应前缀");
                    }
                }
                tokio::select! {
                    _ = cancel.cancelled() => { error = "捕获已停止".into(); break; },
                    sent = tx.send(Ok(frame)) => if sent.is_err() {
                    error = "客户端断开".into();
                    break;
                    }
                }
                dirty = admitted;
            }
            if !admitted {
                return;
            }
            let duration = started.elapsed().as_millis() as i64;
            let mut timings = timing.map(|t| t.phases(started, duration));
            // Use the same observation for the waterfall and the SSE timeline.
            if let (Some(t), Some(o)) = (&mut timings, &observer) {
                t.first_body = o.stats.first_byte_ms.map(|ms| ms as i64);
            }
            // Keep tx alive until the final write so a completed response is visible
            // to export/search. Never reinsert a session deleted while in flight.
            drop(body);
            let store = mgr.store.clone();
            let writer = mgr.store_writer.clone().lock_owned().await;
            let result = session::blocking(move || {
                let _writer = writer;
                let response = CapturedBody::capture(
                    sample.finish(),
                    &response_headers,
                    sample.total,
                    !error.is_empty(),
                );
                let binary = is_binary_body(&response.bytes);
                let preview = encode_body_preview(&response.bytes);
                // The user may switch storage policy while decoding. Merge the
                // response into the current row under the store's writer lock.
                store.finish_stream(&id, seq, |cap| {
                    cap.error = error;
                    cap.duration = duration;
                    cap.timings = timings;
                    cap.streaming = false;
                    cap.sse_stats = observer.map(|o| o.stats);
                    cap.response_body_lazy = false;
                    cap.response_size = response.wire_size;
                    cap.total_size = cap.request_size.saturating_add(response.wire_size);
                    cap.response_body_truncated = response.truncated;
                    cap.response_body_decoded = response.decoded;
                    cap.response_body_decode_failed = response.decode_failed;
                    cap.response_body_binary = binary;
                    cap.response_body = preview;
                    cap.resp_body_raw = response.bytes;
                })
            })
            .await;
            match result {
                Ok(Some(summary)) => mgr.enqueue_summary(summary),
                Ok(None) => {}
                Err(err) => mgr.emit_warn(format!("保存流式响应失败: {err}")),
            }
            drop(tx);
        });
        StreamBody::new(tokio_stream::wrappers::ReceiverStream::new(rx)).boxed()
    }

    async fn record_capture(self: &Arc<Self>, cap: CaptureRequest) -> bool {
        self.record_capture_for_run(cap, self.monitor.run()).await
    }

    async fn record_capture_for_run(self: &Arc<Self>, cap: CaptureRequest, run: u64) -> bool {
        if !self.store.accepts_host(&cap.host) {
            return false;
        }
        // SQLite serializes writes. Wait on the async side rather than filling
        // Tokio's blocking pool with workers waiting on the same store lock.
        let writer = self.store_writer.clone().lock_owned().await;
        let mgr = self.clone();
        match session::blocking(move || {
            // Stop may drop the awaiting connection while this write still
            // commits. Account for its outcome in the job that drain waits for.
            let result = mgr.store.upsert(cap);
            drop(writer);
            mgr.note_admission(run, result.as_ref());
            let Some(summary) = result else {
                return false;
            };
            // History spans restarts. A late commit must still reach the UI.
            mgr.enqueue_summary(summary);
            true
        })
        .await
        {
            Ok(true) => true,
            Ok(false) => {
                self.emit_warn("会话未记录，请检查存储配额及历史写入状态");
                false
            }
            Err(e) => {
                self.note_admission(run, None);
                self.emit_warn(format!("保存会话失败: {e}"));
                false
            }
        }
    }
}

#[derive(Clone)]
struct DefaultOrigin {
    scheme: String,
    host: String,
    port: u16,
}

#[allow(clippy::too_many_arguments)]
fn build_completed_capture(
    seq: i64,
    method: &str,
    full_url: &str,
    parsed: Option<&Url>,
    http_version: &str,
    is_ws: bool,
    is_sse: bool,
    req_headers: BTreeMap<String, String>,
    request: CapturedBody,
    status_code: i32,
    resp_headers: BTreeMap<String, String>,
    response: CapturedBody,
    timestamp: chrono::DateTime<Utc>,
    duration: i64,
    error: String,
    server_ip: String,
    client_addr: String,
    app_name: String,
    rule_trace: RuleTrace,
) -> CaptureRequest {
    let scheme = parsed
        .map(|u| u.scheme().to_owned())
        .unwrap_or_else(|| "http".into());
    let host = parsed
        .map(|u| {
            let h = u.host_str().unwrap_or("");
            if let Some(p) = u.port() {
                format!("{h}:{p}")
            } else {
                h.to_owned()
            }
        })
        .unwrap_or_default();
    let path = parsed
        .map(|u| match u.query() {
            Some(q) => format!("{}?{q}", u.path()),
            None => u.path().to_owned(),
        })
        .unwrap_or_else(|| "/".into());

    let protocol = if is_ws {
        "WebSocket".into()
    } else if is_sse {
        "SSE".into()
    } else if scheme == "https" {
        "HTTPS".into()
    } else {
        "HTTP".into()
    };

    let ct = find_header(&resp_headers, "content-type").unwrap_or_default();
    CaptureRequest {
        id: Uuid::new_v4().to_string(),
        seq,
        method: method.to_owned(),
        url: full_url.to_owned(),
        host,
        path,
        scheme,
        protocol,
        http_version: http_version.to_owned(),
        headers: req_headers,
        response_headers: resp_headers,
        request_body: encode_body_preview(&request.bytes),
        response_body: encode_body_preview(&response.bytes),
        request_body_binary: is_binary_body(&request.bytes),
        response_body_binary: is_binary_body(&response.bytes),
        request_body_truncated: request.truncated,
        response_body_truncated: response.truncated,
        request_body_decoded: request.decoded,
        response_body_decoded: response.decoded,
        request_body_decode_failed: request.decode_failed,
        response_body_decode_failed: response.decode_failed,
        status_code,
        status_class: status_class(status_code),
        content_type: ct.clone(),
        content_category: content_category(&ct),
        timestamp,
        duration,
        tunneled: false,
        error,
        server_ip,
        client_addr,
        app_name,
        rule_trace: Some(rule_trace),
        request_size: request.wire_size,
        response_size: response.wire_size,
        total_size: request.wire_size.saturating_add(response.wire_size),
        req_body_raw: request.bytes,
        resp_body_raw: response.bytes,
        ..Default::default()
    }
}

fn build_full_url(uri: &Uri, headers: &HeaderMap, origin: Option<&DefaultOrigin>) -> String {
    if uri.scheme().is_some() && uri.authority().is_some() {
        return uri.to_string();
    }
    let path_q = uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let host_from_hdr = headers
        .get(http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(orig) = origin {
        let host = host_from_hdr.map(str::to_owned).unwrap_or_else(|| {
            if (orig.scheme == "https" && orig.port == 443)
                || (orig.scheme == "http" && orig.port == 80)
            {
                if orig.host.contains(':') {
                    format!("[{}]", orig.host.trim_matches(['[', ']']))
                } else {
                    orig.host.clone()
                }
            } else {
                upstream::format_host_port(&orig.host, orig.port)
            }
        });
        format!("{}://{host}{path_q}", orig.scheme)
    } else {
        let host = host_from_hdr.unwrap_or("localhost");
        format!("http://{host}{path_q}")
    }
}

pub fn split_authority(authority: &str, default_port: u16) -> (String, u16) {
    let trimmed = authority.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((ip, tail)) = rest.split_once(']')
    {
        let port = tail
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return (ip.to_owned(), port);
    }
    if let Some((h, p)) = trimmed.rsplit_once(':')
        && !h.contains(':')
        && let Ok(port) = p.parse::<u16>()
    {
        return (h.to_owned(), port);
    }
    (trimmed.to_owned(), default_port)
}

fn header_map_to_btree(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for key in headers.keys() {
        let name = title_case_header(key.as_str());
        let val = headers
            .get_all(key)
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()))
            .collect::<Vec<_>>()
            .join(", ");
        map.insert(name, val);
    }
    map
}

fn title_case_header(name: &str) -> String {
    let mut start = true;
    name.chars()
        .map(|ch| {
            let out = if start { ch.to_ascii_uppercase() } else { ch };
            start = ch == '-';
            out
        })
        .collect()
}

fn find_header(headers: &BTreeMap<String, String>, key: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.clone())
}

fn remove_header_ci(headers: &mut BTreeMap<String, String>, key: &str) {
    let found: Vec<String> = headers
        .keys()
        .filter(|k| k.eq_ignore_ascii_case(key))
        .cloned()
        .collect();
    for k in found {
        headers.remove(&k);
    }
}

fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    headers
        .get(http::header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
}

fn is_hop_by_hop_response_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "transfer-encoding" | "connection" | "keep-alive" | "proxy-connection" | "upgrade"
    )
}

// Preserve all original values on the wire unless a rule explicitly changed
// that field. The one-value representation is only used for display and edits.
fn wire_headers(
    original: &HeaderMap,
    edited: &BTreeMap<String, String>,
    upgrade: bool,
) -> HeaderMap {
    let before = header_map_to_btree(original);
    let mut output = HeaderMap::new();
    let nominated: Vec<_> = original
        .get_all(http::header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .collect();
    for (key, value) in edited {
        if !upgrade
            && (is_hop_by_hop_response_header(key)
                || nominated.iter().any(|h| key.eq_ignore_ascii_case(h)))
        {
            continue;
        }
        let Ok(name) = HeaderName::from_bytes(key.as_bytes()) else {
            continue;
        };
        if before.get(key) == Some(value) {
            for original_value in original.get_all(&name) {
                output.append(name.clone(), original_value.clone());
            }
        } else if let Ok(val) = HeaderValue::from_str(value) {
            output.append(name, val);
        }
    }
    output
}

/// AsyncRead/AsyncWrite adapter that replays peeked prefix bytes before delegating to inner stream.
struct PrefixedStream<S> {
    prefix: Vec<u8>,
    pos: usize,
    inner: S,
}

impl<S> PrefixedStream<S> {
    fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pos < self.prefix.len() {
            let rem = &self.prefix[self.pos..];
            let take = rem.len().min(buf.remaining());
            buf.put_slice(&rem[..take]);
            self.pos += take;
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod task_scope_tests {
    use super::*;
    use crate::storage::temporary::TaskLimits;

    #[tokio::test]
    async fn exact_task_host_narrows_existing_tls_policy_without_changing_the_parent() {
        let dir = tempfile::tempdir().unwrap();
        let service = crate::CaptureService::isolated(Context::new(dir.path().into()));
        let manager = &service.proxy;
        let task = |host: &str| {
            manager
                .temporary(
                    "scope",
                    TaskLimits {
                        host: host.to_owned(),
                        max_sessions: 10,
                        quota: Arc::default(),
                    },
                )
                .unwrap()
        };
        // Check policy only, without starting a listener or loading a certificate.
        let scoped = task("example.invalid");
        let settings = scoped.active_settings();
        assert!(scoped.allows_decryption(&settings, "EXAMPLE.invalid."));
        for other in ["other.invalid", "sub.example.invalid", "example.invalid.."] {
            assert!(!scoped.allows_decryption(&settings, other));
            assert!(manager.allows_decryption(&manager.active_settings(), other));
        }
        let excluded = compile_settings(manager.settings().bypass_host("example.invalid")).unwrap();
        assert!(!scoped.allows_decryption(&excluded, "example.invalid"));
        scoped.mark_auto_pinned("example.invalid");
        assert!(!scoped.allows_decryption(&settings, "example.invalid"));
        assert!(manager.allows_decryption(&manager.active_settings(), "example.invalid"));
        let ipv6 = task("::1");
        assert!(ipv6.store.accepts_host("[0:0:0:0:0:0:0:1]:443"));
        assert!(!ipv6.store.accepts_host("[::2]:443"));
    }
}
