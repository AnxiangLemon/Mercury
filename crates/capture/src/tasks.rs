//! Private, explicit loopback captures. A job owns its listener and storage;
//! it never replaces the normal capture manager or its history.
use crate::proxy::CaptureManager;
use crate::storage::temporary::{TASK_MAX_SESSIONS, TaskLimits, TaskPage, TaskPreview, TaskRow};
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_FINISHED: usize = 8;
const MISSING: &str = "临时任务不存在或已清理";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TaskOptions {
    name: String,
    port: u16,
    #[serde(default)]
    enable_mitm: bool,
    #[serde(default)]
    host_filter: String,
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
    stop: CancellationToken,
    finished: CancellationToken,
}

impl Running {
    fn info(&self) -> TaskInfo {
        let mut info = self.initial.clone();
        if self.stop.is_cancelled() {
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
}

#[derive(Default)]
struct Book {
    closed: bool,
    running: Option<Arc<Running>>,
    saved: VecDeque<Saved>,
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
        let limits = TaskLimits {
            host: options.host_filter.clone(),
            max_sessions: TASK_MAX_SESSIONS,
        };
        let template = template.clone();
        let key = id.clone();
        let proxy = tokio::task::spawn_blocking(move || template.temporary(&key, limits))
            .await
            .map_err(|_| "无法初始化临时任务")??;
        proxy
            .start("127.0.0.1", options.port, options.enable_mitm, false)
            .await?;
        let initial = TaskInfo {
            id,
            name: options.name,
            port: options.port,
            host_filter: options.host_filter,
            enable_mitm: options.enable_mitm,
            started_at: Utc::now(),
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
        run.stop.cancelled().await;
        let mut reason = EndReason::Manual;
        if run.proxy.stop_and_wait().await.is_err() {
            reason = EndReason::Error;
            // A slow finalizer still owns its temporary buffers. Do not report a
            // successful cleanup until that generation has actually drained.
            while run.proxy.wait_until_stopped().await.is_err() {}
        }
        let mut info = run.info();
        let store = run.proxy.store.clone();
        let rows =
            tokio::task::spawn_blocking(move || store.task_page(0, TASK_MAX_SESSIONS).items).await;
        let rows = rows.unwrap_or_else(|_| {
            reason = EndReason::Error;
            Vec::new()
        });
        info.ended_at = Some(Utc::now());
        info.phase = Phase::Finished;
        info.reason = Some(reason);
        info.bytes = rows.iter().map(TaskRow::bytes).sum::<usize>() as i64;
        info.count = rows.len();
        if let Some(tasks) = tasks.upgrade() {
            let mut book = tasks.book.lock();
            if book.running.as_ref().is_some_and(|r| Arc::ptr_eq(r, &run)) {
                book.running = None;
                if !book.closed {
                    book.saved.push_front(Saved { info, rows });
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
        let book = self.book.lock();
        book.running
            .iter()
            .map(|run| run.info())
            .chain(book.saved.iter().map(|saved| saved.info.clone()))
            .collect()
    }

    pub(crate) fn page(&self, id: &str, before: i64, limit: usize) -> Result<TaskPage, String> {
        let limit = limit.clamp(1, 500);
        let book = self.book.lock();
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
            .filter(|r| r.initial.id == id && !r.stop.is_cancelled())
            .ok_or("任务已停止或已清理，正文不可用")?;
        run.proxy
            .store
            .task_preview(session_id)
            .ok_or_else(|| "未找到临时会话".into())
    }

    pub(crate) fn delete(&self, id: &str) -> Result<(), String> {
        let mut book = self.book.lock();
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
