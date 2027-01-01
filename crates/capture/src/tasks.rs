//! Private, explicit loopback captures. A job owns its listener and storage;
//! it never replaces the normal capture manager or its history.
use crate::proxy::CaptureManager;
use crate::storage::temporary::{
    QuotaReason, TASK_MAX_SESSIONS, TaskLimits, TaskPage, TaskPreview, TaskQuota, TaskRow,
};
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_FINISHED: usize = 8;
const MISSING: &str = "临时任务不存在或已清理";

fn default_duration() -> u32 {
    300
}
fn default_count() -> usize {
    1000
}
fn default_cleanup() -> u32 {
    1800
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TaskOptions {
    name: String,
    port: u16,
    #[serde(default)]
    enable_mitm: bool,
    #[serde(default)]
    host_filter: String,
    #[serde(default = "default_duration")]
    duration_seconds: u32,
    #[serde(default = "default_count")]
    max_sessions: usize,
    #[serde(default = "default_cleanup")]
    cleanup_seconds: u32,
}

impl TaskOptions {
    fn validate(&mut self) -> Result<(), String> {
        self.name = self.name.trim().to_owned();
        if self.name.is_empty()
            || self.name.chars().count() > 60
            || self.name.chars().any(char::is_control)
        {
            return Err("任务名称需要 1 到 60 个可显示字符".into());
        }
        if self.port == 0 {
            return Err("监听端口需要在 1 到 65535 之间".into());
        }
        if !(1..=86400).contains(&self.duration_seconds)
            || !(1..=TASK_MAX_SESSIONS).contains(&self.max_sessions)
            || self.cleanup_seconds > 86400
        {
            return Err(
                "任务时长需为 1–86400 秒，会话上限为 1–5000 条，摘要最多保留 86400 秒".into(),
            );
        }
        self.host_filter = normalize_host(&self.host_filter)?;
        Ok(())
    }
}

fn normalize_host(value: &str) -> Result<String, String> {
    const INVALID: &str = "请只填写一个精确域名或 IP 地址，不包含端口、通配符或路径";
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    if let Ok(ip) = value.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    if value.len() > 1024 || value.contains(['%', '*', '/', '?', '#', '@', '\\']) {
        return Err(INVALID.into());
    }
    match url::Host::parse(value).map_err(|_| INVALID)? {
        url::Host::Ipv4(ip) => Ok(ip.to_string()),
        url::Host::Ipv6(ip) => Ok(ip.to_string()),
        url::Host::Domain(host) => {
            let host = host.strip_suffix('.').unwrap_or(&host);
            if host.len() > 253
                || host.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                })
            {
                return Err(INVALID.into());
            }
            Ok(host.to_owned())
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Running,
    Stopping,
    Finished,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum EndReason {
    Manual,
    Timeout,
    Limit,
    Storage,
    Error,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskInfo {
    id: String,
    name: String,
    port: u16,
    host_filter: String,
    enable_mitm: bool,
    started_at: DateTime<Utc>,
    duration_seconds: u32,
    max_sessions: usize,
    cleanup_seconds: u32,
    expires_at: DateTime<Utc>,
    cleanup_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    phase: Phase,
    reason: Option<EndReason>,
    count: usize,
    bytes: i64,
    revision: u64,
}

struct Running {
    initial: TaskInfo,
    proxy: Arc<CaptureManager>,
    deadline: Instant,
    quota: Arc<TaskQuota>,
    stop: CancellationToken,
    finished: CancellationToken,
}

impl Running {
    fn stopping(&self) -> bool {
        self.stop.is_cancelled() || self.quota.full() || Instant::now() >= self.deadline
    }

    fn info(&self) -> TaskInfo {
        let mut info = self.initial.clone();
        if self.stopping() {
            info.phase = Phase::Stopping;
        }
        info.count = self.proxy.store.session_count();
        info.bytes = self.proxy.store.store_bytes();
        info.revision = self.proxy.store.revision();
        info
    }
}

struct Saved {
    info: TaskInfo,
    rows: Vec<TaskRow>,
    cleanup: Instant,
    removed: CancellationToken,
}

impl Drop for Saved {
    fn drop(&mut self) {
        self.removed.cancel();
    }
}

#[derive(Default)]
struct Book {
    closed: bool,
    running: Option<Arc<Running>>,
    saved: VecDeque<Saved>,
}

impl Book {
    fn prune(&mut self) {
        let now = Instant::now();
        self.saved.retain(|job| job.cleanup > now);
    }
}

#[derive(Default)]
pub(crate) struct CaptureTasks {
    book: Mutex<Book>,
    starting: tokio::sync::Mutex<()>,
}

impl Drop for CaptureTasks {
    fn drop(&mut self) {
        if let Some(run) = self.book.get_mut().running.take() {
            run.stop.cancel();
            let _ = run.proxy.stop();
        }
    }
}

impl CaptureTasks {
    pub(crate) async fn start(
        self: &Arc<Self>,
        template: &Arc<CaptureManager>,
        mut options: TaskOptions,
    ) -> Result<TaskInfo, String> {
        options.validate()?;
        let _start = self.starting.try_lock().map_err(|_| "临时任务正在启动")?;
        {
            let book = self.book.lock();
            if book.closed {
                return Err("抓包服务正在退出".into());
            }
            if book.running.is_some() {
                return Err("请先停止正在运行的临时任务".into());
            }
        }
        let id = Uuid::new_v4().to_string();
        let quota = Arc::new(TaskQuota::default());
        let limits = TaskLimits {
            host: options.host_filter.clone(),
            max_sessions: options.max_sessions,
            quota: quota.clone(),
        };
        let template = template.clone();
        let key = id.clone();
        let proxy = tokio::task::spawn_blocking(move || template.temporary(&key, limits))
            .await
            .map_err(|_| "无法初始化临时任务")??;
        proxy
            .start("127.0.0.1", options.port, options.enable_mitm, false)
            .await?;
        let started_at = Utc::now();
        let deadline = Instant::now() + Duration::from_secs(options.duration_seconds.into());
        let initial = TaskInfo {
            id,
            name: options.name,
            port: options.port,
            host_filter: options.host_filter,
            enable_mitm: options.enable_mitm,
            started_at,
            duration_seconds: options.duration_seconds,
            max_sessions: options.max_sessions,
            cleanup_seconds: options.cleanup_seconds,
            expires_at: started_at + chrono::Duration::seconds(options.duration_seconds.into()),
            cleanup_at: None,
            ended_at: None,
            phase: Phase::Running,
            reason: None,
            count: 0,
            bytes: 0,
            revision: 0,
        };
        let run = Arc::new(Running {
            initial: initial.clone(),
            proxy,
            quota,
            deadline,
            stop: CancellationToken::new(),
            finished: CancellationToken::new(),
        });
        let mut book = self.book.lock();
        if book.closed {
            let _ = run.proxy.stop();
            return Err("抓包服务正在退出".into());
        }
        book.running = Some(run.clone());
        // Disposing a caller or closing a WebView must not abandon cleanup halfway.
        tokio::spawn(Self::supervise(Arc::downgrade(self), run));
        Ok(initial)
    }

    async fn supervise(tasks: Weak<Self>, run: Arc<Running>) {
        let mut reason = tokio::select! {
            biased;
            _ = run.stop.cancelled() => EndReason::Manual,
            _ = sleep_until(run.deadline) => EndReason::Timeout,
            why = run.quota.wait() => {
                // The listener has stopped admitting connections. Let already
                // committed responses finish, but never extend the job deadline.
                let grace = run.deadline.min(Instant::now() + Duration::from_secs(1));
                tokio::select! {
                    _ = run.stop.cancelled() => {},
                    _ = sleep_until(grace) => {},
                    _ = run.proxy.finish_task_responses() => {},
                }
                match why {
                    QuotaReason::Sessions => EndReason::Limit,
                    QuotaReason::Storage => EndReason::Storage,
                }
            }
        };
        run.stop.cancel();
        if run.proxy.stop_and_wait().await.is_err() {
            reason = EndReason::Error;
            // A slow finalizer still owns its temporary buffers. Do not report a
            // successful cleanup until that generation has actually drained.
            while run.proxy.wait_until_stopped().await.is_err() {}
        }
        let mut info = run.info();
        let rows = if info.cleanup_seconds == 0 {
            Vec::new()
        } else {
            let store = run.proxy.store.clone();
            tokio::task::spawn_blocking(move || store.task_page(0, TASK_MAX_SESSIONS).items)
                .await
                .unwrap_or_else(|_| {
                    reason = EndReason::Error;
                    Vec::new()
                })
        };
        let ended = Utc::now();
        info.ended_at = Some(ended);
        info.cleanup_at = Some(ended + chrono::Duration::seconds(info.cleanup_seconds.into()));
        info.phase = Phase::Finished;
        info.reason = Some(reason);
        info.bytes = rows.iter().map(TaskRow::bytes).sum::<usize>() as i64;
        info.count = rows.len();
        if let Some(tasks) = tasks.upgrade() {
            let mut book = tasks.book.lock();
            if book.running.as_ref().is_some_and(|r| Arc::ptr_eq(r, &run)) {
                book.running = None;
                if !book.closed && info.cleanup_seconds > 0 {
                    let cleanup = Instant::now() + Duration::from_secs(info.cleanup_seconds.into());
                    let removed = CancellationToken::new();
                    let weak = Arc::downgrade(&tasks);
                    // The timer must not keep a proxy, body data or even the
                    // summary alive after manual deletion or bounded eviction.
                    let cancelled = removed.clone();
                    tokio::spawn(async move {
                        tokio::select! {
                            _ = cancelled.cancelled() => {},
                            _ = sleep_until(cleanup) => {
                                if let Some(tasks) = weak.upgrade() {
                                    tasks.book.lock().prune();
                                }
                            }
                        }
                    });
                    book.saved.push_front(Saved {
                        info,
                        rows,
                        cleanup,
                        removed,
                    });
                    book.saved.truncate(MAX_FINISHED);
                }
            }
        }
        run.finished.cancel();
    }

    pub(crate) async fn stop(&self, id: &str) -> Result<(), String> {
        let done = {
            let book = self.book.lock();
            let run = book
                .running
                .as_ref()
                .filter(|r| r.initial.id == id)
                .ok_or(MISSING)?;
            run.stop.cancel();
            run.finished.clone()
        };
        tokio::time::timeout(Duration::from_secs(7), done.cancelled())
            .await
            .map_err(|_| "临时任务仍在收尾，请稍后刷新".to_owned())
    }

    pub(crate) fn list(&self) -> Vec<TaskInfo> {
        let mut book = self.book.lock();
        book.prune();
        book.running
            .iter()
            .map(|run| run.info())
            .chain(book.saved.iter().map(|saved| saved.info.clone()))
            .collect()
    }

    pub(crate) fn page(&self, id: &str, before: i64, limit: usize) -> Result<TaskPage, String> {
        let limit = limit.clamp(1, 500);
        let mut book = self.book.lock();
        book.prune();
        if let Some(run) = book.running.as_ref().filter(|run| run.initial.id == id) {
            let store = run.proxy.store.clone();
            drop(book);
            return Ok(store.task_page(before, limit));
        }
        let saved = book
            .saved
            .iter()
            .find(|item| item.info.id == id)
            .ok_or(MISSING)?;
        Ok(TaskPage::from_saved(&saved.rows, before, limit))
    }

    pub(crate) fn preview(&self, id: &str, session_id: &str) -> Result<TaskPreview, String> {
        let book = self.book.lock();
        let run = book
            .running
            .as_ref()
            .filter(|r| r.initial.id == id && !r.stopping())
            .ok_or("任务已停止或已清理，正文不可用")?;
        run.proxy
            .store
            .task_preview(session_id)
            .ok_or_else(|| "未找到临时会话".into())
    }

    pub(crate) fn delete(&self, id: &str) -> Result<(), String> {
        let mut book = self.book.lock();
        book.prune();
        if book
            .running
            .as_ref()
            .is_some_and(|run| run.initial.id == id)
        {
            return Err("请先停止临时任务".into());
        }
        let pos = book
            .saved
            .iter()
            .position(|saved| saved.info.id == id)
            .ok_or(MISSING)?;
        book.saved.remove(pos);
        Ok(())
    }

    pub(crate) fn shutdown(&self) {
        let active = {
            let mut book = self.book.lock();
            book.closed = true;
            book.saved.clear();
            book.running.take()
        };
        if let Some(run) = active {
            run.stop.cancel();
            run.proxy.stop_for_shutdown();
        }
    }
}
