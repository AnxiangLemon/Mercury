pub mod config;
pub mod protocol;

use crate::nic::NicManager;
use crate::proxy::CaptureManager;
use crate::types::{DissectFrameView, DissectPatch, HeadKV, PacketData};
use config::{DissectorConfig, DissectorStore, HttpMatchInput};
use mercury_core::Context;
use parking_lot::Mutex;
use protocol::{
    AppendMsg, CloseMsg, ConnMeta, HttpMeta, OpenMsg, PROTOCOL_VERSION, PbDecodeRequest, PingMsg,
    PongMsg, ResultMsg, SessionEvent, StreamChunk,
};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;

const MAX_DISSECT_LOG: usize = 1000;

struct LiveSession {
    _session_id: String,
    conn_key: String,
    _dissector_id: String,
    tx: mpsc::UnboundedSender<FeedCmd>,
}

enum FeedCmd {
    Packet(Box<PacketData>),
    Close(String),
}

pub struct DissectManager {
    ctx: Context,
    pub store: Arc<DissectorStore>,
    http_client: reqwest::Client,
    sessions: Mutex<HashMap<String, LiveSession>>, // session_id -> LiveSession
    conn_to_session: Mutex<HashMap<String, String>>, // conn_key -> session_id
    log: Mutex<VecDeque<SessionEvent>>,
    http_auto_dissect: AtomicBool,
    http_batch_inflight: AtomicBool,
}

impl DissectManager {
    pub fn new(ctx: Context) -> Arc<Self> {
        let store = Arc::new(DissectorStore::new(&ctx));
        let _ = store.load();
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();

        Arc::new(Self {
            ctx,
            store,
            http_client,
            sessions: Mutex::new(HashMap::new()),
            conn_to_session: Mutex::new(HashMap::new()),
            log: Mutex::new(VecDeque::new()),
            http_auto_dissect: AtomicBool::new(false),
            http_batch_inflight: AtomicBool::new(false),
        })
    }

    pub fn list_dissectors(&self) -> Result<String, String> {
        self.store.load()?;
        serde_json::to_string(&self.store.list()).map_err(|e| e.to_string())
    }

    pub fn save_dissector(&self, config_json: &str) -> Result<String, String> {
        let cfg: DissectorConfig =
            serde_json::from_str(config_json).map_err(|e| format!("配置 JSON 无效: {e}"))?;
        self.store.save(cfg)?;
        self.list_dissectors()
    }

    pub fn delete_dissector(&self, id: &str) -> Result<String, String> {
        self.store.delete(id)?;
        self.list_dissectors()
    }

    pub fn get_dissectors_dir(&self) -> String {
        self.store.dir().display().to_string()
    }

    pub async fn ping_dissector(&self, id: &str) -> Result<String, String> {
        self.store.load()?;
        let cfg = self
            .store
            .get(id)
            .ok_or_else(|| format!("解析器不存在: {id}"))?;
        let msg = PingMsg {
            v: PROTOCOL_VERSION,
            msg_type: "ping".into(),
            id: Uuid::new_v4().to_string(),
        };
        let val = self.post_json(&cfg, &msg).await?;
        let pong: PongMsg =
            serde_json::from_value(val).map_err(|e| format!("解析器 pong 格式无效: {e}"))?;
        serde_json::to_string(&pong).map_err(|e| e.to_string())
    }

    pub async fn pb_decode(
        &self,
        dissector_id: &str,
        hex_data: &str,
        cgi: i32,
        direction: &str,
    ) -> Result<String, String> {
        self.store.load()?;
        let cfg = if dissector_id.trim().is_empty() {
            self.store
                .list()
                .into_iter()
                .find(|c| c.enabled && c.transport == "http")
                .ok_or_else(|| "未找到可用的 HTTP 解析器".to_owned())?
        } else {
            self.store
                .get(dissector_id.trim())
                .ok_or_else(|| format!("解析器不存在: {dissector_id}"))?
        };
        let base_url = cfg
            .http
            .as_ref()
            .map(|h| h.url.trim_end_matches('/'))
            .unwrap_or("");
        let url = format!("{base_url}/pb/decode");
        let req = PbDecodeRequest {
            v: PROTOCOL_VERSION,
            hex: hex_data.to_owned(),
            cgi,
            direction: direction.to_owned(),
        };
        let timeout = Duration::from_millis(cfg.timeout_ms.max(1000) as u64);
        let mut builder = self.http_client.post(&url).timeout(timeout).json(&req);
        if let Some(http_cfg) = &cfg.http {
            for (k, v) in &http_cfg.headers {
                builder = builder.header(k, v);
            }
        }
        let resp = builder
            .send()
            .await
            .map_err(|e| format!("请求解析器 /pb/decode 失败: {e}"))?;
        let text = resp
            .text()
            .await
            .map_err(|e| format!("读取解析器响应失败: {e}"))?;
        Ok(text)
    }

    pub fn set_http_auto_dissect(&self, enabled: bool) -> String {
        self.http_auto_dissect.store(enabled, Ordering::Relaxed);
        json!({ "ok": true, "enabled": enabled }).to_string()
    }

    pub fn is_http_auto_dissect(&self) -> bool {
        self.http_auto_dissect.load(Ordering::Relaxed)
    }

    pub fn tail_log(&self, conn_key: &str, limit: usize) -> Vec<SessionEvent> {
        let log = self.log.lock();
        let mut out: Vec<SessionEvent> = log
            .iter()
            .rev()
            .filter(|ev| conn_key.is_empty() || ev.conn_key == conn_key)
            .take(limit)
            .cloned()
            .collect();
        out.reverse();
        out
    }

    fn emit_event(&self, ev: SessionEvent) {
        if ev.status == "frame" || ev.status == "error" {
            let mut log = self.log.lock();
            if log.len() >= MAX_DISSECT_LOG {
                log.pop_front();
            }
            let mut compact = ev.clone();
            compact.wire_hex.clear();
            compact.tree.clear();
            log.push_back(compact);
        }
        self.ctx.emit("dissect:result", json!(ev));
    }

    pub fn on_nic_packet(&self, conn_key: &str, pkt: &PacketData) {
        let tx = {
            let map = self.conn_to_session.lock();
            let Some(sid) = map.get(conn_key) else {
                return;
            };
            self.sessions.lock().get(sid).map(|s| s.tx.clone())
        };
        if let Some(tx) = tx {
            let _ = tx.send(FeedCmd::Packet(Box::new(pkt.clone())));
        }
    }

    pub fn stop_session(&self, session_id: &str, reason: &str) -> Result<String, String> {
        let removed = self.sessions.lock().remove(session_id);
        if let Some(s) = removed {
            self.conn_to_session.lock().remove(&s.conn_key);
            let _ = s.tx.send(FeedCmd::Close(reason.to_owned()));
        }
        Ok(r#"{"ok":true}"#.into())
    }

    pub fn stop_all(&self, reason: &str) {
        let all: Vec<LiveSession> = self.sessions.lock().drain().map(|(_, v)| v).collect();
        self.conn_to_session.lock().clear();
        for s in all {
            let _ = s.tx.send(FeedCmd::Close(reason.to_owned()));
        }
    }

    /// Start a TCP/UDP streaming dissect session on a NIC connection.
    pub async fn start_nic_session(
        self: &Arc<Self>,
        nic: &Arc<NicManager>,
        conn_key: &str,
        dissector_id: &str,
    ) -> Result<String, String> {
        self.store.load()?;
        let cfg = self
            .store
            .get(dissector_id)
            .ok_or_else(|| format!("解析器不存在: {dissector_id}"))?;
        let conn = nic
            .get_connection_summary(conn_key)
            .ok_or_else(|| format!("连接不存在: {conn_key}"))?;

        // Stop previous session on same conn_key if any
        if let Some(old_sid) = self.conn_to_session.lock().get(conn_key).cloned() {
            let _ = self.stop_session(&old_sid, "restarted");
        }

        let session_id = format!("s-{}", Uuid::new_v4().simple());
        let binding = if conn.protocol.eq_ignore_ascii_case("UDP") {
            "udp"
        } else {
            "tcp-stream"
        };

        let open_msg = OpenMsg {
            v: PROTOCOL_VERSION,
            msg_type: "open".into(),
            session_id: session_id.clone(),
            binding: binding.into(),
            meta: ConnMeta {
                conn_key: conn.key.clone(),
                protocol: conn.protocol.clone(),
                src_ip: conn.src_ip.clone(),
                src_port: conn.src_port,
                dst_ip: conn.dst_ip.clone(),
                dst_port: conn.dst_port,
                process: String::new(),
                http: None,
            },
            stream: StreamChunk {
                hex: String::new(),
                byte_offset: 0,
                direction: "out".into(),
                role: String::new(),
                start: false,
                gap: 0,
            },
            streams: Vec::new(),
        };

        let open_resp = self.post_json(&cfg, &open_msg).await?;
        let (tx, mut rx) = mpsc::unbounded_channel::<FeedCmd>();
        self.sessions.lock().insert(
            session_id.clone(),
            LiveSession {
                _session_id: session_id.clone(),
                conn_key: conn_key.to_owned(),
                _dissector_id: cfg.id.clone(),
                tx,
            },
        );
        self.conn_to_session
            .lock()
            .insert(conn_key.to_owned(), session_id.clone());

        self.emit_event(SessionEvent {
            session_id: session_id.clone(),
            conn_key: conn_key.to_owned(),
            dissector_id: cfg.id.clone(),
            status: "opened".into(),
            ..Default::default()
        });

        // Process any results returned directly from open
        let mut frame_counter = 0i32;
        for r in extract_results(open_resp) {
            if r.status == "frame" {
                frame_counter += 1;
            }
            self.emit_event(result_to_event(
                &session_id,
                conn_key,
                &cfg.id,
                r,
                frame_counter,
            ));
        }

        // Snapshot historical packets for this connection
        let hist_ids = nic.get_connection_packet_ids(conn_key);
        let mut hist_pkts: Vec<PacketData> = hist_ids
            .iter()
            .filter_map(|id| nic.lookup_packet(id))
            .collect();
        if cfg.history_order != "time" {
            // Default "direction": send all outbound packets first, then inbound
            hist_pkts.sort_by_key(|p| {
                let is_out = p.src_ip == conn.src_ip && p.src_port == conn.src_port;
                (u8::from(!is_out), p.capture_seq)
            });
        }

        let mgr = self.clone();
        let nic_ref = nic.clone();
        let sid = session_id.clone();
        let ck = conn_key.to_owned();
        let conn_src_ip = conn.src_ip.clone();
        let conn_src_port = conn.src_port;

        tokio::spawn(async move {
            #[derive(Clone)]
            struct Mark {
                end: i64,
                packet_id: String,
                capture_seq: u64,
                ts: String,
            }
            let mut out_offset = 0i64;
            let mut in_offset = 0i64;
            let mut out_parse_off = 0i64;
            let mut in_parse_off = 0i64;
            let mut out_marks: Vec<Mark> = Vec::new();
            let mut in_marks: Vec<Mark> = Vec::new();

            let attach_timeline = |ev: &mut SessionEvent,
                                   consumed: i64,
                                   parse_off: &mut i64,
                                   marks: &mut Vec<Mark>| {
                if ev.status != "frame" || consumed <= 0 {
                    return;
                }
                let start = *parse_off;
                let end = start + consumed;
                *parse_off = end;
                ev.wire_start = start;
                ev.wire_end = end;
                ev.frame_id = format!("{}-{}-{}", ev.session_id, ev.direction, ev.frame_index);
                let mut ids = Vec::new();
                for m in marks.iter() {
                    if m.end > start {
                        ids.push(m.packet_id.clone());
                        ev.timestamp = m.ts.clone();
                        ev.capture_seq = m.capture_seq;
                        if m.end >= end {
                            break;
                        }
                    }
                }
                if let Some(first) = ids.first() {
                    ev.start_capture_id = first.clone();
                }
                if let Some(last) = ids.last() {
                    ev.end_capture_id = last.clone();
                }
                ev.capture_ids = ids;
                marks.retain(|m| m.end > end);
            };

            let feed_one = |pkt: &PacketData,
                            out_off: &mut i64,
                            in_off: &mut i64,
                            out_m: &mut Vec<Mark>,
                            in_m: &mut Vec<Mark>|
             -> Option<(AppendMsg, bool)> {
                if pkt.payload_size == 0 {
                    return None;
                }
                let payload = nic_ref.read_packet_payload(pkt).ok()?;
                if payload.is_empty() {
                    return None;
                }
                let is_out = pkt.src_ip == conn_src_ip && pkt.src_port == conn_src_port;
                let dir = if is_out { "out" } else { "in" };
                let ts = pkt.timestamp.to_rfc3339();
                let off = if is_out {
                    let cur = *out_off;
                    *out_off += payload.len() as i64;
                    if out_m.len() < 65536 {
                        out_m.push(Mark {
                            end: *out_off,
                            packet_id: pkt.id.clone(),
                            capture_seq: pkt.capture_seq,
                            ts,
                        });
                    }
                    cur
                } else {
                    let cur = *in_off;
                    *in_off += payload.len() as i64;
                    if in_m.len() < 65536 {
                        in_m.push(Mark {
                            end: *in_off,
                            packet_id: pkt.id.clone(),
                            capture_seq: pkt.capture_seq,
                            ts,
                        });
                    }
                    cur
                };
                Some((
                    AppendMsg {
                        v: PROTOCOL_VERSION,
                        msg_type: "append".into(),
                        session_id: sid.clone(),
                        stream: StreamChunk {
                            hex: hex::encode(&payload),
                            byte_offset: off,
                            direction: dir.into(),
                            role: String::new(),
                            start: pkt.stream_start,
                            gap: 0,
                        },
                    },
                    is_out,
                ))
            };

            // 1. Feed historical packets
            for pkt in &hist_pkts {
                if let Some((msg, default_out)) = feed_one(
                    pkt,
                    &mut out_offset,
                    &mut in_offset,
                    &mut out_marks,
                    &mut in_marks,
                ) {
                    match mgr.post_json(&cfg, &msg).await {
                        Ok(val) => {
                            for r in extract_results(val) {
                                let consumed = r.consumed;
                                if r.status == "frame" {
                                    frame_counter += 1;
                                }
                                let mut ev = result_to_event(&sid, &ck, &cfg.id, r, frame_counter);
                                if ev.direction.is_empty() {
                                    ev.direction = if default_out { "out" } else { "in" }.into();
                                }
                                if ev.direction == "in" {
                                    attach_timeline(
                                        &mut ev,
                                        consumed,
                                        &mut in_parse_off,
                                        &mut in_marks,
                                    );
                                } else {
                                    attach_timeline(
                                        &mut ev,
                                        consumed,
                                        &mut out_parse_off,
                                        &mut out_marks,
                                    );
                                }
                                mgr.emit_event(ev);
                            }
                        }
                        Err(e) => {
                            mgr.emit_event(SessionEvent {
                                session_id: sid.clone(),
                                conn_key: ck.clone(),
                                dissector_id: cfg.id.clone(),
                                status: "error".into(),
                                error: e,
                                ..Default::default()
                            });
                            break;
                        }
                    }
                }
            }

            // 2. Feed live packets until closed
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    FeedCmd::Packet(pkt) => {
                        if let Some((msg, default_out)) = feed_one(
                            &pkt,
                            &mut out_offset,
                            &mut in_offset,
                            &mut out_marks,
                            &mut in_marks,
                        ) {
                            match mgr.post_json(&cfg, &msg).await {
                                Ok(val) => {
                                    for r in extract_results(val) {
                                        let consumed = r.consumed;
                                        if r.status == "frame" {
                                            frame_counter += 1;
                                        }
                                        let mut ev =
                                            result_to_event(&sid, &ck, &cfg.id, r, frame_counter);
                                        if ev.direction.is_empty() {
                                            ev.direction =
                                                if default_out { "out" } else { "in" }.into();
                                        }
                                        if ev.direction == "in" {
                                            attach_timeline(
                                                &mut ev,
                                                consumed,
                                                &mut in_parse_off,
                                                &mut in_marks,
                                            );
                                        } else {
                                            attach_timeline(
                                                &mut ev,
                                                consumed,
                                                &mut out_parse_off,
                                                &mut out_marks,
                                            );
                                        }
                                        mgr.emit_event(ev);
                                    }
                                }
                                Err(e) => {
                                    mgr.emit_event(SessionEvent {
                                        session_id: sid.clone(),
                                        conn_key: ck.clone(),
                                        dissector_id: cfg.id.clone(),
                                        status: "error".into(),
                                        error: e,
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    }
                    FeedCmd::Close(reason) => {
                        let _ = mgr
                            .post_json(
                                &cfg,
                                &CloseMsg {
                                    v: PROTOCOL_VERSION,
                                    msg_type: "close".into(),
                                    session_id: sid.clone(),
                                    reason,
                                },
                            )
                            .await;
                        mgr.emit_event(SessionEvent {
                            session_id: sid.clone(),
                            conn_key: ck.clone(),
                            dissector_id: cfg.id.clone(),
                            status: "closed".into(),
                            ..Default::default()
                        });
                        break;
                    }
                }
            }
        });

        Ok(json!({ "ok": true, "sessionId": session_id }).to_string())
    }

    /// Dissect a single HTTP or WebSocket capture session.
    pub async fn dissect_http_session(
        &self,
        proxy: &CaptureManager,
        capture_id: &str,
        dissector_id: &str,
        force: bool,
    ) -> Result<Value, String> {
        let capture_id = capture_id.trim();
        if capture_id.is_empty() {
            return Err("captureId 必填".into());
        }
        let req = proxy
            .store
            .get_raw_session(capture_id)
            .ok_or_else(|| format!("会话不存在: {capture_id}"))?;
        if req.protocol == "SSE" {
            return Ok(json!({
                "ok": false, "captureId": capture_id, "status": "skip",
                "skipped": true, "error": "暂不支持解析 SSE"
            }));
        }
        let is_ws = req.protocol == "WebSocket";
        if is_ws && !force {
            return Ok(json!({
                "ok": false, "captureId": capture_id, "status": "skip",
                "skipped": true, "error": "WebSocket 需手动解析"
            }));
        }
        if !force && !req.dissect_status.is_empty() {
            return Ok(json!({
                "ok": req.dissect_status == "parsed",
                "captureId": capture_id,
                "status": req.dissect_status,
                "dissectorId": req.dissector_id,
                "label": req.dissect_label,
                "cmd": req.dissect_cmd,
                "tags": req.dissect_tags,
                "summary": req.dissect_summary,
                "skipped": req.dissect_status == "skip",
            }));
        }

        self.store.load()?;
        let binding = if is_ws { "websocket" } else { "http-exchange" };
        let candidates: Vec<DissectorConfig> = if !dissector_id.trim().is_empty() {
            self.store.get(dissector_id.trim()).into_iter().collect()
        } else {
            let input = HttpMatchInput {
                protocol: &req.protocol,
                method: &req.method,
                host: &req.host,
                path: &req.path,
                url: &req.url,
                content_type: &req.content_type,
                app_name: &req.app_name,
            };
            self.store
                .list()
                .into_iter()
                .filter(|c| c.matches_http(binding, &input))
                .collect()
        };

        if candidates.is_empty() {
            return Ok(json!({
                "ok": false, "captureId": capture_id, "status": "skip",
                "skipped": true, "error": "无匹配解析器"
            }));
        }

        let req_body = proxy.store.read_full_body(&req, false).unwrap_or_default();
        let resp_body = proxy.store.read_full_body(&req, true).unwrap_or_default();

        for cfg in candidates {
            let sid = format!("http-{}", Uuid::new_v4().simple());
            let mut acc = HttpDissectAccum::default();

            let http_meta = HttpMeta {
                capture_id: req.id.clone(),
                method: req.method.clone(),
                scheme: req.scheme.clone(),
                host: req.host.clone(),
                path: req.path.clone(),
                url: req.url.clone(),
                status_code: req.status_code,
                content_type: req.content_type.clone(),
                request_headers: req.headers.clone(),
                response_headers: req.response_headers.clone(),
            };
            let meta = ConnMeta {
                conn_key: req.id.clone(),
                protocol: req.protocol.clone(),
                process: req.app_name.clone(),
                http: Some(http_meta),
                ..Default::default()
            };

            if is_ws {
                let open_msg = OpenMsg {
                    v: PROTOCOL_VERSION,
                    msg_type: "open".into(),
                    session_id: sid.clone(),
                    binding: "websocket".into(),
                    meta,
                    stream: StreamChunk::default(),
                    streams: Vec::new(),
                };
                if let Ok(val) = self.post_json(&cfg, &open_msg).await {
                    acc.collect(extract_results(val));
                }
                for m in &req.ws_messages {
                    if acc.skipped {
                        break;
                    }
                    let raw = if !m.content_raw.is_empty() {
                        m.content_raw.as_slice()
                    } else {
                        m.text.as_bytes()
                    };
                    let append = AppendMsg {
                        v: PROTOCOL_VERSION,
                        msg_type: "append".into(),
                        session_id: sid.clone(),
                        stream: StreamChunk {
                            hex: hex::encode(raw),
                            byte_offset: 0,
                            direction: if m.from_client { "out" } else { "in" }.into(),
                            role: if m.frame_type == 1 {
                                "wsText"
                            } else {
                                "wsBinary"
                            }
                            .into(),
                            start: false,
                            gap: 0,
                        },
                    };
                    if let Ok(val) = self.post_json(&cfg, &append).await {
                        acc.collect(extract_results(val));
                    }
                }
            } else {
                let req_chunk = StreamChunk {
                    hex: hex::encode(&req_body),
                    byte_offset: 0,
                    direction: "out".into(),
                    role: "requestBody".into(),
                    start: true,
                    gap: 0,
                };
                let resp_chunk = StreamChunk {
                    hex: hex::encode(&resp_body),
                    byte_offset: 0,
                    direction: "in".into(),
                    role: "responseBody".into(),
                    start: true,
                    gap: 0,
                };
                let open_msg = OpenMsg {
                    v: PROTOCOL_VERSION,
                    msg_type: "open".into(),
                    session_id: sid.clone(),
                    binding: "http-exchange".into(),
                    meta,
                    stream: req_chunk.clone(),
                    streams: vec![req_chunk, resp_chunk.clone()],
                };
                match self.post_json(&cfg, &open_msg).await {
                    Ok(val) => acc.collect(extract_results(val)),
                    Err(e) => acc.last_err = e,
                }
                if !acc.skipped && !resp_body.is_empty() {
                    let append = AppendMsg {
                        v: PROTOCOL_VERSION,
                        msg_type: "append".into(),
                        session_id: sid.clone(),
                        stream: resp_chunk,
                    };
                    if let Ok(val) = self.post_json(&cfg, &append).await {
                        acc.collect(extract_results(val));
                    }
                }
            }

            let _ = self
                .post_json(
                    &cfg,
                    &CloseMsg {
                        v: PROTOCOL_VERSION,
                        msg_type: "close".into(),
                        session_id: sid,
                        reason: "done".into(),
                    },
                )
                .await;

            if acc.skipped {
                continue;
            }

            if !acc.frames.is_empty() {
                proxy.patch_dissect(
                    capture_id,
                    DissectPatch {
                        status: "parsed".into(),
                        dissector_id: cfg.id.clone(),
                        label: acc.label.clone(),
                        cmd: acc.cmd.clone(),
                        tags: Some(acc.tags.clone()),
                        summary: acc.summary.clone(),
                        frames: Some(acc.frames),
                    },
                );
                return Ok(json!({
                    "ok": true,
                    "captureId": capture_id,
                    "dissectorId": cfg.id,
                    "status": "parsed",
                    "label": acc.label,
                    "cmd": acc.cmd,
                    "tags": acc.tags,
                    "summary": acc.summary,
                }));
            }
            if !acc.last_err.is_empty() {
                proxy.patch_dissect(
                    capture_id,
                    DissectPatch {
                        status: "error".into(),
                        dissector_id: cfg.id.clone(),
                        summary: acc.last_err.clone(),
                        ..Default::default()
                    },
                );
                return Ok(json!({
                    "ok": false,
                    "captureId": capture_id,
                    "dissectorId": cfg.id,
                    "status": "error",
                    "error": acc.last_err,
                }));
            }
        }

        proxy.patch_dissect(
            capture_id,
            DissectPatch {
                status: "skip".into(),
                ..Default::default()
            },
        );
        Ok(json!({
            "ok": false,
            "captureId": capture_id,
            "status": "skip",
            "skipped": true,
            "error": "解析器未认领",
        }))
    }

    pub async fn batch_http_dissect(&self, proxy: &CaptureManager) -> Result<String, String> {
        if self
            .http_batch_inflight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("批量解析进行中".into());
        }
        struct ResetFlag<'a>(&'a AtomicBool);
        impl Drop for ResetFlag<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ResetFlag(&self.http_batch_inflight);

        self.store.load()?;
        let list = proxy.get_captures();
        let mut ids = Vec::new();
        let mut no_rule = 0usize;
        let dissectors = self.store.list();

        for s in list {
            if s.id.is_empty() || s.protocol == "SSE" {
                continue;
            }
            if !matches!(s.dissect_status.as_str(), "" | "skip" | "error") {
                continue;
            }
            let binding = if s.protocol == "WebSocket" {
                "websocket"
            } else {
                "http-exchange"
            };
            let input = HttpMatchInput {
                protocol: &s.protocol,
                method: &s.method,
                host: &s.host,
                path: &s.path,
                url: &s.url,
                content_type: &s.content_type,
                app_name: &s.app_name,
            };
            if dissectors.iter().any(|c| c.matches_http(binding, &input)) {
                ids.push(s.id);
            } else {
                no_rule += 1;
            }
        }

        let total = ids.len();
        if total == 0 {
            let msg = if no_rule > 0 {
                format!("没有可解析会话（{no_rule} 条未匹配解析器规则）")
            } else {
                "没有待解析的历史会话".into()
            };
            self.ctx.emit(
                "http-dissect-batch-progress",
                json!({ "done": true, "message": msg }),
            );
            return Ok(json!({
                "ok": true, "total": 0, "tried": 0, "parsed": 0,
                "skipped": 0, "errors": 0, "noRule": no_rule, "message": msg
            })
            .to_string());
        }

        let mut parsed = 0usize;
        let mut skipped = 0usize;
        let mut errors = 0usize;

        for (i, id) in ids.iter().enumerate() {
            match self.dissect_http_session(proxy, id, "", true).await {
                Ok(res) => {
                    let st = res["status"].as_str().unwrap_or("skip");
                    if st == "parsed" {
                        parsed += 1;
                    } else if st == "error" {
                        errors += 1;
                    } else {
                        skipped += 1;
                    }
                    self.ctx.emit(
                        "http-dissect-batch-progress",
                        json!({
                            "current": i + 1,
                            "total": total,
                            "parsed": parsed,
                            "skipped": skipped,
                            "errors": errors,
                            "captureId": id,
                            "status": st,
                            "dissectorId": res["dissectorId"],
                            "label": res["label"],
                            "cmd": res["cmd"],
                            "summary": res["summary"],
                            "tags": res["tags"],
                            "message": format!("解析中 {}/{}（已解析 {parsed}）", i + 1, total),
                        }),
                    );
                }
                Err(_) => {
                    errors += 1;
                }
            }
        }

        let msg =
            format!("已解析 {parsed} / 尝试 {total}（解析器未认领 {skipped}，失败 {errors}）");
        self.ctx.emit(
            "http-dissect-batch-progress",
            json!({
                "current": total, "total": total, "parsed": parsed,
                "skipped": skipped, "errors": errors, "done": true, "message": msg
            }),
        );
        Ok(json!({
            "ok": true, "total": total, "tried": total, "parsed": parsed,
            "skipped": skipped, "errors": errors, "noRule": no_rule, "message": msg
        })
        .to_string())
    }

    async fn post_json<T: serde::Serialize>(
        &self,
        cfg: &DissectorConfig,
        body: &T,
    ) -> Result<Value, String> {
        let http_cfg = cfg
            .http
            .as_ref()
            .ok_or_else(|| "解析器缺少 HTTP 配置".to_owned())?;
        let timeout = Duration::from_millis(cfg.timeout_ms.max(1000) as u64);
        let mut req = self
            .http_client
            .post(http_cfg.url.trim())
            .timeout(timeout)
            .json(body);
        for (k, v) in &http_cfg.headers {
            req = req.header(k, v);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("连接解析器 {} 失败: {e}", cfg.name))?;
        if !resp.status().is_success() {
            return Err(format!("解析器返回 HTTP {}", resp.status().as_u16()));
        }
        resp.json::<Value>()
            .await
            .map_err(|e| format!("解析器响应 JSON 无效: {e}"))
    }
}

#[derive(Default)]
struct HttpDissectAccum {
    frames: Vec<DissectFrameView>,
    skipped: bool,
    last_err: String,
    label: String,
    cmd: String,
    summary: String,
    tags: Vec<String>,
}

impl HttpDissectAccum {
    fn collect(&mut self, results: Vec<ResultMsg>) {
        for r in results {
            match r.status.as_str() {
                "skip" => self.skipped = true,
                "error" => {
                    if !r.error.is_empty() {
                        self.last_err = r.error.clone();
                    }
                }
                "frame" => {
                    if !r.label.is_empty() {
                        self.label = r.label.clone();
                    }
                    if !r.cmd.is_empty() {
                        self.cmd = r.cmd.clone();
                    }
                    if !r.summary.is_empty() {
                        self.summary = r.summary.clone();
                    }
                    for t in &r.tags {
                        if !self.tags.contains(t) {
                            self.tags.push(t.clone());
                        }
                    }
                    self.frames.push(DissectFrameView {
                        direction: r.direction,
                        cgi: r.cgi,
                        cmd: r.cmd,
                        label: r.label,
                        title: r.title,
                        summary: r.summary,
                        head: r
                            .head
                            .into_iter()
                            .map(|h| HeadKV {
                                name: h.name,
                                value: h.value,
                            })
                            .collect(),
                        body: r.body,
                        plain_text: r.plain_text,
                        plain_hex: r.plain_hex,
                        wire_hex: r.wire_hex,
                        decrypt_status: r.decrypt_status,
                        parse_status: r.parse_status,
                        encrypt_type: r.encrypt_type,
                        body_decrypt_status: r.body_decrypt_status,
                    });
                }
                _ => {}
            }
        }
    }
}

fn extract_results(val: Value) -> Vec<ResultMsg> {
    let msg_type = val.get("type").and_then(Value::as_str).unwrap_or("");
    if msg_type == "resultBatch" {
        val.get("results")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| serde_json::from_value::<ResultMsg>(item.clone()).ok())
                    .collect()
            })
            .unwrap_or_default()
    } else if msg_type == "result" {
        serde_json::from_value::<ResultMsg>(val)
            .ok()
            .into_iter()
            .collect()
    } else {
        Vec::new()
    }
}

fn result_to_event(
    session_id: &str,
    conn_key: &str,
    dissector_id: &str,
    r: ResultMsg,
    frame_index: i32,
) -> SessionEvent {
    SessionEvent {
        session_id: session_id.to_owned(),
        conn_key: conn_key.to_owned(),
        dissector_id: dissector_id.to_owned(),
        status: r.status,
        have: r.have,
        want: r.want,
        title: r.title,
        summary: r.summary,
        plain_hex: r.plain_hex,
        plain_text: r.plain_text,
        wire_hex: r.wire_hex,
        tree: r.tree,
        head: r.head,
        body: r.body,
        proto_stack: r.proto_stack,
        expert: r.expert,
        error: r.error,
        frame_index,
        direction: r.direction,
        parse_status: r.parse_status,
        decrypt_status: r.decrypt_status,
        encrypt_type: r.encrypt_type,
        body_decrypt_status: r.body_decrypt_status,
        cgi: r.cgi,
        label: r.label,
        cmd: r.cmd,
        tags: r.tags,
        pack_seq: r.pack_seq,
        hidden: r.hidden,
        ..Default::default()
    }
}
