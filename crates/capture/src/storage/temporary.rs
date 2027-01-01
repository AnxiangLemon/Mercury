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
        std::mem::size_of::<Self>() + self.summary.url.len() + self.protocol.len()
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
            task.host.is_empty() || strip_port(host).trim_end_matches('.') == task.host
        })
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
        let mut items: Vec<_> = rows.into_iter().map(TaskRow::from_request).collect();
        drop(state);
        for item in &mut items {
            let url = diagnostic_url(&item.summary.url);
            // Bound the total memory held by completed jobs, including very long paths.
            item.summary.url = if url.len() <= 2048 {
                url
            } else {
                String::new()
            };
        }
        TaskPage::new(items, has_more)
    }

    pub(crate) fn task_preview(&self, id: &str) -> Option<TaskPreview> {
        let state = self.sessions.read();
        let row = state.by_id.get(id)?;
        let (request, request_truncated) = preview(&row.request_body, row.request_body_truncated);
        let (response, response_truncated) =
            preview(&row.response_body, row.response_body_truncated);
        Some(TaskPreview {
            request,
            response,
            request_truncated,
            response_truncated,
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
