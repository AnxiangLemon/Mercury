//! On-demand performance snapshots. Never clone a full request, open a body
//! file, or add these fields to the high-frequency capture summary channel.
use super::CaptureStore;
use crate::types::{CaptureRequest, CaptureTimings};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Reverse;
use url::{Position, Url};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticPage {
    items: Vec<DiagnosticRow>,
    next_before: i64,
    has_more: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticRow {
    pub(super) id: String,
    pub(super) seq: i64,
    timestamp: DateTime<Utc>,
    pub(super) method: String,
    pub(super) url: String,
    pub(super) http_version: String,
    status_code: i32,
    failed: bool,
    duration: i64,
    streaming: bool,
    timings: Option<CaptureTimings>,
    request_size: usize,
    response_size: usize,
    total_size: usize,
    pub(super) content_type: String,
}

impl DiagnosticRow {
    pub(super) fn from_request(row: &CaptureRequest) -> Self {
        let address = row.url.split(['?', '#']).next().unwrap_or_default();
        let mime = row
            .content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim();
        Self {
            id: row.id.clone(),
            seq: row.seq,
            timestamp: row.timestamp,
            method: match row.method.as_str() {
                "GET" | "HEAD" | "OPTIONS" | "POST" | "PUT" | "PATCH" | "DELETE" | "TRACE"
                | "CONNECT" => row.method.clone(),
                _ => "OTHER".to_owned(),
            },
            // URL parsing runs after the store read lock has been released.
            url: if address.len() <= 16 * 1024 {
                address.to_owned()
            } else {
                String::new()
            },
            http_version: match row.http_version.as_str() {
                "HTTP1" | "HTTP2" | "HTTP3" | "HTTP/1.0" | "HTTP/1.1" | "HTTP/2" | "HTTP/2.0"
                | "HTTP/3" | "h2" | "h3" => row.http_version.clone(),
                _ => String::new(),
            },
            status_code: row.status_code,
            failed: !row.error.is_empty(),
            duration: row.duration,
            streaming: row.streaming,
            timings: row.timings,
            request_size: row.request_size,
            response_size: row.response_size,
            total_size: row.total_size,
            content_type: if mime.len() <= 255
                && mime.contains('/')
                && mime
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/.+-_".contains(&b))
            {
                mime.to_owned()
            } else {
                String::new()
            },
        }
    }
}

pub(super) fn diagnostic_url(address: &str) -> String {
    let Ok(parsed) = Url::parse(address) else {
        return String::new();
    };
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") || !parsed.has_host() {
        return String::new();
    }
    format!(
        "{}://{}",
        parsed.scheme(),
        &parsed[Position::BeforeHost..Position::AfterPath]
    )
}

#[derive(Deserialize)]
struct WorkspaceKey<'a> {
    id: &'a str,
    seq: i64,
    timestamp: DateTime<Utc>,
}

impl CaptureStore {
    /// Read only the referenced sessions. A replacement with the same ID must
    /// never supply an address or status for a saved workspace entry.
    pub(crate) fn workspace_summaries(&self, keys: &[Value]) -> Result<Vec<DiagnosticRow>, String> {
        if keys.len() > 500 {
            return Err("工作区每批最多读取 500 条会话".into());
        }
        if !self.history_load_error().is_empty() {
            return Err("抓包历史恢复失败，暂时无法核对工作区会话".into());
        }
        let keys = keys
            .iter()
            .map(WorkspaceKey::deserialize)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "工作区会话引用格式无效")?;
        let state = self.sessions.read();
        let mut items: Vec<_> = keys
            .iter()
            .filter_map(|key| {
                let row = state.by_id.get(key.id)?;
                (row.seq == key.seq && row.timestamp == key.timestamp)
                    .then(|| DiagnosticRow::from_request(row))
            })
            .collect();
        drop(state);
        for item in &mut items {
            item.url = diagnostic_url(&item.url);
        }
        Ok(items)
    }

    pub(crate) fn diagnostic_page(&self, before: i64, limit: usize, focus: &str) -> DiagnosticPage {
        let limit = limit.clamp(1, 500);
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
        let next_before = rows.last().map_or(0, |row| row.seq);
        // A jump from older Sniff history adds one pinned row, without skipping
        // the sessions between it and the first page on the next fetch.
        if before <= 0
            && !focus.is_empty()
            && let Some(row) = state.by_id.get(focus)
            && row.seq < next_before
        {
            rows.insert(0, row);
        }
        let mut items: Vec<_> = rows.into_iter().map(DiagnosticRow::from_request).collect();
        drop(state);
        for item in &mut items {
            item.url = diagnostic_url(&item.url);
        }
        DiagnosticPage {
            items,
            next_before,
            has_more,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mercury_core::Context;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn workspace_reads_only_matching_references_and_never_loads_bodies() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let timestamp = Utc::now();
        for seq in 1..=3 {
            store
                .upsert(CaptureRequest {
                    id: seq.to_string(),
                    seq,
                    timestamp,
                    url: format!("https://hidden@example.test/{seq}?hidden"),
                    request_body: "hidden".into(),
                    response_body: "hidden".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        let revision = store.revision();
        let key = |n: i64| json!({"id": n.to_string(), "seq": n, "timestamp": timestamp});
        let wrong_seq = json!({"id": "2", "seq": 9, "timestamp": timestamp});
        let changed = json!({"id": "2", "seq": 2, "timestamp": "2000-01-01T00:00:00Z"});
        let rows = store
            .workspace_summaries(&[key(3), wrong_seq, changed, key(8), key(1)])
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].url, "https://example.test/3");
        assert_eq!(rows[1].id, "1");
        assert!(!serde_json::to_string(&rows).unwrap().contains("hidden"));
        assert!(store.workspace_summaries(&[]).unwrap().is_empty());
        assert!(store.workspace_summaries(&[json!({"id":"1"})]).is_err());
        assert!(store.workspace_summaries(&vec![key(1); 501]).is_err());
        assert_eq!(store.revision(), revision);
        store.delete("1");
        assert!(store.workspace_summaries(&[key(1)]).unwrap().is_empty());
        *store.load_error.write() = "unavailable".into();
        assert!(store.workspace_summaries(&[key(3)]).is_err());
    }

    #[test]
    fn snapshots_include_phases_but_omit_payloads_and_url_parameters() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        store
            .upsert(CaptureRequest {
                id: "one".into(),
                url: "https://private:private@[::1]:8888/a?key=private#private".into(),
                http_version: "HTTP2".into(),
                method: "POST".into(),
                content_type: "application/json; boundary=private".into(),
                headers: BTreeMap::from([("X-Test".to_owned(), "private".to_owned())]),
                req_body_raw: b"private".to_vec(),
                response_body: "private".into(),
                app_name: "private".into(),
                error: "private".into(),
                status_code: 200,
                duration: 42,
                timings: Some(CaptureTimings {
                    wait: 42,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        let revision = store.revision();
        let result = serde_json::to_value(store.diagnostic_page(0, 500, "one")).unwrap();
        assert_eq!(result["items"].as_array().unwrap().len(), 1);
        let row = &result["items"][0];
        assert_eq!(row["url"], "https://[::1]:8888/a");
        assert_eq!(row["contentType"], "application/json");
        assert_eq!(row["timings"]["wait"], 42);
        assert_eq!(row["statusCode"], 200);
        assert_eq!(row["failed"], true);
        assert!(!result.to_string().contains("private"));
        assert_eq!(store.revision(), revision);
        assert!(store.get_raw_session("one").unwrap().url.contains("?key="));
        assert_eq!(diagnostic_url("file:///private"), "");
        assert_eq!(
            diagnostic_url("wss://example.invalid/feed#a"),
            "wss://example.invalid/feed"
        );
    }

    #[test]
    fn focused_history_does_not_advance_the_pagination_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        for n in 1..=5 {
            store
                .upsert(CaptureRequest {
                    id: n.to_string(),
                    seq: n,
                    ..Default::default()
                })
                .unwrap();
        }
        let ids = |page: &DiagnosticPage| page.items.iter().map(|r| r.seq).collect::<Vec<_>>();
        let top = store.diagnostic_page(0, 2, "1");
        assert_eq!(ids(&top), [1, 5, 4]);
        assert!(top.has_more);
        let second = store.diagnostic_page(top.next_before, 2, "1");
        assert_eq!(ids(&second), [3, 2]);
        let last = store.diagnostic_page(second.next_before, 2, "");
        assert_eq!(ids(&last), [1]);
        assert!(!last.has_more);
        store.delete("1");
        assert_eq!(ids(&store.diagnostic_page(0, 2, "1")), [5, 4]);
    }
}
