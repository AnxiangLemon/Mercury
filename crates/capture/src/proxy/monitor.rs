//! Keep only fixed-size counters on the forwarding path. Snapshots, disk
//! queries and rate calculations are demand driven, with no sampler task.
use super::{CaptureManager, ws_writer};
use crate::types::{MAX_CAPTURE_SESSIONS, MAX_CAPTURE_STORE_BYTES};
use serde_json::{Value, json};
use std::io::{self, IoSlice};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

#[derive(Default)]
pub(super) struct Counters {
    connections: AtomicU64,
    requests: AtomicU64,
    upload: AtomicU64,
    download: AtomicU64,
    pub(super) rejected: AtomicU64,
    ws_queue_dropped: AtomicU64,
}

impl Counters {
    pub(super) fn reset_run(&self) {
        self.rejected.store(0, Relaxed);
        self.ws_queue_dropped.store(0, Relaxed);
    }

    pub(super) fn ws_queue_drop(&self) {
        self.ws_queue_dropped.fetch_add(1, Relaxed);
    }

    pub(super) fn request(self: &Arc<Self>) -> RequestActivity {
        self.requests.fetch_add(1, Relaxed);
        RequestActivity(self.clone())
    }

    pub(super) fn connect(self: &Arc<Self>, socket: TcpStream) -> Client {
        self.connections.fetch_add(1, Relaxed);
        Client {
            socket,
            counters: self.clone(),
        }
    }
}

pub(super) struct RequestActivity(Arc<Counters>);

impl Drop for RequestActivity {
    fn drop(&mut self) {
        self.0.requests.fetch_sub(1, Relaxed);
    }
}

// Wrap the original client socket exactly once, below upgrades, TLS and
// prefix replay. Count completed I/O only, including partial vectored writes.
pub(super) struct Client {
    pub(super) socket: TcpStream,
    counters: Arc<Counters>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.counters.connections.fetch_sub(1, Relaxed);
    }
}

impl AsyncRead for Client {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.socket).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = result {
            self.counters
                .upload
                .fetch_add((buf.filled().len() - before) as u64, Relaxed);
        }
        result
    }
}

impl AsyncWrite for Client {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.socket).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            self.counters.download.fetch_add(n as u64, Relaxed);
        }
        result
    }

    fn is_write_vectored(&self) -> bool {
        self.socket.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.socket).poll_write_vectored(cx, bufs);
        if let Poll::Ready(Ok(n)) = result {
            self.counters.download.fetch_add(n as u64, Relaxed);
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

impl CaptureManager {
    pub(crate) fn monitor_snapshot(&self) -> Value {
        static ORIGIN: LazyLock<Instant> = LazyLock::new(Instant::now);
        let usage = self.store.usage();
        // A load failure disables history writes even when body persistence
        // was configured. A pending cleanup alone does not disable metadata.
        let history_writable = self.store.writes_history();
        let history_error = !self.store.history_load_error().is_empty();
        let database_bytes = self.store.database_bytes();
        let disk_available = disk_available(&self.ctx.data_dir);
        let m = &self.monitor;
        // Pair the run counters with the listener epoch. Hold no locks across
        // filesystem calls or serialization. Byte totals span listener runs.
        let session = self.session.lock();
        let running = self.is_running();
        let draining = !running
            && session
                .as_ref()
                .is_some_and(super::session::Session::draining);
        let epoch = self.epoch();
        let request_count = self.request_count.load(Relaxed);
        let rejected = m.rejected.load(Relaxed);
        let ws_dropped = m.ws_queue_dropped.load(Relaxed);
        let sample_ms = ORIGIN.elapsed().as_millis() as u64;
        let upload = m.upload.load(Relaxed);
        let download = m.download.load(Relaxed);
        drop(session);
        json!({
            "running": running,
            "draining": draining,
            "epoch": epoch,
            "sampleMs": sample_ms,
            "requestCount": request_count,
            "activeConnections": m.connections.load(Relaxed),
            "activeRequests": m.requests.load(Relaxed),
            "uploadBytes": upload,
            "downloadBytes": download,
            "rejectedCount": rejected,
            "wsQueueDropped": ws_dropped,
            "wsQueueBytes": ws_writer::QUEUE_BYTES.saturating_sub(self.ws_budget.available_permits()),
            "wsQueueLimit": ws_writer::QUEUE_BYTES,
            "bodyBufferBytes": self.body_budget.used_bytes(),
            "bodyBufferLimit": self.body_budget.limit,
            "historyCount": usage.history_count,
            "historyLimit": usage.history_limit,
            "sessionLimit": MAX_CAPTURE_SESSIONS,
            "storeBytes": usage.bytes,
            "storeLimit": MAX_CAPTURE_STORE_BYTES,
            "storeFull": usage.full,
            "historyWritable": history_writable,
            "persistBodies": history_writable && usage.persist_bodies,
            "historyError": history_error,
            "databaseBytes": database_bytes,
            "diskAvailable": disk_available,
        })
    }
}

#[cfg(windows)]
fn disk_available(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let directory: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    // SAFETY: the directory is NUL-terminated, available is writable, and the
    // two optional outputs are unused. Returns space available to this user.
    let ok =
        unsafe { GetDiskFreeSpaceExW(directory.as_ptr(), &mut available, null_mut(), null_mut()) };
    (ok != 0).then_some(available)
}

#[cfg(not(windows))]
fn disk_available(_: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use crate::proxy::session::Session;
    use crate::types::CaptureRequest;
    use crate::{CaptureService, Context};
    use std::time::Duration;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn stop_during_commit_counts_the_admitted_request() {
        check_stopped_write(true).await;
    }

    #[tokio::test]
    async fn stop_during_rollback_counts_the_rejected_request() {
        check_stopped_write(false).await;
    }

    async fn check_stopped_write(admit: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let (entered, wait) = oneshot::channel();
        let (resume, paused) = std::sync::mpsc::channel();
        let gate = parking_lot::Mutex::new(Some((entered, paused)));
        let ctx = Context::new(tmp.path().to_owned()).with_emitter(move |event, _| {
            // Both callbacks run inside upsert, after SQLite has decided the
            // outcome but before the blocking task returns to its caller.
            if matches!(event, "sniff-history-pruned" | "sniff-capture-warn")
                && let Some((entered, paused)) = gate.lock().take()
            {
                entered.send(()).unwrap();
                paused.recv_timeout(Duration::from_secs(5)).unwrap();
            }
        });
        let svc = CaptureService::isolated(ctx);
        let row = |id: &str| CaptureRequest {
            id: id.into(),
            method: "GET".into(),
            url: "http://local.invalid/example".into(),
            ..Default::default()
        };
        if admit {
            svc.proxy.store.set_history_limit(1).unwrap();
            svc.proxy.store.upsert(row("old")).unwrap();
        } else {
            rusqlite::Connection::open(tmp.path().join("sniff-sessions-v2.db"))
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER reject BEFORE INSERT ON sessions
                     BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
                )
                .unwrap();
        }
        let run = Session::default();
        *svc.proxy.session.lock() = Some(run.clone());
        let proxy = svc.proxy.clone();
        let (returned, cancelled) = oneshot::channel();
        run.spawn(async move {
            let _ = returned.send(proxy.record_capture(row("new")).await);
        });
        tokio::time::timeout(Duration::from_secs(5), wait)
            .await
            .unwrap()
            .unwrap();
        svc.proxy.stop().unwrap();
        assert!(cancelled.await.is_err());
        assert!(run.draining());
        resume.send(()).unwrap();
        run.drain().await.unwrap();

        let report = svc.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_eq!(report["historyCount"], u64::from(admit));
        assert_eq!(report["requestCount"], u64::from(admit));
        assert_eq!(report["rejectedCount"], u64::from(!admit));
        let status = svc.proxy.status();
        assert_eq!(status.request_count, u64::from(admit));
        assert_eq!(status.last_request.is_empty(), !admit);
    }

    #[tokio::test]
    async fn monitor_reports_memory_only_admission_when_history_cannot_open() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("sniff-sessions-v2.db")).unwrap();
        let svc = CaptureService::isolated(Context::new(tmp.path().to_owned()));
        assert!(svc.proxy.store.persist_bodies());
        assert!(
            svc.proxy
                .record_capture(CaptureRequest {
                    id: "memory".into(),
                    req_body_raw: vec![1; 512],
                    ..Default::default()
                })
                .await
        );
        let report = svc.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_eq!(report["historyCount"], 1);
        assert_eq!(report["historyError"], true);
        assert_eq!(report["persistBodies"], false);
        assert_eq!(report["historyWritable"], false);
        assert!(report["databaseBytes"].is_null());
        assert!(svc.proxy.store.persist_bodies());
    }

    #[tokio::test]
    async fn cleanup_failure_does_not_mean_history_is_memory_only() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = CaptureService::isolated(Context::new(tmp.path().to_owned()));
        let store = &svc.proxy.store;
        std::fs::create_dir(store.body_dir().join("pending-req.bin")).unwrap();
        assert!(store.set_persist_bodies(false).is_err());
        let report = svc.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_eq!(report["historyError"], true);
        assert_eq!(report["historyWritable"], true);
        assert_eq!(report["persistBodies"], false);
    }

    #[tokio::test]
    async fn monitor_separates_live_admissions_from_history_and_leaves_the_store_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = CaptureService::isolated(Context::new(tmp.path().to_owned()));
        let store = &svc.proxy.store;
        store.set_history_limit(2).unwrap();
        store.set_persist_bodies(false).unwrap();
        let row = |id: &str| CaptureRequest {
            id: id.into(),
            url: "https://private.invalid/?s=private".into(),
            req_body_raw: vec![b'A'; 2048],
            ..Default::default()
        };
        store.upsert(row("history")).unwrap();
        assert!(svc.proxy.record_capture(row("live")).await);
        let mut rejected = row("rejected");
        rejected.req_body_file = Some("private".into());
        assert!(!svc.proxy.record_capture(rejected).await);
        let revision = store.revision();
        let report = svc.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_eq!(report["running"], false);
        assert_eq!(report["requestCount"], 1);
        assert_eq!(report["historyCount"], 2);
        assert_eq!(report["historyLimit"], 2);
        assert_eq!(report["persistBodies"], false);
        assert_eq!(report["historyError"], false);
        assert_eq!(report["storeFull"], false);
        assert_eq!(report["storeBytes"], 4096);
        assert_eq!(report["rejectedCount"], 1);
        assert_eq!(report["activeConnections"], 0);
        assert_eq!(report["activeRequests"], 0);
        assert!(report["databaseBytes"].as_u64().unwrap() > 0);
        #[cfg(windows)]
        assert!(report["diskAvailable"].is_u64());
        assert!(
            report
                .as_object()
                .unwrap()
                .values()
                .all(|v| { v.is_boolean() || v.is_u64() || v.is_null() })
        );
        assert_eq!(store.revision(), revision);
        assert!(!tmp.path().join("certs").exists());
    }
}
