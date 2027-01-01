//! A job's private store has neither a database nor a body-file directory.
//! Only explicitly requested bounded text previews are returned while it is live.
use super::diagnostics::{DiagnosticRow, diagnostic_url};
use super::{CaptureRequest, CaptureStore, HistoryPolicy};
use crate::settings::strip_port;
use mercury_core::Context;
use serde::Serialize;
use std::cmp::Reverse;
use std::sync::{Arc, OnceLock};
use tokio_util::sync::CancellationToken;

pub(crate) const TASK_MAX_BYTES: i64 = 128 << 20;
pub(crate) const TASK_MAX_SESSIONS: usize = 5_000;
const PREVIEW_BYTES: usize = 16 << 10;

pub(crate) struct TaskLimits {
    pub host: String,
    pub max_sessions: usize,
    pub quota: Arc<TaskQuota>,
}

#[derive(Clone, Copy)]
pub(crate) enum QuotaReason {
    Sessions,
    Storage,
}

#[derive(Default)]
pub(crate) struct TaskQuota {
    reason: OnceLock<QuotaReason>,
    reached: CancellationToken,
}

impl TaskQuota {
    pub(super) fn notify(&self, reason: QuotaReason) {
        if self.reason.set(reason).is_ok() {
            self.reached.cancel();
        }
    }

    pub(crate) fn full(&self) -> bool {
        self.reached.is_cancelled()
    }

    pub(crate) async fn wait(&self) -> QuotaReason {
        self.reached.cancelled().await;
        *self
            .reason
            .get()
            .expect("quota reason precedes notification")
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskRow {
    #[serde(flatten)]
    summary: DiagnosticRow,
    protocol: String,
    ws_message_count: usize,
}

impl TaskRow {
    fn from_request(row: &CaptureRequest) -> Self {
        Self {
            summary: DiagnosticRow::from_request(row),
            protocol: match row.protocol.as_str() {
                "HTTP" | "HTTPS" | "WebSocket" | "SSE" => row.protocol.clone(),
                _ => String::new(),
            },
            ws_message_count: row.ws_message_count,
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<Self>() + self.heap_bytes()
    }

    fn heap_bytes(&self) -> usize {
        self.summary.id.capacity()
            + self.summary.url.capacity()
            + self.summary.method.capacity()
            + self.summary.http_version.capacity()
            + self.summary.content_type.capacity()
            + self.protocol.capacity()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskPage {
    pub items: Vec<TaskRow>,
    next_before: i64,
    has_more: bool,
}

impl TaskPage {
    fn new(items: Vec<TaskRow>, has_more: bool) -> Self {
        let next_before = items.last().map_or(0, |row| row.summary.seq);
        Self {
            items,
            next_before,
            has_more,
        }
    }

    pub(crate) fn from_saved(rows: &[TaskRow], before: i64, limit: usize) -> Self {
        let start = rows.partition_point(|row| before > 0 && row.summary.seq >= before);
        let end = (start + limit).min(rows.len());
        Self::new(rows[start..end].to_vec(), end < rows.len())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskPreview {
    request: String,
    response: String,
    request_truncated: bool,
    response_truncated: bool,
}

fn preview(text: &str, truncated: bool) -> (String, bool) {
    let end = text.floor_char_boundary(PREVIEW_BYTES);
    (text[..end].to_owned(), truncated || text.len() > end)
}

/// Retain an allowlist at the write boundary. In particular, truncating a
/// String in place would leave the full allocation in memory. The original
/// wire sizes are independent of the retained preview and remain reportable.
pub(super) fn retain_preview(row: CaptureRequest) -> CaptureRequest {
    let mut item = TaskRow::from_request(&row);
    let url = diagnostic_url(&item.summary.url);
    item.summary.url = if url.len() <= 2048 {
        url
    } else {
        String::new()
    };
    let (request_body, request_body_truncated) =
        preview(&row.request_body, row.request_body_truncated);
    let (response_body, response_body_truncated) =
        preview(&row.response_body, row.response_body_truncated);
    // Include the two ID copies in the order and lookup indexes, and reserve
    // space for the fixed error marker even if a stream fails at finalization.
    let stored_bytes = size_of::<CaptureRequest>()
        + item.heap_bytes()
        + 2 * (size_of::<String>() + item.summary.id.len())
        + request_body.capacity()
        + response_body.capacity()
        + "failed".len();
    CaptureRequest {
        id: item.summary.id,
        seq: row.seq,
        method: item.summary.method,
        url: item.summary.url,
        protocol: item.protocol,
        http_version: item.summary.http_version,
        content_type: item.summary.content_type,
        status_code: row.status_code,
        timestamp: row.timestamp,
        duration: row.duration,
        timings: row.timings,
        streaming: row.streaming,
        error: if row.error.is_empty() {
            String::new()
        } else {
            "failed".into()
        },
        request_size: row.request_size,
        response_size: row.response_size,
        total_size: row.total_size,
        ws_message_count: row.ws_message_count.max(row.ws_messages.len()),
        request_body,
        request_body_truncated,
        response_body,
        response_body_truncated,
        memory_only_bodies: true,
        stored_bytes: stored_bytes as i64,
        ..Default::default()
    }
}

impl CaptureStore {
    pub(crate) fn temporary(ctx: Context, limits: TaskLimits) -> Self {
        Self::new_store(
            ctx,
            None,
            HistoryPolicy {
                persist_bodies: false,
                ..Default::default()
            },
            String::new(),
            Some(limits),
        )
    }

    pub(crate) fn is_temporary(&self) -> bool {
        self.temporary.is_some()
    }

    pub(crate) fn task_quota(&self) -> Option<&TaskQuota> {
        self.temporary.as_ref().map(|limits| limits.quota.as_ref())
    }

    pub(crate) fn accepts_host(&self, host: &str) -> bool {
        self.temporary.as_ref().is_none_or(|task| {
            if task.host.is_empty() {
                return true;
            }
            let host = strip_port(host);
            let host = host.strip_suffix('.').unwrap_or(&host);
            host == task.host
                || (host.contains(':')
                    && host
                        .parse::<std::net::Ipv6Addr>()
                        .is_ok_and(|ip| ip.to_string() == task.host))
        })
    }

    /// SSE supplies an append-only prefix. Do not keep the complete raw sample
    /// or its event timeline in addition to the live forwarding task.
    pub(super) fn update_task_preview(
        &self,
        row: &mut CaptureRequest,
        body: &[u8],
        plain_sse: bool,
    ) -> bool {
        if row.response_body_truncated && row.response_body.len() >= PREVIEW_BYTES - 3 {
            return true;
        }
        let bytes = &body[..body.len().min(PREVIEW_BYTES)];
        let bytes = if plain_sse {
            super::complete_sse_prefix(bytes)
        } else {
            bytes
        };
        let text = crate::types::encode_body_preview(bytes);
        let (next, truncated) = preview(&text, body.len() > PREVIEW_BYTES);
        let cost = row.stored_bytes - row.response_body.capacity() as i64 + next.capacity() as i64;
        if !self.fits_budget(row.stored_bytes, cost) {
            return true;
        }
        row.response_body = next;
        row.stored_bytes = cost;
        truncated
    }

    pub(crate) fn task_page(&self, before: i64, limit: usize) -> TaskPage {
        let state = self.sessions.read();
        let mut rows: Vec<_> = state
            .by_id
            .values()
            .filter(|row| before <= 0 || row.seq < before)
            .collect();
        let newest = |row: &&CaptureRequest| Reverse(row.seq);
        let has_more = rows.len() > limit;
        if has_more {
            rows.select_nth_unstable_by_key(limit, newest);
            rows.truncate(limit);
        }
        rows.sort_unstable_by_key(newest);
        let items = rows.into_iter().map(TaskRow::from_request).collect();
        TaskPage::new(items, has_more)
    }

    pub(crate) fn task_preview(&self, id: &str) -> Option<TaskPreview> {
        let state = self.sessions.read();
        let row = state.by_id.get(id)?;
        Some(TaskPreview {
            request: row.request_body.clone(),
            response: row.response_body.clone(),
            request_truncated: row.request_body_truncated,
            response_truncated: row.response_body_truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn fixture(dir: &tempfile::TempDir, max_sessions: usize) -> CaptureStore {
        CaptureStore::temporary(
            Context::new(dir.path().join("unused")),
            TaskLimits {
                host: String::new(),
                max_sessions,
                quota: Arc::default(),
            },
        )
    }

    #[test]
    fn concurrent_admission_is_capped_and_does_not_evict_an_earlier_session() {
        let tmp = tempfile::tempdir().unwrap();
        let store = fixture(&tmp, 3);
        let count = std::thread::scope(|scope| {
            let threads = (0..16)
                .map(|i| {
                    let store = &store;
                    scope.spawn(move || {
                        store.upsert(CaptureRequest {
                            id: i.to_string(),
                            ..Default::default()
                        })
                    })
                })
                .collect::<Vec<_>>();
            threads
                .into_iter()
                .filter_map(|h| h.join().unwrap())
                .count()
        });
        assert_eq!(count, 3);
        assert_eq!(store.session_count(), 3);
        assert!(matches!(
            store.task_quota().unwrap().reason.get(),
            Some(QuotaReason::Sessions)
        ));
        assert!(!store.writes_history());
        assert!(!store.persist_bodies());
        assert!(!tmp.path().join("unused").exists());
    }

    #[test]
    fn live_state_keeps_only_the_public_summary_and_bounded_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let store = fixture(&tmp, 10);
        let large = "私".repeat(200_000);
        let sample = CaptureRequest {
            id: "one".into(),
            url: "http://user@example.invalid/a?private=1".into(),
            path: "/a?private=1".into(),
            headers: [("X-Test".into(), large.clone())].into(),
            error: large.clone(),
            method: large.clone(),
            content_type: format!("text/plain; {large}"),
            request_body: large.clone(),
            req_body_raw: large.as_bytes().to_vec(),
            response_body: large.clone(),
            resp_body_raw: large.as_bytes().to_vec(),
            response_size: large.len(),
            ..Default::default()
        };
        store.upsert(sample).unwrap();
        let state = store.sessions.read();
        let row = &state.by_id["one"];
        assert_eq!(row.url, "http://example.invalid/a");
        assert_eq!(row.content_type, "text/plain");
        assert_eq!(row.method, "OTHER");
        assert_eq!(row.response_size, large.len());
        assert!(row.path.is_empty() && row.headers.is_empty() && row.error.len() < 16);
        assert_eq!(
            row.req_body_raw.capacity() + row.resp_body_raw.capacity(),
            0
        );
        assert!(row.request_body_truncated && row.response_body_truncated);
        for preview in [&row.request_body, &row.response_body] {
            assert!(preview.capacity() <= PREVIEW_BYTES);
            assert!(preview.len() >= PREVIEW_BYTES - 3 && large.starts_with(preview));
        }
        let minimum =
            size_of::<CaptureRequest>() + row.request_body.len() + row.response_body.len();
        assert!(store.store_bytes() >= minimum as i64 && store.store_bytes() < 40 * 1024);
    }

    #[test]
    fn live_stream_previews_are_bounded_and_ws_frames_only_update_counters() {
        use crate::types::{SseStats, WsFrame};
        let tmp = tempfile::tempdir().unwrap();
        let store = fixture(&tmp, 10);
        let stats = SseStats {
            timeline: (0..1000).collect(),
            ..Default::default()
        };
        let streaming = store
            .upsert(CaptureRequest {
                id: "s".into(),
                streaming: true,
                protocol: "SSE".into(),
                ..Default::default()
            })
            .unwrap();
        let large = "私".repeat(200_000);
        store
            .update_stream_progress(
                "s",
                super::super::StreamProgress {
                    preview: Some(large.as_bytes()),
                    stats: Some(&stats),
                    wire_bytes: large.len(),
                    ..Default::default()
                },
            )
            .unwrap();
        let preview = store.task_preview("s").unwrap();
        assert!(preview.response_truncated && large.starts_with(&preview.response));
        assert!(preview.response.len() >= PREVIEW_BYTES - 3);
        {
            let state = store.sessions.read();
            let row = &state.by_id["s"];
            assert!(row.sse_stats.is_none() && row.resp_body_raw.capacity() == 0);
            assert_eq!(row.response_size, large.len());
            assert_eq!(row.stored_bytes, store.store_bytes());
            assert!(row.stored_bytes < 24 * 1024);
        }
        store
            .finish_stream("s", streaming.seq, |row| {
                row.streaming = false;
                row.response_body = large.clone();
                row.resp_body_raw = large.into_bytes();
            })
            .unwrap();
        assert!(store.store_bytes() < 24 * 1024);

        let ws = store
            .upsert(CaptureRequest {
                id: "w".into(),
                protocol: "WebSocket".into(),
                ..Default::default()
            })
            .unwrap();
        let old = store.store_bytes();
        let frames = (0..2000)
            .map(|index| WsFrame {
                index,
                frame_type: 1,
                from_client: index % 2 == 0,
                timestamp: chrono::Utc::now(),
                size: 200,
                text: "x".repeat(200),
                binary: false,
                content_hex: String::new(),
                truncated: false,
                content_raw: vec![b'x'; 200],
            })
            .collect();
        let summary = store
            .append_ws_batch("w", ws.seq, frames, Default::default())
            .unwrap()
            .unwrap();
        assert_eq!(summary.ws_message_count, 2000);
        assert_eq!(
            (summary.request_size, summary.response_size),
            (200_000, 200_000)
        );
        assert_eq!(summary.ws_retained_count, 0);
        assert_eq!(store.store_bytes(), old);
        assert_eq!(store.sessions.read().by_id["w"].ws_messages.capacity(), 0);
    }

    #[test]
    fn storage_exhaustion_signals_once_and_admits_no_later_requests() {
        let tmp = tempfile::tempdir().unwrap();
        let store = fixture(&tmp, 3);
        store
            .store_bytes
            .store(TASK_MAX_BYTES - 1, Ordering::Relaxed);
        let sample = CaptureRequest {
            id: "one".into(),
            req_body_raw: vec![3; 1024],
            ..Default::default()
        };
        assert!(store.upsert(sample.clone()).is_none());
        assert!(matches!(
            store.task_quota().unwrap().reason.get(),
            Some(QuotaReason::Storage)
        ));
        store.store_bytes.store(0, Ordering::Relaxed);
        assert!(store.upsert(sample).is_none());
        assert_eq!(store.session_count(), 0);
    }
}
