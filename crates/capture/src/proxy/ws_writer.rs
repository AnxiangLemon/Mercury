//! Each upgraded socket has one producer (the joined relay) and one ordered
//! writer. Neither SQLite nor a slow storage device may block the wire relay.
use super::{CaptureManager, monitor, session};
use crate::types::{WsDropped, WsFrame};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::{Instant, timeout_at};

pub(super) const QUEUE_BYTES: usize = 64 << 20;
const QUEUE_FRAMES: usize = 4096;
const BATCH: usize = 64;
const BATCH_BYTES: usize = 4 << 20;
const DELAY: Duration = Duration::from_millis(50);

struct Queued {
    frame: WsFrame,
    permit: OwnedSemaphorePermit,
}

pub(super) struct Sender {
    // None wakes the writer when only counters fit in the global byte budget.
    tx: mpsc::Sender<Option<Queued>>,
    budget: Arc<Semaphore>,
    monitor: Arc<monitor::Counters>,
    count_only: bool,
    dropped: Arc<Mutex<WsDropped>>,
}

impl WsDropped {
    fn account(&mut self, frame: &WsFrame) {
        self.count = self.count.saturating_add(1);
        self.truncated = self.truncated.saturating_add(usize::from(frame.truncated));
        let bytes = if frame.from_client {
            &mut self.request_bytes
        } else {
            &mut self.response_bytes
        };
        *bytes = bytes.saturating_add(frame.size);
    }
}

impl Sender {
    pub(super) fn push(&self, frame: WsFrame) {
        let bytes = std::mem::size_of::<Queued>()
            + frame.content_raw.capacity()
            + frame.text.capacity()
            + frame.content_hex.capacity();
        if !self.count_only
            && let Ok(slot) = self.tx.try_reserve()
            && let Ok(permit) = self.budget.clone().try_acquire_many_owned(bytes as u32)
        {
            slot.send(Some(Queued { frame, permit }));
            return;
        }
        // Private tasks never show frame contents. Coalesce wire counts in
        // place instead of retaining even a pending batch of payloads.
        if !self.count_only {
            self.monitor.ws_queue_drop();
        }
        let mut dropped = self.dropped.lock();
        dropped.account(&frame);
        if dropped.count == 1 {
            // A full queue is already guaranteed to wake the writer.
            let _ = self.tx.try_send(None);
        }
    }
}

pub(super) fn start(mgr: Arc<CaptureManager>, id: String, seq: i64) -> Sender {
    let (tx, rx) = mpsc::channel(QUEUE_FRAMES);
    let dropped = Arc::new(Mutex::new(WsDropped::default()));
    let sender = Sender {
        tx,
        budget: mgr.ws_budget.clone(),
        monitor: mgr.monitor.clone(),
        count_only: mgr.store.is_temporary(),
        dropped: dropped.clone(),
    };
    // The relay is cancellation-scoped. Dropping its sender closes the
    // channel, and stop_and_wait drains this finalizer and its blocking writes.
    session::spawn_finalizing(move |_| write_loop(mgr, id, seq, rx, dropped));
    sender
}

async fn write_loop(
    mgr: Arc<CaptureManager>,
    id: String,
    seq: i64,
    mut rx: mpsc::Receiver<Option<Queued>>,
    dropped: Arc<Mutex<WsDropped>>,
) {
    let mut warned = false;
    let mut write_failed = false;
    while let Some(first) = rx.recv().await {
        let deadline = Instant::now() + DELAY;
        let mut frames = Vec::with_capacity(BATCH);
        let mut permits = Vec::new();
        let mut bytes = 0usize;
        let mut item = first;
        loop {
            if let Some(queued) = item {
                bytes += queued.permit.num_permits();
                permits.push(queued.permit);
                frames.push(queued.frame);
            }
            if frames.len() == BATCH || bytes >= BATCH_BYTES {
                break;
            }
            match timeout_at(deadline, rx.recv()).await {
                Ok(Some(next)) => item = next,
                _ => break,
            }
        }
        let counters = std::mem::take(&mut *dropped.lock());
        if frames.is_empty() && counters.count == 0 {
            continue;
        }
        // Only one SQLite write per batch. Wait for the shared writer on
        // the async side; keep byte permits through the transaction.
        let guard = mgr.store_writer.clone().lock_owned().await;
        let store = mgr.store.clone();
        let sid = id.clone();
        let mut lost = counters;
        for frame in &frames {
            lost.account(frame);
        }
        let result = session::blocking(move || {
            let (_guard, _permits) = (guard, permits);
            match store.append_ws_batch(&sid, seq, frames, counters) {
                Ok(summary) => (summary, None),
                Err(err) => {
                    // A failed transaction committed no payload. A smaller
                    // metadata-only update can still preserve the wire counts.
                    (
                        store
                            .append_ws_batch(&sid, seq, Vec::new(), lost)
                            .ok()
                            .flatten(),
                        Some(err),
                    )
                }
            }
        })
        .await;
        match result {
            Ok((summary, error)) => {
                if let Some(err) = &error
                    && !write_failed
                {
                    mgr.emit_warn(format!("WebSocket 消息批量写入失败：{err}"));
                }
                write_failed = error.is_some();
                if let Some(summary) = summary {
                    if !warned && summary.ws_dropped_count != 0 && !mgr.store.is_temporary() {
                        warned = true;
                        mgr.emit_warn("WebSocket 有消息未保留，详情中可查看累计数量");
                    }
                    mgr.enqueue_summary(summary);
                } else if !write_failed {
                    // Removed, pruned, or replaced. Never recreate a session.
                    break;
                }
            }
            Err(err) => {
                mgr.emit_warn(format!("WebSocket 存储任务异常：{err}"));
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CaptureRequest;
    use mercury_core::Context;

    fn fixture() -> (tempfile::TempDir, Arc<CaptureManager>, i64) {
        let dir = tempfile::tempdir().unwrap();
        let mgr = CaptureManager::isolated(Context::new(dir.path().into()));
        let summary = mgr
            .store
            .upsert(CaptureRequest {
                id: "ws".into(),
                protocol: "WebSocket".into(),
                ..Default::default()
            })
            .unwrap();
        (dir, mgr, summary.seq)
    }

    fn frame(index: usize) -> WsFrame {
        WsFrame {
            index,
            frame_type: 1,
            from_client: index.is_multiple_of(2),
            timestamp: chrono::Utc::now(),
            size: 4,
            text: "abc".into(),
            binary: false,
            truncated: true,
            content_hex: String::new(),
            content_raw: b"abc".to_vec(),
        }
    }

    async fn queue(
        mgr: Arc<CaptureManager>,
        seq: i64,
        frames: impl IntoIterator<Item = usize> + Send + 'static,
    ) -> session::Session {
        let run = session::Session::default();
        let (ready, wait) = tokio::sync::oneshot::channel();
        run.spawn(async move {
            let sender = start(mgr, "ws".into(), seq);
            for index in frames {
                sender.push(frame(index));
            }
            ready.send(()).unwrap();
            // Mimic a still-open upgraded connection. Cancellation drops the
            // producer even when the writer is blocked waiting for storage.
            std::future::pending::<()>().await;
            drop(sender);
        });
        wait.await.unwrap();
        run
    }

    #[tokio::test]
    async fn a_busy_store_does_not_block_the_relay_and_stop_drains_the_tail() {
        let (_dir, mgr, seq) = fixture();
        let before = mgr.store.revision();
        let guard = mgr.store_writer.lock().await;
        let run = queue(mgr.clone(), seq, 1..=BATCH + 3).await;
        assert_eq!(mgr.store.revision(), before);
        assert!(mgr.ws_budget.available_permits() < QUEUE_BYTES);
        *mgr.session.lock() = Some(run.clone());
        mgr.stop().unwrap();
        assert!(mgr.status().draining);
        drop(guard);
        run.drain().await.unwrap();
        assert!(!mgr.status().draining);
        let row = mgr.store.get_summary("ws").unwrap();
        assert_eq!(row.revision, before + 2);
        assert_eq!(
            (
                row.ws_message_count,
                row.ws_retained_count,
                row.ws_dropped_count
            ),
            (67, 67, 0)
        );
        assert_eq!(mgr.ws_budget.available_permits(), QUEUE_BYTES);
    }

    #[tokio::test]
    async fn full_socket_queue_and_byte_budget_keep_wire_counts_and_release_permits() {
        for byte_pressure in [true, false] {
            let (_dir, mgr, seq) = fixture();
            let reserved = byte_pressure.then(|| {
                mgr.ws_budget
                    .clone()
                    .try_acquire_many_owned(QUEUE_BYTES as u32)
                    .unwrap()
            });
            let n = if byte_pressure { 6 } else { QUEUE_FRAMES + 6 };
            // On a single-thread test runtime every push happens before the
            // first yield, so the frame-count capacity is deterministic.
            let run = queue(mgr.clone(), seq, 1..=n).await;
            run.stop();
            run.drain().await.unwrap();
            drop(reserved);
            let row = mgr.store.get_summary("ws").unwrap();
            assert_eq!(
                (
                    row.ws_message_count,
                    row.ws_truncated_count,
                    row.ws_dropped_count
                ),
                (n, n, 6)
            );
            assert_eq!(row.ws_retained_count, if byte_pressure { 0 } else { 2000 });
            assert_eq!(mgr.monitor_snapshot()["wsQueueDropped"], 6);
            assert_eq!((row.request_size, row.response_size), (n * 2, n * 2));
            assert_eq!(mgr.ws_budget.available_permits(), QUEUE_BYTES);
        }
    }

    #[tokio::test]
    async fn deletion_during_backlog_never_resurrects_a_socket() {
        let (_dir, mgr, seq) = fixture();
        let guard = mgr.store_writer.lock().await;
        let run = queue(mgr.clone(), seq, 1..=BATCH + 1).await;
        assert!(mgr.store.delete("ws"));
        drop(guard);
        run.stop();
        run.drain().await.unwrap();
        assert!(mgr.store.get_summary("ws").is_err());
        assert_eq!(mgr.ws_budget.available_permits(), QUEUE_BYTES);
    }

    #[tokio::test]
    async fn rejected_payload_batch_is_reported_and_retried_as_counters_only() {
        let (_dir, mgr, seq) = fixture();
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let messages = warnings.clone();
        mgr.set_on_warn(move |msg| messages.lock().push(msg));
        let run = queue(mgr.clone(), seq, [1, 1]).await;
        run.stop();
        run.drain().await.unwrap();
        let row = mgr.store.get_summary("ws").unwrap();
        assert_eq!(
            (
                row.ws_message_count,
                row.ws_retained_count,
                row.ws_dropped_count
            ),
            (2, 0, 2)
        );
        assert!(
            warnings
                .lock()
                .iter()
                .any(|m| m.contains("消息批量写入失败"))
        );
    }
}
