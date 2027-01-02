mod changes;
mod diagnostics;
mod export;
pub mod har;
pub mod search;
pub(crate) mod temporary;
mod ws_frames;

use crate::types::{
    BODY_PREVIEW_LIMIT, CapturePage, CapturePartChunk, CaptureRequest, CaptureSummary,
    DETAIL_INLINE_BODY_LIMIT, DissectPatch, MAX_CAPTURE_SESSIONS, MAX_CAPTURE_STORE_BYTES,
    MAX_HISTORY_LIMIT, WsFrame, content_category, encode_body_preview, format_http_request_raw,
    format_http_response_raw, is_binary_body, is_sensitive_header, latin1_preview, status_class,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use mercury_core::{Context, atomic_write};
use parking_lot::RwLock;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const SESSION_DB_FILE: &str = "sniff-sessions-v2.db";
const BODY_DIR_NAME: &str = "sniff-bodies-v2";
const HISTORY_POLICY_FILE: &str = "history-retention.json";
const EXPORT_SCHEMA_SNIFF: &str = "mercury-sniff-sessions";
const PERSIST_VERSION: i32 = 3;
const DEFAULT_CHUNK_BYTES: usize = 4 << 20;
const MAX_CHUNK_BYTES: usize = 8 << 20;

#[derive(Default)]
pub(crate) struct StreamProgress<'a> {
    pub duration: i64,
    pub wire_bytes: usize,
    pub truncated: bool,
    pub preview: Option<&'a [u8]>,
    pub stats: Option<&'a crate::types::SseStats>,
    pub first_body: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedWsFrame {
    index: usize,
    #[serde(rename = "type")]
    frame_type: i32,
    from_client: bool,
    timestamp: DateTime<Utc>,
    size: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    text: String,
    #[serde(default)]
    binary: bool,
    #[serde(default)]
    truncated: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    content_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedSession {
    id: String,
    seq: i64,
    method: String,
    url: String,
    host: String,
    path: String,
    scheme: String,
    protocol: String,
    http_version: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    response_headers: BTreeMap<String, String>,
    #[serde(default)]
    request_body: String,
    #[serde(default)]
    response_body: String,
    #[serde(default)]
    request_raw: String,
    #[serde(default)]
    response_raw: String,
    #[serde(default)]
    request_body_on_disk: bool,
    #[serde(default)]
    response_body_on_disk: bool,
    #[serde(default)]
    request_file: String,
    #[serde(default)]
    response_file: String,
    #[serde(default)]
    request_body_lazy: bool,
    #[serde(default)]
    response_body_lazy: bool,
    #[serde(default)]
    request_body_binary: bool,
    #[serde(default)]
    response_body_binary: bool,
    #[serde(default)]
    request_body_truncated: bool,
    #[serde(default)]
    response_body_truncated: bool,
    #[serde(default)]
    request_body_decoded: bool,
    #[serde(default)]
    response_body_decoded: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    request_body_decode_failed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    response_body_decode_failed: bool,
    #[serde(default)]
    streaming: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sse_stats: Option<Box<crate::types::SseStats>>,
    status_code: i32,
    #[serde(default)]
    status_class: String,
    #[serde(default)]
    content_type: String,
    #[serde(default)]
    content_category: String,
    timestamp: DateTime<Utc>,
    duration: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timings: Option<crate::types::CaptureTimings>,
    #[serde(default)]
    tunneled: bool,
    #[serde(default)]
    error: String,
    #[serde(default, rename = "serverIP")]
    server_ip: String,
    #[serde(default)]
    client_addr: String,
    #[serde(default)]
    app_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rule_trace: Option<crate::rules::trace::RuleTrace>,
    request_size: usize,
    response_size: usize,
    total_size: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    req_body_b64: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    resp_body_b64: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ws_messages: Vec<PersistedWsFrame>,
    #[serde(default)]
    ws_message_count: usize,
    #[serde(default)]
    ws_revision: u64,
    #[serde(default)]
    ws_truncated_count: usize,
    #[serde(default)]
    ws_dropped_count: usize,
    #[serde(default)]
    dissect_status: String,
    #[serde(default)]
    dissector_id: String,
    #[serde(default)]
    dissect_label: String,
    #[serde(default)]
    dissect_cmd: String,
    #[serde(default)]
    dissect_tags: Vec<String>,
    #[serde(default)]
    dissect_summary: String,
    #[serde(default)]
    dissect_frames: Vec<crate::types::DissectFrameView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistSnapshot {
    #[serde(default)]
    export_schema: String,
    version: i32,
    #[serde(default = "Utc::now")]
    saved_at: DateTime<Utc>,
    #[serde(default)]
    seq_counter: u64,
    sessions: Vec<PersistedSession>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionSource {
    Database,
    Snapshot,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
struct HistoryPolicy {
    limit: usize,
    persist_bodies: bool,
    cleanup_pending: bool,
}

impl Default for HistoryPolicy {
    fn default() -> Self {
        Self {
            limit: 0,
            persist_bodies: true,
            cleanup_pending: false,
        }
    }
}

type OnPruned = Arc<dyn Fn(Vec<String>) + Send + Sync>;

pub(crate) struct StoreUsage {
    pub history_count: usize,
    pub history_limit: usize,
    pub persist_bodies: bool,
    pub bytes: i64,
    pub full: bool,
}

/// Thread-safe HTTP/WS capture session store backed by SQLite + external body files.
pub struct CaptureStore {
    ctx: Context,
    // Private loopback jobs never open or borrow the ordinary history database.
    temporary: Option<temporary::TaskLimits>,
    db: Mutex<Option<Connection>>,
    body_dir: PathBuf,
    sessions: RwLock<StoreState>,
    changes: parking_lot::Mutex<changes::ChangeLog>,
    seq_counter: AtomicU64,
    store_bytes: AtomicI64,
    // Serialize policy changes with admission, file writes and SQLite commits.
    // Readers of the live session list need not wait on ordinary disk writes.
    writer: parking_lot::Mutex<HistoryPolicy>,
    load_error: RwLock<String>,
    cleanup_error: RwLock<String>,
    on_pruned: parking_lot::Mutex<Option<OnPruned>>,
}

#[derive(Default)]
struct StoreState {
    by_id: HashMap<String, CaptureRequest>,
    order: Vec<String>,
}

impl StoreState {
    /// Select the oldest existing rows without altering either live or durable
    /// state. The caller holds the store writer until the transaction commits.
    fn oldest_excess(&self, keep: usize) -> Vec<String> {
        let excess = self.order.len().saturating_sub(keep);
        if excess == 0 {
            return Vec::new();
        }
        let rows = self.order.iter().filter_map(|id| self.by_id.get(id));
        if excess == 1 {
            return rows
                .min_by_key(|r| r.seq)
                .map(|r| r.id.clone())
                .into_iter()
                .collect();
        }
        let mut rows: Vec<_> = rows.collect();
        rows.sort_by_key(|r| r.seq);
        rows.into_iter()
            .take(excess)
            .map(|r| r.id.clone())
            .collect()
    }

    fn remove_pruned(&mut self, ids: &[String]) -> Vec<CaptureRequest> {
        if ids.is_empty() {
            return Vec::new();
        }
        let rows = ids.iter().filter_map(|id| self.by_id.remove(id)).collect();
        self.order.retain(|id| self.by_id.contains_key(id));
        rows
    }
}

impl CaptureStore {
    pub fn open(ctx: Context) -> Self {
        let body_dir = ctx.data_dir.join(BODY_DIR_NAME);
        let _ = fs::create_dir_all(&body_dir);
        let db_path = ctx.data_dir.join(SESSION_DB_FILE);

        let mut load_err = String::new();
        let mut policy = Self::read_history_policy(&ctx).unwrap_or_else(|err| {
            load_err = err;
            HistoryPolicy {
                persist_bodies: false,
                ..Default::default()
            }
        });
        if policy.cleanup_pending {
            policy.persist_bodies = false;
        }
        let db_conn = match init_db(&db_path) {
            Ok(c) => Some(c),
            Err(e) => {
                load_err = format!("打开抓包数据库失败：{e}");
                None
            }
        };

        let store = Self::new_store(ctx, db_conn, policy, load_err, None);
        if let Err(e) = store.restore_from_db(policy.persist_bodies) {
            *store.load_error.write() = e;
        } else if policy.cleanup_pending {
            // The durable marker is only cleared after SQLite and file cleanup succeed.
            let _ = store.set_persist_bodies(false);
        }
        store
    }

    fn new_store(
        ctx: Context,
        db: Option<Connection>,
        policy: HistoryPolicy,
        load_err: String,
        temporary: Option<temporary::TaskLimits>,
    ) -> Self {
        Self {
            body_dir: ctx.data_dir.join(BODY_DIR_NAME),
            ctx,
            temporary,
            db: Mutex::new(db),
            sessions: RwLock::new(StoreState::default()),
            changes: parking_lot::Mutex::new(changes::ChangeLog::default()),
            seq_counter: AtomicU64::new(0),
            store_bytes: AtomicI64::new(0),
            writer: parking_lot::Mutex::new(policy),
            load_error: RwLock::new(load_err),
            cleanup_error: RwLock::new(String::new()),
            on_pruned: parking_lot::Mutex::new(None),
        }
    }

    pub(crate) fn writes_history(&self) -> bool {
        self.temporary.is_none() && self.load_error.read().is_empty()
    }

    pub fn set_on_pruned(&self, cb: impl Fn(Vec<String>) + Send + Sync + 'static) {
        *self.on_pruned.lock() = Some(Arc::new(cb));
    }

    pub fn history_load_error(&self) -> String {
        let error = self.load_error.read();
        if error.is_empty() {
            self.cleanup_error.read().clone()
        } else {
            error.clone()
        }
    }

    pub fn body_dir(&self) -> &Path {
        &self.body_dir
    }

    pub fn next_seq(&self) -> i64 {
        (self.seq_counter.fetch_add(1, Ordering::Relaxed) + 1) as i64
    }

    pub fn store_bytes(&self) -> i64 {
        self.store_bytes.load(Ordering::Relaxed)
    }

    pub fn store_full(&self) -> bool {
        self.usage().full
    }

    pub(crate) fn usage(&self) -> StoreUsage {
        let policy = *self.writer.lock();
        let sessions = self.sessions.read();
        let history_count = sessions.order.len();
        let bytes = self.store_bytes();
        let can_prune =
            policy.limit > 0 && history_count >= policy.limit && bytes <= MAX_CAPTURE_STORE_BYTES;
        StoreUsage {
            history_count,
            history_limit: policy.limit,
            persist_bodies: policy.persist_bodies,
            bytes,
            full: !can_prune
                && (bytes >= MAX_CAPTURE_STORE_BYTES || history_count >= MAX_CAPTURE_SESSIONS),
        }
    }

    /// Physical file lengths, independent of the logical quota. Do not open
    /// SQLite or enumerate the directory containing external body files.
    pub(crate) fn database_bytes(&self) -> Option<u64> {
        let dir = &self.ctx.data_dir;
        let db = fs::metadata(dir.join(SESSION_DB_FILE)).ok()?;
        let wal = match fs::metadata(dir.join(format!("{SESSION_DB_FILE}-wal"))) {
            Ok(info) if info.is_file() => info.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            _ => return None,
        };
        db.is_file().then(|| db.len().saturating_add(wal))
    }

    pub fn session_count(&self) -> usize {
        self.sessions.read().order.len()
    }

    pub fn persist_bodies(&self) -> bool {
        self.writer.lock().persist_bodies
    }

    pub fn set_persist_bodies(&self, enabled: bool) -> Result<(), String> {
        let mut policy = self.writer.lock();
        let err = self.load_error.read().clone();
        if !err.is_empty() {
            return Err(format!("历史恢复失败，暂时无法修改正文落盘设置: {err}"));
        }
        if !enabled && policy.persist_bodies {
            let next = HistoryPolicy {
                persist_bodies: false,
                cleanup_pending: true,
                ..*policy
            };
            self.save_policy(next)?;
            *policy = next;
        }
        if policy.cleanup_pending {
            let next = HistoryPolicy {
                cleanup_pending: false,
                ..*policy
            };
            if let Err(err) = self
                .purge_body_history()
                .and_then(|()| self.save_policy(next))
            {
                let msg = format!("已关闭正文落盘，但历史正文清理未完成，请重试：{err}");
                *self.cleanup_error.write() = msg.clone();
                return Err(msg);
            }
            *self.cleanup_error.write() = String::new();
            *policy = next;
        }
        if enabled && !policy.persist_bodies {
            let next = HistoryPolicy {
                persist_bodies: true,
                ..*policy
            };
            self.save_policy(next)?;
            *policy = next;
        }
        Ok(())
    }

    pub fn get_history_limit(&self) -> Result<usize, String> {
        Ok(Self::read_history_policy(&self.ctx)?.limit)
    }

    fn read_history_policy(ctx: &Context) -> Result<HistoryPolicy, String> {
        let path = ctx.data_dir.join(HISTORY_POLICY_FILE);
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(HistoryPolicy::default());
            }
            Err(e) => return Err(format!("读取历史保留设置失败：{e}")),
        };
        let policy: HistoryPolicy =
            serde_json::from_str(&raw).map_err(|e| format!("历史保留设置无效：{e}"))?;
        if policy.limit > MAX_HISTORY_LIMIT {
            return Err("无效的历史保留条数".into());
        }
        Ok(policy)
    }

    fn save_policy(&self, policy: HistoryPolicy) -> Result<(), String> {
        let path = self.ctx.data_dir.join(HISTORY_POLICY_FILE);
        let bytes = serde_json::to_vec(&policy).map_err(|e| format!("序列化保留设置失败：{e}"))?;
        atomic_write(&path, &bytes)
    }

    pub fn set_history_limit(&self, limit: usize) -> Result<(), String> {
        let err = self.history_load_error();
        if !err.is_empty() {
            return Err(format!("历史恢复失败，无法修改保留设置: {err}"));
        }
        if limit > MAX_HISTORY_LIMIT {
            return Err(format!("保留条数应在 0 到 {MAX_HISTORY_LIMIT} 之间"));
        }
        let mut policy = self.writer.lock();
        let next = HistoryPolicy { limit, ..*policy };
        self.save_policy(next)?;
        *policy = next;
        let removed = if limit > 0 {
            self.sessions.read().oldest_excess(limit)
        } else {
            Vec::new()
        };
        if !removed.is_empty() {
            self.commit_pruning(None, &removed)?;
            let rows = {
                let mut st = self.sessions.write();
                let rows = st.remove_pruned(&removed);
                for req in &rows {
                    self.note_change(&req.id);
                }
                rows
            };
            for row in &rows {
                self.store_bytes
                    .fetch_sub(row.stored_bytes, Ordering::Relaxed);
                self.remove_body_files(row);
            }
        }
        drop(policy);
        self.notify_pruned(removed);
        Ok(())
    }

    // Use a fresh file so a failed update never overwrites the committed body.
    // Live traffic relies on the OS page cache (matching SQLite synchronous=NORMAL)
    // to avoid per-response hardware fsync stalls; explicit imports sync to disk.
    fn spill_body_file(&self, part: &str, data: &[u8], sync: bool) -> Result<String, String> {
        let name = format!("{}-{part}.bin", uuid::Uuid::new_v4().simple());
        let path = self.body_dir.join(&name);
        // The SQLite commit publishes this file. A crash before the commit
        // leaves a recognizable orphan, not a temporary file of unknown origin.
        let mut file = File::create_new(&path).map_err(|e| format!("创建正文文件失败：{e}"))?;
        let written = file
            .write_all(data)
            .and_then(|()| if sync { file.sync_all() } else { Ok(()) });
        if let Err(e) = written {
            drop(file);
            let _ = fs::remove_file(path);
            return Err(format!("写入正文文件失败：{e}"));
        }
        Ok(name)
    }

    // Every staged file has a fresh name. Publish its reference only on commit,
    // and discard just this operation's files on any write or transaction error.
    fn with_staged_bodies(
        &self,
        write: impl FnOnce(&mut Vec<String>) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut created = Vec::new();
        if let Err(err) = write(&mut created) {
            for name in created {
                let _ = fs::remove_file(self.body_dir.join(name));
            }
            return Err(err);
        }
        Ok(())
    }

    fn spill_large_bodies(
        &self,
        req: &mut CaptureRequest,
        created: &mut Vec<String>,
        sync: bool,
    ) -> Result<(), String> {
        if req.memory_only_bodies {
            return Ok(());
        }
        if req.req_body_file.is_none() && req.req_body_raw.len() > BODY_PREVIEW_LIMIT {
            let file = self.spill_body_file("req", &req.req_body_raw, sync)?;
            created.push(file.clone());
            req.request_body = encode_body_preview(&req.req_body_raw);
            req.request_body_binary = is_binary_body(&req.req_body_raw);
            req.request_body_lazy = true;
            req.req_body_file = Some(file);
            req.body_file_bytes += req.req_body_raw.len();
            req.req_body_raw = Vec::new();
        }
        if req.resp_body_file.is_none() && req.resp_body_raw.len() > BODY_PREVIEW_LIMIT {
            let file = self.spill_body_file("resp", &req.resp_body_raw, sync)?;
            created.push(file.clone());
            req.response_body = encode_body_preview(&req.resp_body_raw);
            req.response_body_binary = is_binary_body(&req.resp_body_raw);
            req.response_body_lazy = true;
            req.resp_body_file = Some(file);
            req.body_file_bytes += req.resp_body_raw.len();
            req.resp_body_raw = Vec::new();
        }
        Ok(())
    }

    pub fn upsert(&self, req: CaptureRequest) -> Option<CaptureSummary> {
        self.store_request(req, false, self.writer.lock())
    }

    /// Finalize a live stream only if it hasn't been deleted, cleared or pruned.
    pub fn update_existing(&self, req: CaptureRequest) -> Option<CaptureSummary> {
        self.store_request(req, true, self.writer.lock())
    }

    /// Replace a live stream's response using the latest upload and body policy.
    /// The callback only assigns the already prepared final response.
    pub(crate) fn finish_stream(
        &self,
        id: &str,
        seq: i64,
        finish: impl FnOnce(&mut CaptureRequest),
    ) -> Option<CaptureSummary> {
        // Pin the session and its body-file ownership through commit. Disabling
        // persistence can otherwise move a large upload back into memory here.
        let policy = self.writer.lock();
        let mut req = {
            let mut st = self.sessions.write();
            let row = st.by_id.get_mut(id)?;
            if row.seq != seq || !row.streaming {
                return None;
            }
            // Don't copy the outgoing sample just to overwrite it. Keep it in
            // the live row for readers and for the existing quota fallback.
            let raw = std::mem::take(&mut row.resp_body_raw);
            let preview = std::mem::take(&mut row.response_body);
            let req = row.clone();
            row.resp_body_raw = raw;
            row.response_body = preview;
            req
        };
        finish(&mut req);
        if req.id != id || req.seq != seq {
            return None;
        }
        self.store_request(req, true, policy)
    }

    fn fits_budget(&self, old: i64, new: i64) -> bool {
        if new <= old {
            return true;
        }
        let total = self.store_bytes().saturating_sub(old).saturating_add(new);
        if let Some(quota) = self.task_quota() {
            if total >= temporary::TASK_MAX_BYTES {
                quota.notify(temporary::QuotaReason::Storage);
            }
            return total <= temporary::TASK_MAX_BYTES;
        }
        total <= MAX_CAPTURE_STORE_BYTES
    }

    fn store_request(
        &self,
        mut req: CaptureRequest,
        existing_only: bool,
        policy: parking_lot::MutexGuard<'_, HistoryPolicy>,
    ) -> Option<CaptureSummary> {
        let (old_bytes, finalizing, pruned, replace_frames) = {
            let state = self.sessions.read();
            let old = state.by_id.get(&req.id);
            if old.is_none() && existing_only {
                return None;
            }
            if let Some(task) = &self.temporary
                && old.is_none()
                && (task.quota.full() || state.order.len() >= task.max_sessions)
            {
                return None;
            }
            req.memory_only_bodies |=
                !policy.persist_bodies || old.is_some_and(|r| r.memory_only_bodies);
            if let Some(prev) = old {
                if req.seq <= 0 {
                    req.seq = prev.seq;
                } else if existing_only && req.seq != prev.seq {
                    return None;
                }
                // Only accept references already owned by this session.
                if (req.req_body_file.is_some() && req.req_body_file != prev.req_body_file)
                    || (req.resp_body_file.is_some() && req.resp_body_file != prev.resp_body_file)
                {
                    return None;
                }
            } else if req.req_body_file.is_some() || req.resp_body_file.is_some() {
                return None;
            }
            let pruned = if old.is_none() && policy.limit > 0 {
                state.oldest_excess(policy.limit - 1)
            } else {
                Vec::new()
            };
            if old.is_none()
                && state.order.len().saturating_sub(pruned.len()) >= MAX_CAPTURE_SESSIONS
            {
                return None;
            }
            let mut credit = old.map_or(0, |r| r.stored_bytes);
            for id in &pruned {
                let victim = state.by_id.get(id)?;
                if req.seq > 0 && req.seq < victim.seq {
                    // An out-of-order completion would itself be the oldest.
                    return None;
                }
                credit = credit.saturating_add(victim.stored_bytes);
            }
            (
                credit,
                existing_only && old.is_some_and(|r| r.streaming),
                pruned,
                old.is_some_and(|r| !r.ws_messages.is_empty()),
            )
        };
        if req.ws_messages.len() > ws_frames::MAX_RETAINED {
            return None;
        }
        if self.is_temporary() {
            req = temporary::retain_preview(req);
        } else {
            ws_frames::prepare_full(&mut req).ok()?;
            req.body_file_bytes = self.file_bytes(&req);
            req.stored_bytes = req.stored_bytes_with_ws(req.ws_retained_bytes);
        }
        if finalizing && !self.fits_budget(old_bytes, req.stored_bytes) {
            drop_sse_timeline(&mut req);
        }
        let over_quota = !self.fits_budget(old_bytes, req.stored_bytes);
        if finalizing {
            let st = self.sessions.read();
            let prev = st.by_id.get(&req.id)?;
            if over_quota {
                // Finalize the admitted sample even if the full response won't
                // fit. Readers must see the actual byte count and a closed stream.
                let mut retained = prev.clone();
                finish_truncated(&mut retained, &req);
                req = retained;
            } else {
                // The forwarding task holds the original, pre-dissection request.
                req.streaming = false;
                req.dissect_status.clone_from(&prev.dissect_status);
                req.dissector_id.clone_from(&prev.dissector_id);
                req.dissect_label.clone_from(&prev.dissect_label);
                req.dissect_cmd.clone_from(&prev.dissect_cmd);
                req.dissect_tags.clone_from(&prev.dissect_tags);
                req.dissect_summary.clone_from(&prev.dissect_summary);
                req.dissect_frames.clone_from(&prev.dissect_frames);
            }
        } else if over_quota {
            return None;
        }
        if req.seq <= 0 {
            req.seq = self.next_seq();
        } else {
            self.seq_counter
                .fetch_max(req.seq as u64, Ordering::Relaxed);
        }
        if !self.is_temporary() && req.status_class.is_empty() && req.status_code > 0 {
            req.status_class = status_class(req.status_code);
        }
        if !self.is_temporary() && req.content_category.is_empty() {
            req.content_category = content_category(&req.content_type);
        }

        if self.writes_history() {
            let result = self.with_staged_bodies(|created| {
                self.spill_large_bodies(&mut req, created, false)?;
                if pruned.is_empty() {
                    self.persist_one(
                        &req,
                        !req.memory_only_bodies,
                        replace_frames || !req.ws_messages.is_empty(),
                    )
                } else {
                    self.commit_pruning(Some(&req), &pruned)
                }
            });
            if let Err(err) = result {
                let summary = if finalizing {
                    let mut st = self.sessions.write();
                    let prev = st.by_id.get_mut(&req.id)?;
                    let old = prev.stored_bytes;
                    finish_truncated(prev, &req);
                    self.store_bytes
                        .fetch_add(prev.stored_bytes - old, Ordering::Relaxed);
                    prev.revision = self.note_change(&prev.id);
                    Some(prev.to_summary())
                } else {
                    None
                };
                drop(policy);
                self.ctx.emit("sniff-capture-warn", serde_json::json!(err));
                return summary;
            }
        }
        let (old, evicted, summary) = {
            let mut st = self.sessions.write();
            let evicted = st.remove_pruned(&pruned);
            for victim in &evicted {
                self.note_change(&victim.id);
            }
            req.revision = self.note_change(&req.id);
            let summary = req.to_summary();
            let new_bytes = req.stored_bytes;
            let key = req.id.clone();
            if let Some(prev) = st.by_id.get_mut(&key) {
                if prev.req_body_file == req.req_body_file {
                    prev.req_body_file = None;
                }
                if prev.resp_body_file == req.resp_body_file {
                    prev.resp_body_file = None;
                }
            } else {
                st.order.push(key.clone());
                if let Some(task) = &self.temporary
                    && st.order.len() >= task.max_sessions
                {
                    task.quota.notify(temporary::QuotaReason::Sessions);
                }
            }
            self.store_bytes
                .fetch_add(new_bytes - old_bytes, Ordering::Relaxed);
            (st.by_id.insert(key, req), evicted, summary)
        };
        if let Some(old) = old {
            self.remove_body_files(&old);
        }
        for row in &evicted {
            self.remove_body_files(row);
        }
        drop(policy);
        self.notify_pruned(pruned);
        if over_quota {
            self.ctx.emit(
                "sniff-capture-warn",
                serde_json::json!("抓包存储空间不足，已保留已接收的正文片段并标记为截断"),
            );
        }
        Some(summary)
    }

    /// Throttled stream progress only touches live state. The final body is
    /// persisted once by update_existing, never once per SSE chunk.
    /// `preview` is the cumulative, append-only sample. Only the inline text
    /// is capped at BODY_PREVIEW_LIMIT. Chunk readers can read the whole sample.
    pub fn update_progress(
        &self,
        id: &str,
        duration: i64,
        wire_bytes: usize,
        truncated: bool,
        preview: Option<&[u8]>,
    ) -> Option<CaptureSummary> {
        self.update_stream_progress(
            id,
            StreamProgress {
                duration,
                wire_bytes,
                truncated,
                preview,
                ..Default::default()
            },
        )
    }

    pub(crate) fn update_stream_progress(
        &self,
        id: &str,
        progress: StreamProgress<'_>,
    ) -> Option<CaptureSummary> {
        // A progress tick is expendable. Do not stall a Tokio worker behind
        // SQLite, a history purge or a reader doing synchronous disk I/O.
        let _guard = self.writer.try_lock()?;
        let mut st = self.sessions.try_write()?;
        let req = st.by_id.get_mut(id)?;
        if !req.streaming {
            return None;
        }
        let StreamProgress {
            duration,
            wire_bytes,
            mut truncated,
            preview,
            stats,
            first_body,
        } = progress;
        let old = req.stored_bytes;
        let mut retained = old - req.sse_timeline_bytes();
        if self.is_temporary() {
            if let Some(body) = preview {
                truncated |= self.update_task_preview(req, body, stats.is_some_and(|s| !s.encoded));
                retained = req.stored_bytes;
            }
        } else if let Some(body) = preview
            && req.resp_body_file.is_none()
        {
            let prefix = req.resp_body_raw.len();
            let delta = body.get(prefix..)?;
            if !delta.is_empty() {
                let body_cost = req.estimate_with_response(body.len()) - req.sse_timeline_bytes();
                if self.fits_budget(old, body_cost) {
                    req.resp_body_raw.extend_from_slice(delta);
                    if prefix < BODY_PREVIEW_LIMIT {
                        // The raw sample, hex view and quota include every byte.
                        // Only text waits for a complete trailing code point.
                        let preview = if stats
                            .or(req.sse_stats.as_deref())
                            .is_some_and(|s| !s.encoded)
                        {
                            complete_sse_prefix(&body[..body.len().min(BODY_PREVIEW_LIMIT)])
                        } else {
                            body
                        };
                        req.response_body = encode_body_preview(preview);
                    }
                    req.response_body_lazy = body.len() > BODY_PREVIEW_LIMIT;
                    retained = body_cost;
                } else {
                    // The admitted prefix stays readable. A later tick may
                    // catch up if an older session is removed in the meantime.
                    truncated = true;
                }
            }
        }
        if let Some(stats) = stats
            && !self.is_temporary()
        {
            req.sse_stats
                .get_or_insert_with(Box::default)
                .as_mut()
                .clone_from(stats);
        }
        // Recorded times share the history budget, but never displace body bytes.
        req.stored_bytes = retained.saturating_add(req.sse_timeline_bytes());
        if !self.fits_budget(old, req.stored_bytes) {
            drop_sse_timeline(req);
        }
        self.store_bytes
            .fetch_add(req.stored_bytes - old, Ordering::Relaxed);
        if let Some(t) = &mut req.timings {
            t.first_body = t
                .first_body
                .or(first_body)
                .or_else(|| stats.and_then(|s| s.first_byte_ms).map(|ms| ms as i64));
            t.receive = duration
                .saturating_sub(req.duration.saturating_sub(t.receive))
                .max(0);
        }
        req.duration = duration;
        req.response_size = wire_bytes;
        req.total_size = req.request_size.saturating_add(wire_bytes);
        req.response_body_truncated = truncated;
        req.revision = self.note_change(&req.id);
        Some(req.to_summary())
    }

    pub fn patch_dissect(&self, id: &str, patch: DissectPatch) -> Option<CaptureSummary> {
        let policy = self.writer.lock();
        let mut st = self.sessions.write();
        let req = st.by_id.get_mut(id)?;
        if !patch.status.is_empty() {
            req.dissect_status = patch.status;
        }
        if !patch.dissector_id.is_empty() {
            req.dissector_id = patch.dissector_id;
        }
        if !patch.label.is_empty() {
            req.dissect_label = patch.label;
        }
        if !patch.cmd.is_empty() {
            req.dissect_cmd = patch.cmd;
        }
        if let Some(tags) = patch.tags {
            req.dissect_tags = tags;
        }
        if !patch.summary.is_empty() {
            req.dissect_summary = patch.summary;
        }
        if let Some(frames) = patch.frames {
            req.dissect_frames = frames;
        }
        req.revision = self.note_change(&req.id);
        let summary = req.to_summary();
        drop(st);
        self.persist_update(id, policy);
        Some(summary)
    }

    fn persist_update(&self, id: &str, policy: parking_lot::MutexGuard<'_, HistoryPolicy>) {
        if !self.writes_history() {
            return;
        }
        let result = self.sessions.read().by_id.get(id).map(|req| {
            self.persist_one(req, policy.persist_bodies && !req.memory_only_bodies, false)
        });
        drop(policy);
        if let Some(Err(err)) = result {
            self.ctx.emit("sniff-capture-warn", serde_json::json!(err));
        }
    }

    pub fn list_summaries(&self) -> Vec<CaptureSummary> {
        let st = self.sessions.read();
        let mut out: Vec<CaptureSummary> = st
            .order
            .iter()
            .filter_map(|id| st.by_id.get(id).map(CaptureRequest::to_summary))
            .collect();
        out.sort_by_key(|s| s.seq);
        out
    }

    pub fn get_page(&self, before: i64, limit: usize, host: &str) -> CapturePage {
        let limit = if limit == 0 {
            500
        } else {
            limit.min(MAX_CAPTURE_SESSIONS)
        };
        let host_lower = host.trim().to_ascii_lowercase();
        let st = self.sessions.read();
        let mut matching: Vec<&CaptureRequest> = st
            .order
            .iter()
            .filter_map(|id| st.by_id.get(id))
            .filter(|r| before <= 0 || r.seq < before)
            .filter(|r| host_lower.is_empty() || r.host.eq_ignore_ascii_case(&host_lower))
            .collect();
        matching.sort_by_key(|b| std::cmp::Reverse(b.seq));

        let has_more = matching.len() > limit;
        let page_items: Vec<CaptureSummary> = matching
            .into_iter()
            .take(limit)
            .map(CaptureRequest::to_summary)
            .collect();
        let next_before = page_items.last().map(|s| s.seq).unwrap_or(0);
        CapturePage {
            items: page_items,
            has_more,
            next_before,
            revision: self.revision(),
        }
    }

    pub fn get_summary(&self, id: &str) -> Result<CaptureSummary, String> {
        if id.is_empty() {
            return Err("会话 id 不能为空".into());
        }
        self.sessions
            .read()
            .by_id
            .get(id)
            .map(CaptureRequest::to_summary)
            .ok_or_else(|| format!("会话 {id} 不存在或已过期"))
    }

    pub fn get_raw_session(&self, id: &str) -> Option<CaptureRequest> {
        self.sessions.read().by_id.get(id).cloned()
    }

    pub fn get_detail(&self, id: &str) -> Result<CaptureRequest, String> {
        let cp = self
            .get_raw_session(id)
            .ok_or_else(|| "会话不存在或已过期".to_owned())?;
        Ok(Self::detail(cp))
    }

    pub(crate) fn get_detail_without_ws(&self, id: &str) -> Result<CaptureRequest, String> {
        // Keep the potentially large frame ring out of the initial detail IPC.
        let st = self.sessions.read();
        let row = st.by_id.get(id).ok_or("会话不存在或已过期")?;
        let cp = if row.ws_messages.is_empty() {
            let cp = row.clone();
            drop(st);
            cp
        } else {
            drop(st);
            // Only WS sessions need a short write guard to keep the ring's
            // move/clone/restore invisible to other readers.
            let mut st = self.sessions.write();
            let row = st.by_id.get_mut(id).ok_or("会话不存在或已过期")?;
            let frames = std::mem::take(&mut row.ws_messages);
            let cp = row.clone();
            row.ws_messages = frames;
            cp
        };
        Ok(Self::detail(cp))
    }

    fn detail(mut cp: CaptureRequest) -> CaptureRequest {
        // Populate text previews and inline raw/hex when below inline threshold
        let req_len = if cp.req_body_file.is_some() {
            cp.request_size
        } else {
            cp.req_body_raw.len()
        };
        let resp_len = if cp.resp_body_file.is_some() {
            cp.response_size
        } else {
            cp.resp_body_raw.len()
        };

        if cp.req_body_file.is_some() || req_len > BODY_PREVIEW_LIMIT {
            cp.request_body_lazy = true;
        }
        if cp.resp_body_file.is_some() || resp_len > BODY_PREVIEW_LIMIT {
            cp.response_body_lazy = true;
        }

        if cp.request_body.is_empty() && !cp.req_body_raw.is_empty() {
            cp.request_body = encode_body_preview(&cp.req_body_raw);
            cp.request_body_binary = is_binary_body(&cp.req_body_raw);
        }
        if cp.response_body.is_empty() && !cp.resp_body_raw.is_empty() {
            let bytes = live_sse_text(&cp).unwrap_or(&cp.resp_body_raw);
            (cp.response_body, cp.response_body_binary) =
                (encode_body_preview(bytes), is_binary_body(bytes));
        }

        if req_len > DETAIL_INLINE_BODY_LIMIT || cp.req_body_file.is_some() {
            cp.request_raw.clear();
            cp.request_body_hex.clear();
        } else {
            if cp.request_raw.is_empty() {
                cp.request_raw = format_http_request_raw(
                    &cp.method,
                    http_proto_label(&cp.http_version),
                    &cp.path,
                    &cp.headers,
                    &cp.req_body_raw,
                );
            }
            if cp.request_body_hex.is_empty() && !cp.req_body_raw.is_empty() {
                cp.request_body_hex = hex::encode(&cp.req_body_raw);
            }
        }

        if resp_len > DETAIL_INLINE_BODY_LIMIT || cp.resp_body_file.is_some() {
            cp.response_raw.clear();
            cp.response_body_hex.clear();
        } else {
            if cp.response_raw.is_empty() && cp.status_code > 0 {
                cp.response_raw = format_http_response_raw(
                    http_proto_label(&cp.http_version),
                    cp.status_code,
                    &cp.response_headers,
                    &cp.resp_body_raw,
                );
            }
            if cp.response_body_hex.is_empty() && !cp.resp_body_raw.is_empty() {
                cp.response_body_hex = hex::encode(&cp.resp_body_raw);
            }
        }

        for fr in &mut cp.ws_messages {
            if fr.size > DETAIL_INLINE_BODY_LIMIT || fr.content_raw.len() > DETAIL_INLINE_BODY_LIMIT
            {
                fr.content_hex.clear();
            } else if fr.content_hex.is_empty() && !fr.content_raw.is_empty() {
                fr.content_hex = hex::encode(&fr.content_raw);
            }
        }

        cp
    }

    pub fn read_body_bytes(
        &self,
        id: &str,
        response: bool,
        offset: u64,
        limit: usize,
    ) -> Result<(Vec<u8>, u64), String> {
        let st = self.sessions.read();
        let req = st
            .by_id
            .get(id)
            .ok_or_else(|| "会话不存在或已过期".to_owned())?;
        self.read_body_range(req, response, offset, limit)
    }

    pub fn read_full_body(&self, req: &CaptureRequest, response: bool) -> Result<Vec<u8>, String> {
        if response {
            if let Some(ref fname) = req.resp_body_file {
                return fs::read(self.body_dir.join(fname))
                    .map_err(|e| format!("读取响应正文文件失败：{e}"));
            }
            if !req.resp_body_raw.is_empty() {
                return Ok(req.resp_body_raw.clone());
            }
            if !req.response_body_hex.is_empty()
                && let Ok(b) = hex::decode(&req.response_body_hex)
            {
                return Ok(b);
            }
            Ok(req.response_body.as_bytes().to_vec())
        } else {
            if let Some(ref fname) = req.req_body_file {
                return fs::read(self.body_dir.join(fname))
                    .map_err(|e| format!("读取请求正文文件失败：{e}"));
            }
            if !req.req_body_raw.is_empty() {
                return Ok(req.req_body_raw.clone());
            }
            if !req.request_body_hex.is_empty()
                && let Ok(b) = hex::decode(&req.request_body_hex)
            {
                return Ok(b);
            }
            Ok(req.request_body.as_bytes().to_vec())
        }
    }

    fn read_body_range(
        &self,
        req: &CaptureRequest,
        response: bool,
        offset: u64,
        limit: usize,
    ) -> Result<(Vec<u8>, u64), String> {
        let file_opt = if response {
            &req.resp_body_file
        } else {
            &req.req_body_file
        };
        if let Some(fname) = file_opt {
            let path = self.body_dir.join(fname);
            let mut file = File::open(&path).map_err(|e| format!("读取正文文件失败：{e}"))?;
            let total = file
                .metadata()
                .map_err(|e| format!("读取正文大小失败：{e}"))?
                .len();
            if offset >= total {
                return Ok((Vec::new(), total));
            }
            file.seek(SeekFrom::Start(offset))
                .map_err(|e| format!("定位正文偏移失败：{e}"))?;
            let to_read = (total - offset).min(limit as u64) as usize;
            let mut buf = vec![0u8; to_read];
            file.read_exact(&mut buf)
                .map_err(|e| format!("读取正文分块失败：{e}"))?;
            return Ok((buf, total));
        }

        let raw = if response {
            &req.resp_body_raw
        } else {
            &req.req_body_raw
        };
        let slice: &[u8] = if !raw.is_empty() {
            raw.as_slice()
        } else {
            let text = if response {
                &req.response_body
            } else {
                &req.request_body
            };
            text.as_bytes()
        };
        let total = slice.len() as u64;
        if offset >= total {
            return Ok((Vec::new(), total));
        }
        let start = offset as usize;
        let end = start.saturating_add(limit).min(slice.len());
        Ok((slice[start..end].to_vec(), total))
    }

    pub fn get_part_chunk(
        &self,
        id: &str,
        part: &str,
        index: usize,
        offset: i64,
        limit: usize,
    ) -> Result<CapturePartChunk, String> {
        if offset < 0 {
            return Err("offset 不能为负".into());
        }
        let limit = if limit == 0 {
            DEFAULT_CHUNK_BYTES
        } else {
            limit.min(MAX_CHUNK_BYTES)
        };
        let st = self.sessions.read();
        let req = st
            .by_id
            .get(id)
            .ok_or_else(|| "会话不存在或已过期".to_owned())?;
        let offset_u64 = offset as u64;

        match part {
            "req-body" | "resp-body" => {
                let is_resp = part == "resp-body";
                let binary = if is_resp {
                    req.response_body_binary
                } else {
                    req.request_body_binary
                };
                let (mut chunk, mut total) =
                    self.read_body_range(req, is_resp, offset_u64, limit)?;
                if is_resp && let Some(text) = live_sse_text(req) {
                    // EOF describes the readable text snapshot. Keep the cursor
                    // before the incomplete character until its next bytes arrive.
                    total = text.len() as u64;
                    chunk.truncate(total.saturating_sub(offset_u64) as usize);
                }
                let has_more = offset_u64 + (chunk.len() as u64) < total;
                if !binary && has_more {
                    trim_incomplete_utf8(&mut chunk);
                }
                let next_off = offset_u64 + chunk.len() as u64;
                let data = if chunk.is_empty() {
                    String::new()
                } else if !binary
                    && (std::str::from_utf8(&chunk).is_ok() || is_resp && finished_sse_text(req))
                {
                    // An interrupted event stream can end inside a code point.
                    // Replace only the damaged text, keeping offsets in raw bytes.
                    String::from_utf8_lossy(&chunk).into_owned()
                } else {
                    latin1_preview(&chunk)
                };
                Ok(CapturePartChunk {
                    sse_stats: if is_resp { req.sse_stats.clone() } else { None },
                    data,
                    byte_offset: next_off as i64,
                    total: total as i64,
                    eof: next_off >= total,
                })
            }
            "req-hex" | "resp-hex" => {
                let is_resp = part == "resp-hex";
                let (chunk, total) = self.read_body_range(req, is_resp, offset_u64, limit)?;
                let next_off = offset_u64 + chunk.len() as u64;
                Ok(CapturePartChunk {
                    sse_stats: None,
                    data: hex::encode(&chunk),
                    byte_offset: next_off as i64,
                    total: total as i64,
                    eof: next_off >= total,
                })
            }
            "req-raw" | "resp-raw" => {
                let is_resp = part == "resp-raw";
                let prefix = if is_resp {
                    format_http_response_raw(
                        http_proto_label(&req.http_version),
                        req.status_code,
                        &req.response_headers,
                        &[],
                    )
                } else {
                    format_http_request_raw(
                        &req.method,
                        http_proto_label(&req.http_version),
                        &req.path,
                        &req.headers,
                        &[],
                    )
                };
                let prefix_bytes = prefix.as_bytes();
                let prefix_len = prefix_bytes.len() as u64;
                let body_total = self.read_body_range(req, is_resp, 0, 0)?.1;
                let total = prefix_len + body_total;
                if offset_u64 >= total {
                    return Ok(CapturePartChunk {
                        sse_stats: None,
                        data: String::new(),
                        byte_offset: total as i64,
                        total: total as i64,
                        eof: true,
                    });
                }
                let mut out = Vec::with_capacity(limit.min((total - offset_u64) as usize));
                if offset_u64 < prefix_len {
                    let take = ((prefix_len - offset_u64) as usize).min(limit);
                    out.extend_from_slice(
                        &prefix_bytes[offset_u64 as usize..offset_u64 as usize + take],
                    );
                }
                let rem = limit.saturating_sub(out.len());
                if rem > 0 {
                    let body_off = offset_u64.saturating_sub(prefix_len);
                    let (body_chunk, _) = self.read_body_range(req, is_resp, body_off, rem)?;
                    out.extend_from_slice(&body_chunk);
                }
                let next_off = offset_u64 + out.len() as u64;
                let data = if std::str::from_utf8(&out).is_ok() {
                    String::from_utf8_lossy(&out).into_owned()
                } else {
                    latin1_preview(&out)
                };
                Ok(CapturePartChunk {
                    sse_stats: None,
                    data,
                    byte_offset: next_off as i64,
                    total: total as i64,
                    eof: next_off >= total,
                })
            }
            "ws-hex" => {
                let pos = req
                    .ws_messages
                    .binary_search_by_key(&index, |m| m.index)
                    .map_err(|_| "WebSocket 帧不存在".to_owned())?;
                let frame = &req.ws_messages[pos];
                let decoded;
                let raw = if !frame.content_raw.is_empty() {
                    frame.content_raw.as_slice()
                } else if !frame.content_hex.is_empty() {
                    decoded = hex::decode(&frame.content_hex).unwrap_or_default();
                    decoded.as_slice()
                } else {
                    frame.text.as_bytes()
                };
                let total = raw.len() as u64;
                if offset_u64 >= total {
                    return Ok(CapturePartChunk {
                        sse_stats: None,
                        data: String::new(),
                        byte_offset: total as i64,
                        total: total as i64,
                        eof: true,
                    });
                }
                let start = offset_u64 as usize;
                let end = (start + limit).min(raw.len());
                Ok(CapturePartChunk {
                    sse_stats: None,
                    data: hex::encode(&raw[start..end]),
                    byte_offset: end as i64,
                    total: total as i64,
                    eof: end >= raw.len(),
                })
            }
            other => Err(format!("未知的分块类型: {other}")),
        }
    }

    pub fn delete(&self, id: &str) -> bool {
        let _guard = self.writer.lock();
        if let Ok(guard) = self.db.lock()
            && let Some(conn) = guard.as_ref()
            && conn
                .execute("DELETE FROM sessions WHERE id = ?1", params![id])
                .is_err()
        {
            return false;
        }
        let removed = {
            let mut st = self.sessions.write();
            let Some(req) = st.by_id.remove(id) else {
                return false;
            };
            st.order.retain(|x| x != id);
            self.note_change(id);
            self.store_bytes
                .fetch_sub(req.stored_bytes, Ordering::Relaxed);
            req
        };
        self.remove_body_files(&removed);
        true
    }

    pub fn clear(&self) -> Result<(), String> {
        let _guard = self.writer.lock();
        if let Some(conn) = self.db.lock().map_err(|_| "数据库锁异常")?.as_ref() {
            conn.execute("DELETE FROM sessions", [])
                .map_err(|e| format!("清空会话数据库失败：{e}"))?;
        }
        {
            let mut st = self.sessions.write();
            st.by_id.clear();
            st.order.clear();
            self.note_reset();
        }
        self.store_bytes.store(0, Ordering::Relaxed);
        self.clear_body_files()
    }

    pub fn read_snapshot_from_file(&self, path: &Path) -> Result<(usize, bool), String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("读取会话文件失败：{e}"))?;
        let trimmed = raw.trim_start_matches('\u{feff}').trim();
        let snap: PersistSnapshot =
            serde_json::from_str(trimmed).map_err(|e| format!("会话 JSON 格式无效：{e}"))?;
        drop(raw);
        if snap.export_schema != EXPORT_SCHEMA_SNIFF || snap.version != PERSIST_VERSION {
            return Err("仅支持 Mercury v3 抓包会话 JSON（mercury-sniff-sessions）".into());
        }
        let imported = self.replace_snapshot(snap, MAX_CAPTURE_STORE_BYTES)?;
        // Keep the v3 caller contract, but never publish a partial import.
        Ok((imported, false))
    }

    fn replace_snapshot(&self, mut snap: PersistSnapshot, max_bytes: i64) -> Result<usize, String> {
        let policy = self.writer.lock();
        let err = self.history_load_error();
        if !err.is_empty() {
            return Err(format!("抓包历史不可用，未替换会话：{err}"));
        }
        let count = snap.sessions.len();
        if count > MAX_CAPTURE_SESSIONS {
            return Err(format!(
                "导入的 {count} 条会话超过上限 {MAX_CAPTURE_SESSIONS}，原历史未更改"
            ));
        }
        if policy.limit > 0 && count > policy.limit {
            return Err(format!(
                "导入的 {count} 条会话超过当前保留条数 {}，请先调整保留条数。原历史未更改",
                policy.limit
            ));
        }

        // Pagination needs unique, positive sequence numbers. As with upsert,
        // assign missing numbers locally without advancing the live sequence.
        let bad_seq = "快照中的会话序号无效";
        let mut high = i64::try_from(snap.seq_counter).map_err(|_| bad_seq)?;
        for row in &snap.sessions {
            high = high.max(row.seq);
        }
        for row in &mut snap.sessions {
            if row.seq <= 0 {
                high = high.checked_add(1).ok_or(bad_seq)?;
                row.seq = high;
            }
        }
        if high == i64::MAX {
            return Err(bad_seq.into());
        }
        snap.sessions.sort_unstable_by_key(|r| r.seq);
        if snap
            .sessions
            .windows(2)
            .any(|rows| rows[0].seq == rows[1].seq)
        {
            return Err("快照中存在重复的会话序号".into());
        }

        let mut next = StoreState::default();
        let mut bytes = 0i64;
        self.with_staged_bodies(|created| {
            for row in snap.sessions {
                if row.id.trim().is_empty() || next.by_id.contains_key(&row.id) {
                    return Err("快照中的会话标识为空或重复".into());
                }
                let mut req = self.restore_persisted_session(row, SessionSource::Snapshot)?;
                bytes = bytes.saturating_add(req.stored_bytes);
                if bytes > max_bytes {
                    return Err("导入会话超过存储配额，原历史未更改".into());
                }
                req.memory_only_bodies = !policy.persist_bodies;
                self.spill_large_bodies(&mut req, created, true)?;
                next.order.push(req.id.clone());
                next.by_id.insert(req.id.clone(), req);
            }
            let mut guard = self.db.lock().map_err(|_| "数据库锁异常")?;
            let conn = guard.as_mut().ok_or("会话数据库未打开")?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            tx.execute("DELETE FROM sessions", [])
                .map_err(|e| format!("替换历史会话失败：{e}"))?;
            for id in &next.order {
                self.write_session(&tx, &next.by_id[id], policy.persist_bodies)?;
            }
            let written: usize = tx
                .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
                .map_err(|e| format!("核对导入条数失败：{e}"))?;
            if written != count {
                return Err("导入条数不一致，原历史未更改".into());
            }
            tx.commit().map_err(|e| format!("提交导入会话失败：{e}"))
        })?;

        // Commit is the last fallible step. No old file is shared with the new
        // rows, even when importing over the same session IDs.
        let previous = {
            let mut current = self.sessions.write();
            self.seq_counter.fetch_max(high as u64, Ordering::Relaxed);
            self.store_bytes.store(bytes, Ordering::Relaxed);
            self.note_reset();
            std::mem::replace(&mut *current, next)
        };
        for req in previous.by_id.values() {
            self.remove_body_files(req);
        }
        Ok(count)
    }

    fn commit_pruning(
        &self,
        incoming: Option<&CaptureRequest>,
        ids: &[String],
    ) -> Result<(), String> {
        let mut guard = self.db.lock().map_err(|_| "数据库锁异常".to_owned())?;
        let conn = guard.as_mut().ok_or("会话数据库未打开")?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        if let Some(req) = incoming {
            self.write_session(&tx, req, !req.memory_only_bodies)?;
        }
        {
            let mut delete = tx
                .prepare("DELETE FROM sessions WHERE id = ?1")
                .map_err(|e| format!("准备清理历史会话失败：{e}"))?;
            for id in ids {
                delete
                    .execute([id])
                    .map_err(|e| format!("清理历史会话失败：{e}"))?;
            }
        }
        tx.commit().map_err(|e| format!("提交历史会话失败：{e}"))
    }

    fn notify_pruned(&self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let cb = self.on_pruned.lock().clone();
        if let Some(cb) = cb {
            cb(ids);
        }
    }

    fn file_bytes(&self, req: &CaptureRequest) -> usize {
        [&req.req_body_file, &req.resp_body_file]
            .into_iter()
            .flatten()
            .filter_map(|file| fs::metadata(self.body_dir.join(file)).ok())
            .fold(0usize, |sum, m| {
                sum.saturating_add(m.len().try_into().unwrap_or(usize::MAX))
            })
    }

    fn clear_body_files(&self) -> Result<(), String> {
        let entries = match fs::read_dir(&self.body_dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("读取正文目录失败：{e}")),
        };
        // Include orphaned files from older versions. Leave unrelated files alone.
        for entry in entries {
            let entry = entry.map_err(|e| format!("读取正文目录项失败：{e}"))?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with("-req.bin") || name.ends_with("-resp.bin") {
                fs::remove_file(entry.path()).map_err(|e| format!("移除正文文件失败：{e}"))?;
            }
        }
        Ok(())
    }

    fn purge_body_history(&self) -> Result<(), String> {
        // Keep current-session content accessible in memory only, including
        // bodies already spilled to disk. Do not reread files on restart.
        {
            let mut st = self.sessions.write();
            let mut total = 0i64;
            for req in st.by_id.values_mut() {
                req.memory_only_bodies = true;
                // Legacy databases can exceed the current quota. Never allocate
                // more than the admitted file size, even if a file grew later.
                let remaining = MAX_CAPTURE_STORE_BYTES.saturating_sub(total).max(0) as usize;
                let mut budget = remaining.min(req.body_file_bytes);
                let mut recover = |name: String, truncated: &mut bool| -> Vec<u8> {
                    let mut body = Vec::new();
                    let read = File::open(self.body_dir.join(name)).and_then(|file| {
                        let len = file.metadata()?.len();
                        file.take(budget as u64).read_to_end(&mut body)?;
                        Ok(len)
                    });
                    let Ok(len) = read else {
                        *truncated = true;
                        return Vec::new();
                    };
                    // A decoded file can be shorter than its encoded wire size.
                    *truncated |= (body.len() as u64) < len;
                    budget -= body.len();
                    body
                };
                let has_encoding = |headers: &BTreeMap<String, String>| {
                    headers.iter().any(|(k, v)| {
                        k.eq_ignore_ascii_case("content-encoding")
                            && !v.trim().eq_ignore_ascii_case("identity")
                    })
                };
                if let Some(name) = req.req_body_file.take() {
                    req.req_body_raw = recover(name, &mut req.request_body_truncated);
                    req.request_body_truncated |= !req.request_body_decoded
                        && !has_encoding(&req.headers)
                        && req.req_body_raw.len() < req.request_size;
                }
                if let Some(name) = req.resp_body_file.take() {
                    req.resp_body_raw = recover(name, &mut req.response_body_truncated);
                    req.response_body_truncated |= !req.response_body_decoded
                        && !has_encoding(&req.response_headers)
                        && req.resp_body_raw.len() < req.response_size;
                }
                req.body_file_bytes = 0;
                req.stored_bytes = req.estimate_stored_bytes();
                total = total.saturating_add(req.stored_bytes);
            }
            self.store_bytes.store(total, Ordering::Relaxed);
        }

        let st = self.sessions.read();
        let mut guard = self.db.lock().map_err(|_| "数据库锁异常".to_owned())?;
        let conn = guard.as_mut().ok_or("会话数据库未打开")?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        // Redact all durable rows, including any not present in the live view.
        // Never discard session metadata or reinsert a deleted session.
        tx.execute("DELETE FROM ws_frames", [])
            .map_err(|e| format!("清理 WebSocket 历史消息失败：{e}"))?;
        let ids = tx
            .prepare("SELECT id FROM sessions")
            .and_then(|mut stmt| {
                stmt.query_map([], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(|e| format!("读取历史会话失败：{e}"))?;
        for id in ids {
            if let Some(req) = st.by_id.get(&id) {
                self.write_session(&tx, req, false)?;
            } else {
                let raw: Vec<u8> = tx
                    .query_row(
                        "SELECT detail_json FROM sessions WHERE id = ?1",
                        [&id],
                        |row| row.get(0),
                    )
                    .map_err(|e| format!("读取历史会话失败：{e}"))?;
                let ps: PersistedSession =
                    serde_json::from_slice(&raw).map_err(|e| format!("解析历史会话失败：{e}"))?;
                if ps.id != id {
                    return Err("历史会话标识不匹配".into());
                }
                let req = self.restore_persisted_session(ps, SessionSource::Database)?;
                self.write_session(&tx, &req, false)?;
            }
        }
        tx.commit().map_err(|e| format!("清理会话正文失败：{e}"))?;
        // Redacted rows must also replace older pages in the WAL before success.
        let busy: i64 = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .map_err(|e| format!("清理历史日志失败：{e}"))?;
        if busy != 0 {
            return Err("历史日志仍被占用".into());
        }
        self.clear_body_files()
    }

    fn remove_body_files(&self, req: &CaptureRequest) {
        if let Some(ref f) = req.req_body_file {
            let _ = fs::remove_file(self.body_dir.join(f));
        }
        if let Some(ref f) = req.resp_body_file {
            let _ = fs::remove_file(self.body_dir.join(f));
        }
    }

    fn persist_one(
        &self,
        req: &CaptureRequest,
        include_bodies: bool,
        replace_frames: bool,
    ) -> Result<(), String> {
        let mut guard = self.db.lock().map_err(|_| "数据库锁异常".to_owned())?;
        let conn = guard.as_mut().ok_or("会话数据库未打开")?;
        if !replace_frames {
            return Self::write_metadata(
                conn,
                req,
                req.to_summary(),
                req.stored_bytes,
                include_bodies,
            );
        }
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM ws_frames WHERE session_id = ?1", [&req.id])
            .map_err(|e| format!("替换 WebSocket 消息失败：{e}"))?;
        self.write_session(&tx, req, include_bodies)?;
        tx.commit().map_err(|e| format!("提交会话失败：{e}"))
    }

    /// Full replacements only. Live frame appends and dissection updates never
    /// re-encode a previously stored WebSocket payload.
    fn write_session(
        &self,
        conn: &Connection,
        req: &CaptureRequest,
        include_bodies: bool,
    ) -> Result<(), String> {
        Self::write_metadata(
            conn,
            req,
            req.to_summary(),
            req.stored_bytes,
            include_bodies,
        )?;
        if include_bodies && !req.ws_messages.is_empty() {
            ws_frames::insert(conn, &req.id, &req.ws_messages)?;
        }
        Ok(())
    }

    fn write_metadata(
        conn: &Connection,
        req: &CaptureRequest,
        mut summary: CaptureSummary,
        stored_bytes: i64,
        include_bodies: bool,
    ) -> Result<(), String> {
        let mut ps = Self::persisted_metadata(req, include_bodies);
        if include_bodies {
            if let Some(file) = &req.req_body_file {
                ps.request_body_on_disk = true;
                ps.request_file.clone_from(file);
            } else {
                ps.req_body_b64 = B64.encode(&req.req_body_raw);
            }
            if let Some(file) = &req.resp_body_file {
                ps.response_body_on_disk = true;
                ps.response_file.clone_from(file);
            } else {
                ps.resp_body_b64 = B64.encode(&req.resp_body_raw);
            }
        } else {
            summary.dissect_summary.clear();
            summary.ws_retained_count = 0;
        }
        // The batch summary contains the pending counters. Publish changes to
        // the live ring only once both this row and its new frames have committed.
        ps.request_size = summary.request_size;
        ps.response_size = summary.response_size;
        ps.total_size = summary.total_size;
        ps.ws_message_count = summary.ws_message_count;
        ps.ws_truncated_count = summary.ws_truncated_count;
        ps.ws_dropped_count = summary.ws_dropped_count;
        ps.ws_revision = summary.ws_revision;
        summary.revision = 0;
        let summary_json =
            serde_json::to_vec(&summary).map_err(|e| format!("序列化摘要失败：{e}"))?;
        let detail_json = serde_json::to_vec(&ps).map_err(|e| format!("序列化详情失败：{e}"))?;
        let retained = if include_bodies { stored_bytes } else { 256 };
        // SQLite REPLACE would first DELETE the parent, cascading to all frames.
        let written = conn
            .execute(
                "INSERT INTO sessions (id, seq, host, stored_bytes, summary_json, detail_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET seq=excluded.seq, host=excluded.host,
             stored_bytes=excluded.stored_bytes, summary_json=excluded.summary_json,
             detail_json=excluded.detail_json",
                params![
                    req.id,
                    req.seq,
                    req.host,
                    retained,
                    summary_json,
                    detail_json
                ],
            )
            .map_err(|e| format!("写入会话数据库失败：{e}"))?;
        if written != 1 {
            return Err("未能完整写入会话记录".into());
        }
        Ok(())
    }

    fn restore_from_db(&self, persist_bodies: bool) -> Result<(), String> {
        let mut guard = self.db.lock().map_err(|_| "数据库锁异常".to_owned())?;
        let Some(conn) = guard.as_mut() else {
            return Ok(());
        };
        let mut stmt = conn
            .prepare("SELECT detail_json FROM sessions ORDER BY seq ASC")
            .map_err(|e| format!("查询历史会话失败：{e}"))?;
        let iter = stmt
            .query_map([], |row| row.get::<_, Vec<u8>>(0))
            .map_err(|e| format!("读取历史会话失败：{e}"))?;
        // Avoid retaining a second, encoded copy of the entire database in RAM.
        let mut st = StoreState::default();
        let mut legacy = Vec::new();
        let mut max_seq = 0u64;
        let mut total_bytes = 0i64;
        for row in iter {
            let blob = row.map_err(|e| format!("读取会话行失败：{e}"))?;
            let ps = serde_json::from_slice::<PersistedSession>(&blob)
                .map_err(|e| format!("解析历史会话失败：{e}"))?;
            let mut req = self.restore_persisted_session(ps, SessionSource::Database)?;
            if !persist_bodies {
                redact_for_no_body(&mut req);
            } else if !req.ws_messages.is_empty() {
                legacy.push(req.id.clone());
            } else if req.ws_message_count > 0 {
                ws_frames::load(conn, &mut req)?;
            }
            max_seq = max_seq.max(req.seq.max(0) as u64);
            total_bytes = total_bytes.saturating_add(req.stored_bytes);
            st.order.push(req.id.clone());
            st.by_id.insert(req.id.clone(), req);
        }
        drop(stmt);
        // Upgrade only legacy rows with embedded messages. Both representations
        // switch together, even if a write fails partway through the migration.
        // Clear any stale ws_frames rows first so a downgrade-reupgrade roundtrip
        // never hits a primary-key collision.
        if !legacy.is_empty() {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            for id in legacy {
                tx.execute("DELETE FROM ws_frames WHERE session_id = ?1", [&id])
                    .map_err(|e| format!("清理旧版 WebSocket 消息失败：{e}"))?;
                self.write_session(&tx, &st.by_id[&id], true)?;
            }
            tx.commit()
                .map_err(|e| format!("迁移 WebSocket 历史消息失败：{e}"))?;
        }
        *self.sessions.write() = st;
        self.seq_counter.store(max_seq, Ordering::Relaxed);
        self.store_bytes.store(total_bytes, Ordering::Relaxed);
        Ok(())
    }

    fn persisted_metadata(req: &CaptureRequest, include_bodies: bool) -> PersistedSession {
        let mut headers = req.headers.clone();
        let mut resp_headers = req.response_headers.clone();
        if !include_bodies {
            for (k, v) in &mut headers {
                if is_sensitive_header(k) {
                    *v = "***".into();
                }
            }
            for (k, v) in &mut resp_headers {
                if is_sensitive_header(k) {
                    *v = "***".into();
                }
            }
        }

        PersistedSession {
            id: req.id.clone(),
            seq: req.seq,
            method: req.method.clone(),
            url: req.url.clone(),
            host: req.host.clone(),
            path: req.path.clone(),
            scheme: req.scheme.clone(),
            protocol: req.protocol.clone(),
            http_version: req.http_version.clone(),
            headers,
            response_headers: resp_headers,
            request_body: if include_bodies {
                req.request_body.clone()
            } else {
                String::new()
            },
            response_body: if include_bodies {
                req.response_body.clone()
            } else {
                String::new()
            },
            request_raw: String::new(),
            response_raw: String::new(),
            request_body_on_disk: false,
            response_body_on_disk: false,
            request_file: String::new(),
            response_file: String::new(),
            request_body_lazy: include_bodies && req.request_body_lazy,
            response_body_lazy: include_bodies && req.response_body_lazy,
            request_body_binary: req.request_body_binary,
            response_body_binary: req.response_body_binary,
            request_body_truncated: req.request_body_truncated,
            response_body_truncated: req.response_body_truncated,
            request_body_decoded: include_bodies && req.request_body_decoded,
            response_body_decoded: include_bodies && req.response_body_decoded,
            request_body_decode_failed: include_bodies && req.request_body_decode_failed,
            response_body_decode_failed: include_bodies && req.response_body_decode_failed,
            streaming: req.streaming,
            sse_stats: req.sse_stats.clone(),
            status_code: req.status_code,
            status_class: req.status_class.clone(),
            content_type: req.content_type.clone(),
            content_category: req.content_category.clone(),
            timestamp: req.timestamp,
            duration: req.duration,
            timings: req.timings,
            tunneled: req.tunneled,
            error: req.error.clone(),
            server_ip: req.server_ip.clone(),
            client_addr: req.client_addr.clone(),
            app_name: req.app_name.clone(),
            rule_trace: req.rule_trace.clone(),
            request_size: req.request_size,
            response_size: req.response_size,
            total_size: req.total_size,
            req_body_b64: String::new(),
            resp_body_b64: String::new(),
            ws_messages: Vec::new(),
            ws_message_count: req.ws_message_count,
            ws_revision: req.ws_revision,
            ws_truncated_count: req.ws_truncated_count,
            ws_dropped_count: req.ws_dropped_count,
            dissect_status: req.dissect_status.clone(),
            dissector_id: req.dissector_id.clone(),
            dissect_label: req.dissect_label.clone(),
            dissect_cmd: req.dissect_cmd.clone(),
            dissect_tags: req.dissect_tags.clone(),
            dissect_summary: if include_bodies {
                req.dissect_summary.clone()
            } else {
                String::new()
            },
            dissect_frames: if include_bodies {
                req.dissect_frames.clone()
            } else {
                Vec::new()
            },
        }
    }

    fn restore_persisted_session(
        &self,
        ps: PersistedSession,
        source: SessionSource,
    ) -> Result<CaptureRequest, String> {
        if source == SessionSource::Snapshot
            && (ps.request_body_on_disk
                || ps.response_body_on_disk
                || !ps.request_file.is_empty()
                || !ps.response_file.is_empty())
        {
            return Err("会话快照包含外部正文文件引用，请使用带有内嵌正文的导出文件".into());
        }
        if source == SessionSource::Snapshot
            && ((ps.request_body_lazy && ps.req_body_b64.is_empty())
                || (ps.response_body_lazy && ps.resp_body_b64.is_empty()))
        {
            return Err("会话快照只包含正文预览，缺少对应的内嵌数据".into());
        }
        let decode = |raw: &str| match B64.decode(raw) {
            Ok(bytes) => Ok(bytes),
            // Preserve the existing best-effort startup behavior for old DB rows.
            Err(_) if source == SessionSource::Database => Ok(Vec::new()),
            Err(_) => Err("会话快照中存在无效的 Base64 正文或消息"),
        };
        let req_raw = decode(&ps.req_body_b64)?;
        let resp_raw = decode(&ps.resp_body_b64)?;
        let req_file = if ps.request_body_on_disk && is_body_file(&ps.request_file, "-req.bin") {
            Some(ps.request_file)
        } else {
            None
        };
        let resp_file = if ps.response_body_on_disk && is_body_file(&ps.response_file, "-resp.bin")
        {
            Some(ps.response_file)
        } else {
            None
        };

        if source == SessionSource::Snapshot && ps.ws_messages.len() > ws_frames::MAX_RETAINED {
            return Err(format!(
                "单会话保留的 WebSocket 消息超过 {} 条，原历史未更改",
                ws_frames::MAX_RETAINED
            ));
        }
        let ws_messages: VecDeque<WsFrame> = ps
            .ws_messages
            .into_iter()
            .map(|m| {
                let raw = decode(&m.content_b64)?;
                Ok(WsFrame {
                    index: m.index,
                    frame_type: m.frame_type,
                    from_client: m.from_client,
                    timestamp: m.timestamp,
                    size: m.size,
                    text: m.text,
                    binary: m.binary,
                    // Hex is a presentation format. Compute it only for detail
                    // and page readers, not for every imported message.
                    content_hex: String::new(),
                    truncated: m.truncated,
                    content_raw: raw,
                })
            })
            .collect::<Result<_, &str>>()?;
        let mut req = CaptureRequest {
            id: ps.id,
            seq: ps.seq,
            method: ps.method,
            url: ps.url,
            host: ps.host,
            path: ps.path,
            scheme: ps.scheme,
            protocol: ps.protocol,
            http_version: if ps.http_version.is_empty() {
                "HTTP1".into()
            } else {
                ps.http_version
            },
            headers: ps.headers,
            response_headers: ps.response_headers,
            request_body: ps.request_body,
            response_body: ps.response_body,
            request_body_binary: ps.request_body_binary,
            response_body_binary: ps.response_body_binary,
            request_body_lazy: ps.request_body_lazy,
            response_body_lazy: ps.response_body_lazy,
            request_body_truncated: ps.request_body_truncated,
            // Restored sessions have no live forwarding task after a restart.
            response_body_truncated: ps.response_body_truncated || ps.streaming,
            request_body_decoded: ps.request_body_decoded,
            response_body_decoded: ps.response_body_decoded,
            request_body_decode_failed: ps.request_body_decode_failed,
            response_body_decode_failed: ps.response_body_decode_failed,
            streaming: false,
            sse_stats: ps.sse_stats,
            status_code: ps.status_code,
            status_class: if ps.status_class.is_empty() {
                status_class(ps.status_code)
            } else {
                ps.status_class
            },
            content_type: ps.content_type.clone(),
            content_category: if ps.content_category.is_empty() {
                content_category(&ps.content_type)
            } else {
                ps.content_category
            },
            timestamp: ps.timestamp,
            duration: ps.duration,
            timings: ps.timings,
            tunneled: ps.tunneled,
            error: ps.error,
            server_ip: ps.server_ip,
            client_addr: ps.client_addr,
            app_name: ps.app_name,
            rule_trace: ps.rule_trace,
            request_size: ps.request_size,
            response_size: ps.response_size,
            total_size: ps.total_size,
            ws_message_count: ps.ws_message_count,
            ws_revision: ps.ws_revision,
            ws_truncated_count: ps.ws_truncated_count,
            ws_dropped_count: ps.ws_dropped_count,
            ws_messages,
            dissect_status: ps.dissect_status,
            dissector_id: ps.dissector_id,
            dissect_label: ps.dissect_label,
            dissect_cmd: ps.dissect_cmd,
            dissect_tags: ps.dissect_tags,
            dissect_summary: ps.dissect_summary,
            dissect_frames: ps.dissect_frames,
            req_body_raw: req_raw,
            resp_body_raw: resp_raw,
            req_body_file: req_file,
            resp_body_file: resp_file,
            ..Default::default()
        };
        ws_frames::prepare_full(&mut req)?;
        req.body_file_bytes = self.file_bytes(&req);
        req.stored_bytes = req.stored_bytes_with_ws(req.ws_retained_bytes);
        Ok(req)
    }
}

fn drop_sse_timeline(req: &mut CaptureRequest) {
    req.stored_bytes -= req.sse_timeline_bytes();
    if let Some(stats) = req.sse_stats.as_mut() {
        stats.timeline = VecDeque::new();
    }
}

fn finish_truncated(retained: &mut CaptureRequest, completed: &CaptureRequest) {
    retained.streaming = false;
    drop_sse_timeline(retained);
    retained.sse_stats.clone_from(&completed.sse_stats);
    if let Some(stats) = retained.sse_stats.as_mut() {
        stats.timeline = VecDeque::new();
    }
    retained.response_body_truncated = true;
    retained.response_size = completed.response_size;
    retained.total_size = retained
        .request_size
        .saturating_add(completed.response_size);
    retained.duration = completed.duration;
    retained.timings = completed.timings;
    retained.error.clone_from(&completed.error);
}

fn init_db(path: &Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;
         PRAGMA secure_delete = ON;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS sessions (
             id TEXT PRIMARY KEY,
             seq INTEGER NOT NULL,
             host TEXT NOT NULL,
             stored_bytes INTEGER NOT NULL,
             summary_json BLOB NOT NULL,
             detail_json BLOB NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_sessions_seq ON sessions(seq);
         CREATE INDEX IF NOT EXISTS idx_sessions_host_seq ON sessions(host, seq);
         CREATE TABLE IF NOT EXISTS ws_frames (
             session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
             frame_index INTEGER NOT NULL,
             frame_type INTEGER NOT NULL,
             from_client INTEGER NOT NULL,
             seconds INTEGER NOT NULL,
             nanos INTEGER NOT NULL,
             size INTEGER NOT NULL,
             text TEXT,
             binary INTEGER NOT NULL,
             truncated INTEGER NOT NULL,
             raw BLOB NOT NULL,
             PRIMARY KEY (session_id, frame_index)
         ) WITHOUT ROWID;",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn is_body_file(name: &str, end: &str) -> bool {
    name.ends_with(end) && Path::new(name).file_name().and_then(|n| n.to_str()) == Some(name)
}

fn redact_for_no_body(req: &mut CaptureRequest) {
    for (k, v) in &mut req.headers {
        if is_sensitive_header(k) {
            *v = "***".into();
        }
    }
    for (k, v) in &mut req.response_headers {
        if is_sensitive_header(k) {
            *v = "***".into();
        }
    }
    req.memory_only_bodies = true;
    req.req_body_raw = Vec::new();
    req.resp_body_raw = Vec::new();
    req.req_body_file = None;
    req.resp_body_file = None;
    req.body_file_bytes = 0;
    req.request_body = String::new();
    req.response_body = String::new();
    req.request_body_lazy = false;
    req.response_body_lazy = false;
    req.request_body_decoded = false;
    req.response_body_decoded = false;
    req.request_body_decode_failed = false;
    req.response_body_decode_failed = false;
    req.ws_messages.clear();
    req.ws_retained_bytes = 0;
    req.dissect_summary = String::new();
    req.dissect_frames = Vec::new();
    req.stored_bytes = req.estimate_stored_bytes();
}

fn http_proto_label(http_version: &str) -> &'static str {
    if http_version.eq_ignore_ascii_case("HTTP2") || http_version.contains('2') {
        "HTTP/2"
    } else {
        "HTTP/1.1"
    }
}

fn finished_sse_text(req: &CaptureRequest) -> bool {
    if req.streaming || req.protocol != "SSE" || req.response_body_decode_failed {
        return false;
    }
    // Older sessions may only have the original Content-Encoding header.
    req.response_body_decoded
        || (!req.sse_stats.as_deref().is_some_and(|s| s.encoded)
            && !req.response_headers.iter().any(|(key, value)| {
                key.eq_ignore_ascii_case("content-encoding")
                    && !value.trim().eq_ignore_ascii_case("identity")
            }))
}

fn live_sse_text(req: &CaptureRequest) -> Option<&[u8]> {
    (req.streaming
        && req.resp_body_file.is_none()
        && !req.resp_body_raw.is_empty()
        && req.sse_stats.as_deref().is_some_and(|s| !s.encoded))
    .then(|| complete_sse_prefix(&req.resp_body_raw))
}

fn complete_sse_prefix(bytes: &[u8]) -> &[u8] {
    let tail = &bytes[bytes.len().saturating_sub(4)..];
    if let Some(start) = tail.iter().rposition(|b| b & 0xc0 != 0x80)
        && let Err(err) = std::str::from_utf8(&tail[start..])
        && err.error_len().is_none()
    {
        return &bytes[..bytes.len() - tail.len() + start];
    }
    bytes
}

fn trim_incomplete_utf8(bytes: &mut Vec<u8>) {
    let mut trim = 0usize;
    while trim < 4 && trim < bytes.len() {
        let check_len = bytes.len() - trim;
        if std::str::from_utf8(&bytes[..check_len]).is_ok() {
            bytes.truncate(check_len);
            return;
        }
        trim += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str, retained: usize) -> CaptureRequest {
        CaptureRequest {
            id: id.into(),
            method: "GET".into(),
            status_code: 200,
            headers: BTreeMap::from([("Authorization".into(), "sensitive".into())]),
            resp_body_raw: vec![b'x'; retained],
            response_size: retained,
            total_size: retained,
            ..Default::default()
        }
    }

    pub(super) fn persisted(store: &CaptureStore, id: &str) -> PersistedSession {
        let db = store.db.lock().unwrap();
        let bytes: Vec<u8> = db
            .as_ref()
            .unwrap()
            .query_row(
                "SELECT detail_json FROM sessions WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    // Version 3 before phase timings and body-decoding flags were added.
    pub(super) fn legacy_snapshot() -> serde_json::Value {
        serde_json::json!({
            "exportSchema": "mercury-sniff-sessions",
            "version": 3,
            "seqCounter": 41,
            "sessions": [{
                "id": "same", "seq": 8, "timestamp": "2026-04-05T10:00:00Z",
                "method": "POST", "url": "https://sample.invalid/", "host": "sample.invalid",
                "path": "/", "scheme": "https", "protocol": "HTTP", "httpVersion": "HTTP1",
                "statusCode": 200, "duration": 23, "requestSize": 1, "responseSize": 3,
                "totalSize": 4, "reqBodyB64": "YQ==", "respBodyB64": "YWJj",
                "headers": {"Authorization": "fixture"}
            }, {
                "id": "last", "seq": 28, "timestamp": "2026-04-05T10:00:01Z",
                "method": "GET", "url": "wss://sample.invalid/", "host": "sample.invalid",
                "path": "/", "scheme": "wss", "protocol": "WebSocket", "httpVersion": "HTTP1",
                "statusCode": 101, "duration": 32, "requestSize": 0, "responseSize": 3,
                "totalSize": 3, "wsMessageCount": 1,
                "wsMessages": [{
                    "index": 1, "type": 1, "fromClient": false,
                    "timestamp": "2026-04-05T10:00:02Z", "size": 3,
                    "text": "abc", "contentB64": "YWJj"
                }]
            }]
        })
    }

    #[test]
    fn snapshot_failed_second_insert_keeps_old_db_files_and_live_view() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let large = BODY_PREVIEW_LIMIT + 1;
        store.upsert(request("same", large)).unwrap();
        let old = store
            .body_dir()
            .join(persisted(&store, "same").response_file);
        let path = dir.path().join("sessions.json");
        let mut snapshot = legacy_snapshot();
        snapshot["sessions"][0]["respBodyB64"] = B64.encode(vec![b'y'; large]).into();
        snapshot["sessions"][0]["responseSize"] = large.into();
        snapshot["sessions"][0]["totalSize"] = (large + 1).into();
        snapshot["sessions"][0]["responseBodyLazy"] = true.into();
        fs::write(&path, snapshot.to_string()).unwrap();
        // First row fits and spills, second exceeds the reduced test budget.
        let err = store
            .replace_snapshot(
                serde_json::from_value(snapshot).unwrap(),
                (large + 1) as i64,
            )
            .unwrap_err();
        assert!(err.contains("存储配额"));
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        assert!(old.is_file());
        store.db.lock().unwrap().as_ref().unwrap().execute_batch(
            "CREATE TRIGGER block_last BEFORE INSERT ON sessions WHEN NEW.id = 'last' BEGIN SELECT RAISE(ABORT, 'test'); END;"
        ).unwrap();
        assert!(
            store
                .read_snapshot_from_file(&path)
                .unwrap_err()
                .contains("test")
        );
        assert_eq!(store.session_count(), 1);
        assert_eq!(store.store_bytes(), large as i64);
        assert_eq!(store.seq_counter.load(Ordering::Relaxed), 1);
        assert_eq!(store.read_body_bytes("same", true, 0, 1).unwrap().0, b"x");
        assert!(old.is_file());
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        drop(store);
        let store = CaptureStore::open(ctx);
        assert_eq!(store.read_body_bytes("same", true, 0, 1).unwrap().0, b"x");
        store
            .db
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .execute_batch("DROP TRIGGER block_last")
            .unwrap();
        assert_eq!(store.read_snapshot_from_file(&path).unwrap(), (2, false));
        assert_eq!(store.read_body_bytes("same", true, 0, 1).unwrap().0, b"y");
        assert!(!old.exists());
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        assert_eq!(store.next_seq(), 42);
        assert_eq!(store.get_page(0, 1, "").items[0].id, "last");
    }

    #[test]
    fn snapshot_file_errors_leave_both_source_and_destination_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let large = BODY_PREVIEW_LIMIT + 1;
        store.upsert(request("keep", large)).unwrap();
        let path = dir.path().join("sessions.json");
        store.write_snapshot_to_file(&path, None).unwrap();
        let before = fs::read(&path).unwrap();
        // Make body files inaccessible for both reading and staging.
        let old_dir = dir.path().join("unavailable");
        fs::rename(store.body_dir(), &old_dir).unwrap();
        assert!(store.write_snapshot_to_file(&path, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(
            store
                .read_snapshot_from_file(&path)
                .unwrap_err()
                .contains("创建正文文件失败")
        );
        fs::rename(old_dir, store.body_dir()).unwrap();
        assert_eq!(
            store.read_body_bytes("keep", true, 0, 1).unwrap().1,
            large as u64
        );
        assert_eq!(persisted(&store, "keep").response_size, large);
    }

    #[test]
    fn snapshot_rejects_partial_replacement_on_bad_data_or_retention_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        store.upsert(request("keep", 512)).unwrap();
        let path = dir.path().join("sessions.json");
        let check = |snapshot: serde_json::Value| {
            fs::write(&path, snapshot.to_string()).unwrap();
            assert!(store.read_snapshot_from_file(&path).is_err());
            assert_eq!(store.session_count(), 1);
            assert_eq!(store.store_bytes(), 512);
            assert_eq!(persisted(&store, "keep").response_size, 512);
        };
        for (pointer, invalid) in [
            ("/sessions/0/reqBodyB64", "!!!".into()),
            ("/sessions/0/respBodyB64", "!!!".into()),
            ("/sessions/1/wsMessages/0/contentB64", "!!!".into()),
            ("/sessions/1/id", "same".into()),
            ("/sessions/1/seq", 8.into()),
        ] {
            let mut snapshot = legacy_snapshot();
            *snapshot.pointer_mut(pointer).unwrap() = invalid;
            check(snapshot);
        }
        let mut snapshot = legacy_snapshot();
        snapshot["sessions"][0]["requestBodyOnDisk"] = true.into();
        snapshot["sessions"][0]["requestFile"] = "missing-req.bin".into();
        check(snapshot);
        let mut snapshot = legacy_snapshot();
        snapshot["sessions"][0]["responseBodyLazy"] = true.into();
        snapshot["sessions"][0]["respBodyB64"] = "".into();
        check(snapshot);
        store.set_history_limit(1).unwrap();
        check(legacy_snapshot());
    }

    #[test]
    fn sse_snapshot_and_metadata_only_reopen_do_not_restore_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let path = dir.path().join("sse.json");
        let mut session = request("sse", 0);
        session.protocol = "SSE".into();
        session.response_body = "id: private-event\ndata: private-message\n\n".into();
        session.resp_body_raw = session.response_body.as_bytes().to_vec();
        session.response_size = session.resp_body_raw.len();
        let stats = Some(Box::new(crate::types::SseStats {
            first_event_ms: Some(0),
            event_count: 1,
            timeline: VecDeque::from([0]),
            ..Default::default()
        }));
        session.sse_stats = stats.clone();
        store.upsert(session).unwrap();
        store.write_snapshot_to_file(&path, None).unwrap();
        store.read_snapshot_from_file(&path).unwrap();
        let detail = store.get_detail("sse").unwrap();
        assert_eq!(detail.sse_stats, stats);
        assert!(detail.response_body.contains("private-message"));
        store.set_persist_bodies(false).unwrap();
        let saved = persisted(&store, "sse");
        assert_eq!(saved.sse_stats, stats);
        assert!(saved.resp_body_b64.is_empty());
        assert!(!serde_json::to_string(&saved).unwrap().contains("private-"));
        drop(store);
        let restored = CaptureStore::open(ctx).get_detail("sse").unwrap();
        assert_eq!(restored.sse_stats, stats);
        assert!(restored.response_body.is_empty());
    }

    #[test]
    fn snapshot_import_old_schema_roundtrip_respects_body_policy() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let path = dir.path().join("sessions.json");
        fs::write(&path, legacy_snapshot().to_string()).unwrap();
        assert_eq!(store.read_snapshot_from_file(&path).unwrap(), (2, false));
        let mut first = store.get_raw_session("same").unwrap();
        assert_eq!(first.req_body_raw, b"a");
        assert_eq!(first.resp_body_raw, b"abc");
        assert!(first.timings.is_none());
        assert!(first.rule_trace.is_none());
        let trace = serde_json::json!({
            "enabled":true, "ruleCount":1, "upgrade":false,
            "request":{"elapsedUs":0,"matched":1,"visited":1,
                "rows":[{"line":1,"action":"block","result":"matched"}]}
        });
        first.rule_trace = Some(serde_json::from_value(trace.clone()).unwrap());
        assert!(first.sse_stats.is_none());
        assert!(!first.request_body_decoded && !first.response_body_decoded);
        let timings = Some(crate::types::CaptureTimings {
            wait: 10,
            receive: 13,
            ..Default::default()
        });
        first.timings = timings;
        first.request_body_decoded = true;
        first.response_body_decoded = true;
        store.update_existing(first).unwrap();
        assert_eq!(store.write_snapshot_to_file(&path, None).unwrap(), 2);
        store.set_persist_bodies(false).unwrap();
        assert_eq!(store.read_snapshot_from_file(&path).unwrap(), (2, false));
        let first = store.get_raw_session("same").unwrap();
        assert_eq!(first.timings, timings);
        assert_eq!(serde_json::json!(first.rule_trace), trace);
        assert!(first.request_body_decoded && first.response_body_decoded);
        let last = store.get_raw_session("last").unwrap();
        assert_eq!(last.ws_messages[0].content_raw, b"abc");
        assert!(persisted(&store, "last").ws_messages.is_empty());
        assert_eq!(persisted(&store, "same").headers["Authorization"], "***");
        drop(store);
        let store = CaptureStore::open(ctx);
        assert_eq!(store.session_count(), 2);
        let first = store.get_raw_session("same").unwrap();
        assert!(first.req_body_raw.is_empty());
        assert_eq!(first.timings, timings);
        assert_eq!(serde_json::json!(first.rule_trace), trace);
        assert!(!first.request_body_decoded && !first.response_body_decoded);
        assert!(
            store
                .get_raw_session("last")
                .unwrap()
                .ws_messages
                .is_empty()
        );
    }

    #[test]
    fn disabling_persistence_checks_decoded_file_size_instead_of_wire_size() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let len = 600 * 1024;
        let mut req = request("compressed", len);
        req.req_body_raw = vec![b'q'; len];
        req.request_body_decoded = true;
        req.response_body_decoded = true;
        req.request_size = len + 40;
        req.response_size = len + 40;
        req.total_size = req.request_size + req.response_size;
        store.upsert(req).unwrap();
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 2);
        store.set_persist_bodies(false).unwrap();
        let retained = store.get_raw_session("compressed").unwrap();
        assert_eq!(retained.req_body_raw.len(), len);
        assert_eq!(retained.resp_body_raw.len(), len);
        assert!(!retained.request_body_truncated && !retained.response_body_truncated);
    }

    #[test]
    fn disabling_persistence_removes_files_and_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let large = 600 * 1024;
        store.upsert(request("old", large)).unwrap();
        let orphan = store.body_dir().join("legacy-resp.bin");
        fs::write(&orphan, b"orphan").unwrap();
        store.set_persist_bodies(false).unwrap();
        for (id, len) in [("small", BODY_PREVIEW_LIMIT), ("large", large)] {
            store.upsert(request(id, len)).unwrap();
            assert_eq!(store.read_body_bytes(id, true, 0, 1).unwrap().1, len as u64);
        }
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 0);
        for id in ["old", "small", "large"] {
            let row = persisted(&store, id);
            assert_eq!(row.headers["Authorization"], "***");
            assert!(!row.response_body_on_disk);
            assert!(
                row.response_body.is_empty()
                    && row.resp_body_b64.is_empty()
                    && row.response_file.is_empty()
            );
        }
        assert_eq!(
            store.read_body_bytes("old", true, 0, 1).unwrap().1,
            large as u64
        );
        drop(store);
        let reopened = CaptureStore::open(ctx);
        assert!(!reopened.persist_bodies());
        for id in ["old", "small", "large"] {
            let req = reopened.get_raw_session(id).unwrap();
            assert_eq!(req.headers["Authorization"], "***");
            assert!(req.resp_body_file.is_none());
            assert!(reopened.read_full_body(&req, true).unwrap().is_empty());
            assert_eq!(
                req.response_size,
                if id == "small" {
                    BODY_PREVIEW_LIMIT
                } else {
                    large
                }
            );
        }
    }

    #[test]
    fn reenable_only_persists_new_sessions_and_keeps_legacy_history_limit() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(HISTORY_POLICY_FILE), br#"{"limit":12}"#).unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        assert!(store.persist_bodies());
        store.set_persist_bodies(false).unwrap();
        assert_eq!(store.get_history_limit().unwrap(), 12);
        store.set_history_limit(9).unwrap();
        store.upsert(request("private", 1024)).unwrap();
        store.set_persist_bodies(true).unwrap();
        store
            .update_existing(request("private", 600 * 1024))
            .unwrap();
        store
            .patch_dissect(
                "private",
                DissectPatch {
                    summary: "decoded body".into(),
                    frames: Some(vec![crate::types::DissectFrameView {
                        body: "plaintext".into(),
                        ..Default::default()
                    }]),
                    ..Default::default()
                },
            )
            .unwrap();
        let row = persisted(&store, "private");
        assert!(
            row.response_file.is_empty()
                && row.dissect_frames.is_empty()
                && row.dissect_summary.is_empty()
        );
        store.upsert(request("public", 600 * 1024)).unwrap();
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        drop(store);
        let restored = CaptureStore::open(ctx);
        assert!(restored.persist_bodies());
        assert_eq!(restored.get_history_limit().unwrap(), 9);
        assert_eq!(
            restored.read_body_bytes("private", true, 0, 1).unwrap().1,
            0
        );
        assert_eq!(
            restored.read_body_bytes("public", true, 0, 1).unwrap().1,
            600 * 1024
        );
    }

    #[test]
    fn cleanup_failure_reports_pending_and_restarts_without_new_body_files() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let blocker = store.body_dir().join("pending-req.bin");
        fs::create_dir(&blocker).unwrap();
        assert!(store.set_persist_bodies(false).is_err());
        assert!(!store.persist_bodies());
        assert!(!store.history_load_error().is_empty());
        assert!(
            CaptureStore::read_history_policy(&ctx)
                .unwrap()
                .cleanup_pending
        );
        store.upsert(request("test", 600 * 1024)).unwrap();
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        drop(store);
        fs::remove_dir(blocker).unwrap();
        let restored = CaptureStore::open(ctx.clone());
        assert!(restored.history_load_error().is_empty());
        assert!(!restored.persist_bodies());
        assert!(
            !CaptureStore::read_history_policy(&ctx)
                .unwrap()
                .cleanup_pending
        );
    }

    #[test]
    fn admitted_bytes_are_retained_bytes_and_growth_is_checked_before_io() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let retained = 600 * 1024;
        let mut req = request("download", retained);
        req.response_size = 1 << 30;
        req.response_body_truncated = true;
        store.upsert(req).unwrap();
        assert_eq!(store.store_bytes(), retained as i64);
        assert_eq!(
            store.get_summary("download").unwrap().response_size,
            1 << 30
        );
        drop(store);
        let store = CaptureStore::open(ctx);
        assert_eq!(store.store_bytes(), retained as i64);
        let old_file = store
            .get_raw_session("download")
            .unwrap()
            .resp_body_file
            .unwrap();
        store
            .store_bytes
            .store(MAX_CAPTURE_STORE_BYTES - 64, Ordering::Relaxed);
        assert!(store.upsert(request("new", retained)).is_none());
        assert!(
            store
                .update_existing(request("download", retained + 65))
                .is_none()
        );
        assert!(store.body_dir().join(&old_file).is_file());
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        store
            .update_existing(request("download", retained + 64))
            .unwrap();
        assert_eq!(store.store_bytes(), MAX_CAPTURE_STORE_BYTES);
        assert!(!store.body_dir().join(old_file).exists());
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        store.update_existing(request("download", 512)).unwrap();
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 0);
    }

    #[test]
    fn rolling_history_credits_only_committed_evictions() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        store.set_history_limit(1).unwrap();
        let size = BODY_PREVIEW_LIMIT + 100;
        store.upsert(request("old", size)).unwrap();
        let old_file = store
            .body_dir()
            .join(persisted(&store, "old").response_file);
        let pruned = Arc::new(Mutex::new(Vec::new()));
        let seen = pruned.clone();
        store.set_on_pruned(move |ids| seen.lock().unwrap().extend(ids));
        store
            .store_bytes
            .store(MAX_CAPTURE_STORE_BYTES, Ordering::Relaxed);
        assert!(store.upsert(request("too-big", size + 1)).is_none());
        assert!(old_file.is_file());

        // A failed eviction rolls the new insert back, not just its body file.
        store.db.lock().unwrap().as_ref().unwrap().execute_batch(
            "CREATE TRIGGER stop_delete BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT, 'busy'); END;"
        ).unwrap();
        assert!(store.upsert(request("retry", size)).is_none());
        {
            let guard = store.db.lock().unwrap();
            let db = guard.as_ref().unwrap();
            assert_eq!(
                db.query_row("SELECT COUNT(*) FROM sessions", [], |row| row
                    .get::<_, i64>(0))
                    .unwrap(),
                1
            );
            db.execute_batch("DROP TRIGGER stop_delete;").unwrap();
        }
        assert!(old_file.is_file());
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        assert!(store.get_summary("old").is_ok());
        assert!(pruned.lock().unwrap().is_empty());

        store.upsert(request("next", size)).unwrap();
        assert_eq!(store.session_count(), 1);
        assert_eq!(store.store_bytes(), MAX_CAPTURE_STORE_BYTES);
        assert!(!old_file.exists());
        assert_eq!(pruned.lock().unwrap().as_slice(), ["old"]);
        drop(store);
        let store = CaptureStore::open(ctx);
        assert_eq!(store.session_count(), 1);
        assert!(store.get_summary("next").is_ok());
        assert_eq!(store.store_bytes(), size as i64);
    }

    #[test]
    fn aborted_database_update_keeps_previous_file_and_quota() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let retained = 600 * 1024;
        store.upsert(request("capture", retained)).unwrap();
        let file = persisted(&store, "capture").response_file;
        store.db.lock().unwrap().as_ref().unwrap().execute_batch(
            "CREATE TRIGGER test_abort BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT, 'blocked'); END;"
        ).unwrap();
        assert!(
            store
                .update_existing(request("capture", retained + 1))
                .is_none()
        );
        assert_eq!(persisted(&store, "capture").response_file, file);
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 1);
        assert_eq!(store.store_bytes(), retained as i64);
        assert_eq!(
            store.read_body_bytes("capture", true, 0, 1).unwrap().1,
            retained as u64
        );
    }

    #[test]
    fn sse_timeline_shares_the_quota_without_displacing_body_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let mut req = request("sse", 0);
        req.streaming = true;
        req.protocol = "SSE".into();
        let seq = store.upsert(req).unwrap().seq;
        let stats = crate::types::SseStats {
            event_count: 32,
            timeline: VecDeque::from([10; 32]),
            ..Default::default()
        };
        let body = b"data:a\n\n".repeat(64);
        store
            .update_stream_progress(
                "sse",
                StreamProgress {
                    duration: 10,
                    wire_bytes: 256,
                    preview: Some(&body[..256]),
                    stats: Some(&stats),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(store.store_bytes(), 512);
        store
            .store_bytes
            .store(MAX_CAPTURE_STORE_BYTES, Ordering::Relaxed);
        store
            .update_stream_progress(
                "sse",
                StreamProgress {
                    duration: 20,
                    wire_bytes: body.len(),
                    preview: Some(&body),
                    stats: Some(&stats),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(store.store_bytes(), MAX_CAPTURE_STORE_BYTES);
        let live = store.get_detail("sse").unwrap();
        assert!(live.sse_stats.unwrap().timeline.is_empty());
        assert!(!live.response_body_truncated);
        store
            .finish_stream("sse", seq, |req| {
                req.resp_body_raw = body.clone();
                req.sse_stats = Some(Box::new(stats));
            })
            .unwrap();
        let done = store.get_detail("sse").unwrap();
        assert_eq!(done.sse_stats.unwrap().event_count, 32);
        assert!(!done.response_body_truncated);
        assert_eq!(
            store.read_body_bytes("sse", true, 0, body.len()).unwrap().0,
            body
        );
        assert_eq!(store.store_bytes(), MAX_CAPTURE_STORE_BYTES);
    }

    #[test]
    fn finished_sse_keeps_valid_utf8_before_an_incomplete_character_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let mut bytes = "data: 你好\n\ndata: ".as_bytes().to_vec();
        bytes.push(0xe4);
        let store = CaptureStore::open(ctx.clone());
        let mut row = request("sse", bytes.len());
        row.protocol = "SSE".into();
        row.response_body_truncated = true;
        row.resp_body_raw = bytes.clone();
        row.response_body = encode_body_preview(&bytes);
        row.response_body_binary = is_binary_body(&bytes);
        row.sse_stats = Some(Box::default());
        store.upsert(row).unwrap();
        drop(store);

        let store = CaptureStore::open(ctx);
        let text = store
            .get_part_chunk("sse", "resp-body", 0, 0, 1024)
            .unwrap();
        assert_eq!(text.data, "data: 你好\n\ndata: \u{fffd}");
        assert!(
            text.eof && text.byte_offset == bytes.len() as i64 && text.total == text.byte_offset
        );
        assert_eq!(
            store.read_body_bytes("sse", true, 0, 1024).unwrap().0,
            bytes
        );
        assert_eq!(
            store
                .get_part_chunk("sse", "resp-hex", 0, 0, 1024)
                .unwrap()
                .data,
            hex::encode(&bytes)
        );
    }

    #[test]
    fn lossy_utf8_only_applies_to_finished_plain_or_decoded_sse_text() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let bytes = b"data: \xe4\xbd\xa0\xe4";
        for (id, protocol, encoding, decoded, failed, use_utf8) in [
            ("http", "HTTP", "", false, false, false),
            ("legacy", "SSE", "Identity", false, false, true),
            ("encoded", "SSE", "gzip", false, false, false),
            ("failed", "SSE", "gzip", false, true, false),
            ("decoded", "SSE", "gzip", true, false, true),
        ] {
            let mut row = request(id, bytes.len());
            row.protocol = protocol.into();
            row.resp_body_raw = bytes.to_vec();
            row.response_body_decoded = decoded;
            row.response_body_decode_failed = failed;
            if !encoding.is_empty() {
                row.response_headers
                    .insert("Content-Encoding".into(), encoding.into());
            }
            store.upsert(row).unwrap();
            let part = store.get_part_chunk(id, "resp-body", 0, 0, 1024).unwrap();
            let expected = if use_utf8 {
                "data: 你\u{fffd}".into()
            } else {
                latin1_preview(bytes)
            };
            assert_eq!(part.data, expected, "{id}");
        }
    }

    #[test]
    fn sse_live_utf8_cursor_waits_without_dropping_raw_bytes_or_quota() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let mut req = request("sse", 0);
        req.protocol = "SSE".into();
        req.streaming = true;
        store.upsert(req).unwrap();
        let stats = crate::types::SseStats::default();
        let publish = |sample: &[u8]| {
            store
                .update_stream_progress(
                    "sse",
                    StreamProgress {
                        duration: 1,
                        wire_bytes: sample.len(),
                        preview: Some(sample),
                        stats: Some(&stats),
                        ..Default::default()
                    },
                )
                .unwrap();
        };
        let text = |offset| {
            store
                .get_part_chunk("sse", "resp-body", 0, offset, 1024)
                .unwrap()
        };

        let mut body = "\u{feff}data: ".as_bytes().to_vec();
        publish(&body[..1]);
        let detail = store.get_detail("sse").unwrap();
        assert!(detail.response_body.is_empty() && !detail.response_body_binary);
        assert_eq!(detail.response_body_hex, "ef");
        let empty = text(0);
        assert!(empty.eof && empty.total == 0 && empty.byte_offset == 0);

        body.resize(300, b'a');
        let cursor = body.len() as i64;
        body.extend_from_slice("你".as_bytes());
        for n in 301..=302 {
            publish(&body[..n]);
            assert_eq!(store.store_bytes(), n as i64);
            assert_eq!(
                store.read_body_bytes("sse", true, 0, 1024).unwrap().0,
                body[..n]
            );
            let prefix = text(0);
            assert_eq!(prefix.data.as_bytes(), &body[..300]);
            assert!(prefix.eof && prefix.total == cursor && prefix.byte_offset == cursor);
            let next = text(cursor);
            assert!(next.data.is_empty() && next.eof && next.byte_offset == cursor);
        }
        publish(&body);
        let resumed = text(cursor);
        assert_eq!(resumed.data, "你");
        assert!(resumed.eof && resumed.byte_offset == body.len() as i64);

        body.resize(BODY_PREVIEW_LIMIT - 1, b'b');
        body.extend_from_slice("好\n\n".as_bytes());
        publish(&body);
        let detail = store.get_detail("sse").unwrap();
        assert!(detail.response_body_lazy);
        assert_eq!(
            detail.response_body.as_bytes(),
            &body[..BODY_PREVIEW_LIMIT - 1]
        );
        assert_eq!(text(BODY_PREVIEW_LIMIT as i64 - 1).data, "好\n\n");
        assert_eq!(store.store_bytes(), body.len() as i64);
    }

    #[test]
    fn live_sse_chunks_continue_after_the_inline_preview() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let mut req = request("sse", 0);
        req.protocol = "SSE".into();
        req.streaming = true;
        store.upsert(req).unwrap();
        let mut sample = b"data: ".to_vec();
        sample.resize(BODY_PREVIEW_LIMIT + 64, b'a');
        sample.extend_from_slice(b"\n\n");
        let first = sample.len();
        store
            .update_progress("sse", 1, first, false, Some(&sample))
            .unwrap();
        let cursor = store
            .get_part_chunk("sse", "resp-body", 0, 0, first)
            .unwrap()
            .byte_offset;
        assert_eq!(cursor, first as i64);
        let second = "data: 第二条\n\n";
        sample.extend_from_slice(second.as_bytes());
        store
            .update_progress("sse", 2, sample.len(), false, Some(&sample))
            .unwrap();
        let chunk = store
            .get_part_chunk("sse", "resp-body", 0, cursor, 1024)
            .unwrap();
        assert_eq!(chunk.data, second);
        assert_eq!(chunk.byte_offset, sample.len() as i64);
        assert_eq!(store.store_bytes(), sample.len() as i64);
        let detail = store.get_detail("sse").unwrap();
        assert!(detail.response_body_lazy);
        assert_eq!(detail.response_body.len(), BODY_PREVIEW_LIMIT);
        assert_eq!(persisted(&store, "sse").response_size, 0);
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 0);

        // A late tick or a rejected allocation must not rewind the live cursor.
        assert!(
            store
                .update_progress("sse", 1, first, false, Some(&sample[..first]))
                .is_none()
        );
        store
            .store_bytes
            .store(MAX_CAPTURE_STORE_BYTES, Ordering::Relaxed);
        sample.push(b'x');
        let summary = store
            .update_progress("sse", 3, sample.len(), false, Some(&sample))
            .unwrap();
        assert_eq!(summary.response_size, sample.len());
        assert!(store.get_detail("sse").unwrap().response_body_truncated);
        assert_eq!(store.store_bytes(), MAX_CAPTURE_STORE_BYTES);
        assert_eq!(
            store
                .get_part_chunk("sse", "resp-body", 0, cursor, 1024)
                .unwrap()
                .data,
            second
        );
    }

    #[test]
    fn progress_is_in_memory_only_and_never_revives_removed_streams() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let preview = vec![b'x'; 600 * 1024];
        for id in ["deleted", "cleared", "pruned"] {
            let mut req = request(id, 0);
            req.streaming = true;
            let seq = store.upsert(req).unwrap().seq;
            {
                let _busy = store.writer.lock();
                assert!(store.update_progress(id, 1, 1, false, None).is_none());
            }
            store
                .update_progress(id, 1, 300, false, Some(&preview[..300]))
                .unwrap();
            store
                .update_progress(id, 2, 1 << 30, true, Some(&preview))
                .unwrap();
            assert_eq!(store.store_bytes(), preview.len() as i64);
            assert_eq!(store.get_summary(id).unwrap().response_size, 1 << 30);
            assert_eq!(persisted(&store, id).response_size, 0);
            assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 0);
            match id {
                "deleted" => assert!(store.delete(id)),
                "cleared" => store.clear().unwrap(),
                _ => {
                    store.set_history_limit(1).unwrap();
                    store.upsert(request("next", 0)).unwrap();
                }
            }
            assert!(store.update_progress(id, 3, 0, false, None).is_none());
            assert!(store.update_existing(request(id, preview.len())).is_none());
            assert!(
                store
                    .finish_stream(id, seq, |_| panic!("removed stream"))
                    .is_none()
            );
            assert!(store.get_summary(id).is_err());
            assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 0);
        }
    }

    #[test]
    fn live_sse_over_quota_keeps_counting_without_growing_the_sample() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let mut req = request("stream", 0);
        req.streaming = true;
        store.upsert(req).unwrap();
        let body = vec![b's'; 1024];
        store
            .update_progress("stream", 1, 512, false, Some(&body[..512]))
            .unwrap();
        store
            .store_bytes
            .store(MAX_CAPTURE_STORE_BYTES, Ordering::Relaxed);
        let summary = store
            .update_progress("stream", 2, 1024, false, Some(&body))
            .unwrap();
        assert_eq!(summary.response_size, 1024);
        let entry = store.get_raw_session("stream").unwrap();
        assert_eq!(entry.resp_body_raw.len(), 512);
        assert!(entry.response_body_truncated);
        assert_eq!(store.store_bytes(), MAX_CAPTURE_STORE_BYTES);
        store.store_bytes.store(512, Ordering::Relaxed);
        store
            .update_progress("stream", 3, 1024, false, Some(&body))
            .unwrap();
        let entry = store.get_raw_session("stream").unwrap();
        assert_eq!(entry.resp_body_raw, body);
        assert!(!entry.response_body_truncated);
    }

    #[test]
    fn finish_stream_uses_the_upload_recovered_when_persistence_turns_off() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let mut req = request("upload", 0);
        req.streaming = true;
        req.req_body_raw = vec![b'u'; BODY_PREVIEW_LIMIT + 1];
        req.request_size = req.req_body_raw.len();
        req.total_size = req.request_size;
        let seq = store.upsert(req).unwrap().seq;
        store
            .update_progress("upload", 1, 3, false, Some(b"old"))
            .unwrap();
        let mut stale = store.get_raw_session("upload").unwrap();
        assert!(stale.req_body_file.is_some());
        store.set_persist_bodies(false).unwrap();
        stale.streaming = false;
        stale.resp_body_raw = b"done".to_vec();
        stale.response_size = 4;
        stale.total_size = stale.request_size + 4;
        // A stale file reference must still be rejected by the old API.
        assert!(store.update_existing(stale).is_none());
        let summary = store
            .finish_stream("upload", seq, |req| {
                assert!(store.writer.try_lock().is_none());
                assert!(req.memory_only_bodies && req.req_body_file.is_none());
                assert_eq!(req.req_body_raw.len(), BODY_PREVIEW_LIMIT + 1);
                assert!(req.resp_body_raw.is_empty() && req.response_body.is_empty());
                req.resp_body_raw = b"done".to_vec();
                req.response_body = "done".into();
                req.response_size = 4;
                req.total_size = req.request_size + 4;
            })
            .unwrap();
        assert!(!summary.streaming);
        assert_eq!(summary.seq, seq);
        assert_eq!(summary.response_size, 4);
        let live = store.get_raw_session("upload").unwrap();
        assert_eq!(live.req_body_raw, vec![b'u'; BODY_PREVIEW_LIMIT + 1]);
        assert_eq!(live.resp_body_raw, b"done");
        assert_eq!(store.store_bytes(), (BODY_PREVIEW_LIMIT + 5) as i64);
        let saved = persisted(&store, "upload");
        assert!(!saved.streaming && !saved.request_body_on_disk);
        assert!(saved.req_body_b64.is_empty() && saved.resp_body_b64.is_empty());
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 0);
        drop(store);
        let reopened = CaptureStore::open(ctx);
        let row = reopened.get_raw_session("upload").unwrap();
        assert!(!row.streaming && !row.response_body_truncated);
        assert_eq!(row.response_size, 4);
        assert!(row.req_body_raw.is_empty() && row.resp_body_raw.is_empty());
    }

    #[test]
    fn finish_stream_rejects_reused_ids_and_duplicate_completions() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let mut req = request("stream", 0);
        req.streaming = true;
        let old = store.upsert(req.clone()).unwrap();
        assert!(store.delete("stream"));
        let current = store.upsert(req).unwrap();
        assert_ne!(old.seq, current.seq);
        assert!(
            store
                .finish_stream("stream", old.seq, |_| panic!("reused id"))
                .is_none()
        );
        assert!(store.get_summary("stream").unwrap().streaming);
        let finished = store
            .finish_stream("stream", current.seq, |req| req.duration = 7)
            .unwrap();
        assert!(!finished.streaming);
        assert!(
            store
                .finish_stream("stream", current.seq, |_| panic!("finished"))
                .is_none()
        );
        assert_eq!(store.get_summary("stream").unwrap().duration, 7);
        assert_eq!(store.revision(), finished.revision);
    }

    #[test]
    fn stream_finalization_keeps_dissect_results_and_reports_over_quota_once() {
        for over_quota in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let warnings = Arc::new(AtomicU64::new(0));
            let count = warnings.clone();
            let ctx = Context::new(dir.path().into()).with_emitter(move |name, _| {
                if name == "sniff-capture-warn" {
                    count.fetch_add(1, Ordering::Relaxed);
                }
            });
            let store = CaptureStore::open(ctx.clone());
            let mut req = request("stream", 0);
            req.streaming = true;
            store.upsert(req).unwrap();
            let retained = vec![b'p'; 1024];
            store
                .update_progress("stream", 50, retained.len(), false, Some(&retained))
                .unwrap();
            store
                .patch_dissect(
                    "stream",
                    DissectPatch {
                        label: "decoded".into(),
                        summary: "later patch".into(),
                        frames: Some(vec![crate::types::DissectFrameView {
                            body: "decoded body".into(),
                            ..Default::default()
                        }]),
                        ..Default::default()
                    },
                )
                .unwrap();
            if over_quota {
                store
                    .store_bytes
                    .store(MAX_CAPTURE_STORE_BYTES - 1, Ordering::Relaxed);
            }
            let mut final_req = request("stream", 4096);
            final_req.duration = 200;
            let timings = Some(crate::types::CaptureTimings {
                wait: 20,
                receive: 180,
                ..Default::default()
            });
            final_req.timings = timings;
            final_req.response_body_decoded = true;
            let summary = store.update_existing(final_req).unwrap();
            assert!(!summary.streaming);
            assert_eq!(summary.response_size, 4096);
            assert_eq!(summary.duration, 200);
            assert_eq!(warnings.load(Ordering::Relaxed), u64::from(over_quota));
            assert!(
                store
                    .update_progress("stream", 300, 8000, false, None)
                    .is_none()
            );
            drop(store);
            let store = CaptureStore::open(ctx);
            let saved = store.get_raw_session("stream").unwrap();
            assert!(!saved.streaming);
            assert_eq!(saved.dissect_summary, "later patch");
            assert_eq!(saved.dissect_frames[0].body, "decoded body");
            assert_eq!(saved.response_body_truncated, over_quota);
            assert_eq!(saved.timings, timings);
            assert_eq!(saved.response_body_decoded, !over_quota);
            assert_eq!(saved.response_size, 4096);
            assert_eq!(
                saved.resp_body_raw,
                if over_quota {
                    retained
                } else {
                    vec![b'x'; 4096]
                }
            );
        }
    }

    #[test]
    fn restarting_an_unfinished_stream_marks_it_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let mut req = request("interrupted", 0);
        req.streaming = true;
        assert!(store.upsert(req).unwrap().streaming);
        drop(store);
        let store = CaptureStore::open(ctx);
        let req = store.get_raw_session("interrupted").unwrap();
        assert!(!req.streaming);
        assert!(req.response_body_truncated);
    }

    #[test]
    fn concurrent_disabling_and_commit_leave_no_file_or_body() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut req = request("concurrent", 600 * 1024);
                req.req_body_raw = vec![b'y'; 600 * 1024];
                start.wait();
                store.upsert(req).unwrap();
            });
            start.wait();
            store.set_persist_bodies(false).unwrap();
        });
        let row = persisted(&store, "concurrent");
        assert!(!row.request_body_on_disk && !row.response_body_on_disk);
        assert!(row.req_body_b64.is_empty() && row.resp_body_b64.is_empty());
        assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 0);
    }

    #[test]
    fn ws_message_size_and_stored_prefix_survive_a_snapshot_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let path = dir.path().join("messages.json");
        store.upsert(request("ws", 0)).unwrap();
        let wire_size = (4 << 20) + 11;
        for from_client in [true, false] {
            let frame = WsFrame {
                index: usize::from(!from_client),
                frame_type: 2,
                from_client,
                timestamp: Utc::now(),
                size: wire_size,
                text: String::new(),
                binary: true,
                content_hex: String::new(),
                truncated: true,
                content_raw: vec![b'a'; 200],
            };
            store.append_ws_frame("ws", frame).unwrap();
        }
        assert!(persisted(&store, "ws").ws_messages.is_empty());
        store.write_snapshot_to_file(&path, None).unwrap();
        store.read_snapshot_from_file(&path).unwrap();
        let req = store.get_raw_session("ws").unwrap();
        assert_eq!(req.ws_message_count, 2);
        assert_eq!(
            (req.request_size, req.response_size, req.total_size),
            (wire_size, wire_size, 2 * wire_size)
        );
        assert_eq!(store.store_bytes(), 400);
        assert_eq!(req.ws_messages.len(), 2);
        for frame in req.ws_messages {
            assert_eq!(frame.size, wire_size);
            assert!(frame.truncated);
            assert_eq!(frame.content_raw.len(), 200);
        }
    }

    #[test]
    fn persistence_off_omits_ws_and_dissect_bodies_and_charges_only_retained_data() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        store.set_persist_bodies(false).unwrap();
        store.upsert(request("ws", 0)).unwrap();
        let frame = WsFrame {
            index: 0,
            frame_type: 1,
            from_client: false,
            timestamp: Utc::now(),
            size: 1 << 30,
            text: "sensitive".repeat(50),
            binary: false,
            content_hex: String::new(),
            truncated: true,
            content_raw: vec![b'a'; 450],
        };
        store.append_ws_frame("ws", frame.clone()).unwrap();
        assert_eq!(store.store_bytes(), 450);
        store
            .store_bytes
            .store(MAX_CAPTURE_STORE_BYTES - 1, Ordering::Relaxed);
        assert!(store.append_ws_frame("ws", frame).is_none());
        let patch = DissectPatch {
            summary: "sensitive".into(),
            frames: Some(vec![crate::types::DissectFrameView {
                body: "sensitive".into(),
                ..Default::default()
            }]),
            ..Default::default()
        };
        store.patch_dissect("ws", patch).unwrap();
        let raw = store.get_raw_session("ws").unwrap();
        assert_eq!(raw.ws_messages.len(), 1);
        assert_eq!(raw.response_size, 1 << 30);
        assert_eq!(raw.dissect_frames[0].body, "sensitive");
        let row = persisted(&store, "ws");
        assert!(row.ws_messages.is_empty());
        assert!(row.dissect_frames.is_empty() && row.dissect_summary.is_empty());
    }

    #[test]
    fn unreadable_policy_does_not_reenable_body_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HISTORY_POLICY_FILE);
        for data in ["", "invalid"] {
            fs::write(&path, data).unwrap();
            let store = CaptureStore::open(Context::new(dir.path().into()));
            assert!(!store.persist_bodies());
            assert!(!store.history_load_error().is_empty());
            store
                .upsert(request("memory", BODY_PREVIEW_LIMIT + 1))
                .unwrap();
            assert_eq!(fs::read_dir(store.body_dir()).unwrap().count(), 0);
            assert_eq!(fs::read_to_string(&path).unwrap(), data);
        }
    }

    #[test]
    fn legacy_ws_migration_tolerates_preexisting_ws_frames_from_version_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let store = CaptureStore::open(ctx.clone());
        let path = dir.path().join("legacy.json");
        fs::write(&path, legacy_snapshot().to_string()).unwrap();
        store.read_snapshot_from_file(&path).unwrap();
        // Simulate opening in 2.0.1 where detail_json regained inline wsMessages
        // while ws_frames still held frame_index=1 for session "last".
        let mut raw = persisted(&store, "last");
        raw.ws_messages = vec![PersistedWsFrame {
            index: 1,
            frame_type: 1,
            from_client: false,
            timestamp: Utc::now(),
            size: 7,
            text: "updated".into(),
            binary: false,
            truncated: false,
            content_b64: B64.encode(b"updated"),
        }];
        let detail_json = serde_json::to_vec(&raw).unwrap();
        store
            .db
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .execute(
                "UPDATE sessions SET detail_json = ?1 WHERE id = 'last'",
                [detail_json],
            )
            .unwrap();
        drop(store);

        let reopened = CaptureStore::open(ctx);
        assert!(reopened.history_load_error().is_empty());
        let migrated = reopened.get_raw_session("last").unwrap();
        assert_eq!(migrated.ws_messages.len(), 1);
        assert_eq!(migrated.ws_messages[0].text, "updated");
        assert!(persisted(&reopened, "last").ws_messages.is_empty());
    }

    #[test]
    fn legacy_encoded_session_without_decoded_flag_is_not_marked_truncated_on_purge() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let len = 600 * 1024;
        let mut req = request("legacy-gzip", len);
        req.response_headers
            .insert("Content-Encoding".into(), "gzip".into());
        // Simulate 2.0.1 where decoded disk body was shorter than incompressible gzip wire size.
        req.response_body_decoded = false;
        req.response_size = len + 24;
        req.total_size = req.response_size;
        store.upsert(req).unwrap();
        store.set_persist_bodies(false).unwrap();
        let retained = store.get_raw_session("legacy-gzip").unwrap();
        assert_eq!(retained.resp_body_raw.len(), len);
        assert!(!retained.response_body_truncated);
    }
}
