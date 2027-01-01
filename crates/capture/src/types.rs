use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// Default local MITM proxy port.
pub const DEFAULT_PROXY_PORT: u16 = 8888;
/// Default local CONNECT shim port for transparent capture.
pub const DEFAULT_SHIM_PORT: u16 = 8889;
/// Maximum sessions allowed in history store.
pub const MAX_CAPTURE_SESSIONS: usize = 50_000;
/// Maximum configurable auto-prune history limit.
pub const MAX_HISTORY_LIMIT: usize = MAX_CAPTURE_SESSIONS - 1;
/// Maximum total stored bytes across HTTP capture sessions (512 MiB).
pub const MAX_CAPTURE_STORE_BYTES: i64 = 512 << 20;
/// Inline raw/hex threshold in detail response (64 KiB).
pub const DETAIL_INLINE_BODY_LIMIT: usize = 64 << 10;
/// Inline text preview limit in detail response (512 KiB).
pub const BODY_PREVIEW_LIMIT: usize = 512 << 10;
/// Threshold above which a body spills directly to a disk file (5 MiB).
pub const STREAM_THRESHOLD_BYTES: usize = 5 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsFrame {
    pub index: usize,
    #[serde(rename = "type")]
    pub frame_type: i32, // 1 = text, 2 = binary
    pub from_client: bool,
    pub timestamp: DateTime<Utc>,
    pub size: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub binary: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content_hex: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    #[serde(skip)]
    pub content_raw: Vec<u8>,
}

/// Payload counters retained even when the non-blocking writer is saturated.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WsDropped {
    pub count: usize,
    pub request_bytes: usize,
    pub response_bytes: usize,
    pub truncated: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WsPage {
    pub frames: Vec<WsFrame>,
    pub first_index: Option<usize>,
    pub last_index: Option<usize>,
    pub has_more: bool,
    pub reset: bool,
    pub summary: CaptureSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HeadKV {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DissectFrameView {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub direction: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub cgi: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cmd: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub head: Vec<HeadKV>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plain_text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plain_hex: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wire_hex: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub decrypt_status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parse_status: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub encrypt_type: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_decrypt_status: String,
}

#[derive(Debug, Clone, Default)]
pub struct DissectPatch {
    pub status: String,
    pub dissector_id: String,
    pub label: String,
    pub cmd: String,
    pub tags: Option<Vec<String>>,
    pub summary: String,
    pub frames: Option<Vec<DissectFrameView>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpstreamVersion {
    #[serde(rename = "HTTP/1.0")]
    Http10,
    #[serde(rename = "HTTP/1.1")]
    Http11,
    #[serde(rename = "HTTP/2")]
    Http2,
}

/// Proxy observations in milliseconds. Top-level HAR phases are disjoint.
/// TCP, upstream proxy negotiation and TLS are parts of connect, not extra
/// elapsed time. Absent observations differ from a measured zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureTimings {
    pub blocked: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_version: Option<UpstreamVersion>,
    /// Offset from request start to the first non-empty upstream body frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_body: Option<i64>,
    pub send: i64,
    pub wait: i64,
    pub receive: i64,
}

pub(crate) const SSE_TIMELINE_LIMIT: usize = 2048;

/// All offsets are measured at the proxy, in milliseconds since request start.
/// Numeric metadata only, even when the body is retained in memory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SseStats {
    pub headers_ms: u64,
    pub first_byte_ms: Option<u64>,
    pub last_activity_ms: Option<u64>,
    pub encoded: bool,
    pub event_count: u64,
    pub heartbeat_count: u64,
    pub last_heartbeat_ms: Option<u64>,
    pub first_event_ms: Option<u64>,
    pub first_data_ms: Option<u64>,
    pub last_event_ms: Option<u64>,
    pub max_gap_ms: Option<u64>,
    /// One-based index of the event ending the longest interval.
    pub max_gap_event: Option<u64>,
    pub max_gap_at_ms: Option<u64>,
    /// Only the most recent completed events. Counts and extrema cover the full stream.
    #[serde(deserialize_with = "read_sse_timeline")]
    pub timeline: VecDeque<u64>,
}

// Apply the live ring limit as each timestamp is decoded. A large imported
// history must not temporarily allocate all older offsets for every session.
fn read_sse_timeline<'de, D: serde::Deserializer<'de>>(de: D) -> Result<VecDeque<u64>, D::Error> {
    struct Timeline;
    impl<'de> serde::de::Visitor<'de> for Timeline {
        type Value = VecDeque<u64>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an array of SSE reception offsets")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut times = VecDeque::new();
            while let Some(ms) = seq.next_element()? {
                if times.len() == SSE_TIMELINE_LIMIT {
                    times.pop_front();
                }
                times.push_back(ms);
            }
            Ok(times)
        }
    }
    de.deserialize_seq(Timeline)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureRequest {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    pub id: String,
    pub seq: i64,
    pub method: String,
    pub url: String,
    pub host: String,
    pub path: String,
    pub scheme: String,
    pub protocol: String,
    pub http_version: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub response_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub request_body: String,
    #[serde(default)]
    pub response_body: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub request_body_hex: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub response_body_hex: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub request_body_binary: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub response_body_binary: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub request_body_lazy: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub response_body_lazy: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub request_body_truncated: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub response_body_truncated: bool,
    // Content-Encoding describes the wire representation, even when we store
    // decoded bytes. Never infer a second encoding from a decoded payload.
    #[serde(default, skip_serializing_if = "is_false")]
    pub request_body_decoded: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub response_body_decoded: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub request_body_decode_failed: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub response_body_decode_failed: bool,
    #[serde(default)]
    pub request_raw: String,
    #[serde(default)]
    pub response_raw: String,
    pub status_code: i32,
    #[serde(default)]
    pub status_class: String,
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub content_category: String,
    pub timestamp: DateTime<Utc>,
    pub duration: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<CaptureTimings>,
    #[serde(default)]
    pub tunneled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default, rename = "serverIP")]
    pub server_ip: String,
    #[serde(default)]
    pub client_addr: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_trace: Option<crate::rules::trace::RuleTrace>,
    pub request_size: usize,
    pub response_size: usize,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sse_stats: Option<Box<SseStats>>,
    pub total_size: usize,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub ws_messages: VecDeque<WsFrame>,
    #[serde(skip)]
    pub ws_retained_bytes: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub ws_truncated_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub ws_dropped_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub ws_message_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub ws_revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissect_status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissector_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissect_label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissect_cmd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dissect_tags: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissect_summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dissect_frames: Vec<DissectFrameView>,

    // Internal fields not sent over IPC JSON
    #[serde(skip)]
    pub req_body_raw: Vec<u8>,
    #[serde(skip)]
    pub resp_body_raw: Vec<u8>,
    #[serde(skip)]
    pub req_body_file: Option<String>,
    #[serde(skip)]
    pub resp_body_file: Option<String>,
    /// Bytes actually retained in the two body files, independent of wire sizes.
    #[serde(skip)]
    pub body_file_bytes: usize,
    /// Enabling persistence later must not save earlier captures.
    #[serde(skip)]
    pub memory_only_bodies: bool,
    #[serde(skip)]
    pub stored_bytes: i64,
}

impl Default for CaptureRequest {
    fn default() -> Self {
        Self {
            id: String::new(),
            seq: 0,
            method: String::new(),
            url: String::new(),
            host: String::new(),
            path: String::new(),
            scheme: String::new(),
            protocol: String::new(),
            http_version: "HTTP1".into(),
            headers: BTreeMap::new(),
            response_headers: BTreeMap::new(),
            request_body: String::new(),
            response_body: String::new(),
            request_body_hex: String::new(),
            response_body_hex: String::new(),
            request_body_binary: false,
            response_body_binary: false,
            request_body_lazy: false,
            response_body_lazy: false,
            request_body_truncated: false,
            response_body_truncated: false,
            request_body_decoded: false,
            response_body_decoded: false,
            request_body_decode_failed: false,
            response_body_decode_failed: false,
            request_raw: String::new(),
            response_raw: String::new(),
            status_code: 0,
            status_class: String::new(),
            content_type: String::new(),
            content_category: String::new(),
            timestamp: Utc::now(),
            duration: 0,
            timings: None,
            tunneled: false,
            error: String::new(),
            server_ip: String::new(),
            client_addr: String::new(),
            app_name: String::new(),
            rule_trace: None,
            request_size: 0,
            response_size: 0,
            streaming: false,
            sse_stats: None,
            total_size: 0,
            revision: 0,
            ws_messages: VecDeque::new(),
            ws_retained_bytes: 0,
            ws_truncated_count: 0,
            ws_dropped_count: 0,
            ws_message_count: 0,
            ws_revision: 0,
            dissect_status: String::new(),
            dissector_id: String::new(),
            dissect_label: String::new(),
            dissect_cmd: String::new(),
            dissect_tags: Vec::new(),
            dissect_summary: String::new(),
            dissect_frames: Vec::new(),
            req_body_raw: Vec::new(),
            resp_body_raw: Vec::new(),
            req_body_file: None,
            resp_body_file: None,
            body_file_bytes: 0,
            memory_only_bodies: false,
            stored_bytes: 0,
        }
    }
}

impl CaptureRequest {
    pub fn to_summary(&self) -> CaptureSummary {
        CaptureSummary {
            revision: self.revision,
            id: self.id.clone(),
            seq: self.seq,
            method: self.method.clone(),
            url: self.url.clone(),
            host: self.host.clone(),
            path: self.path.clone(),
            scheme: self.scheme.clone(),
            protocol: self.protocol.clone(),
            http_version: self.http_version.clone(),
            status_code: self.status_code,
            status_class: self.status_class.clone(),
            content_type: self.content_type.clone(),
            content_category: self.content_category.clone(),
            timestamp: self.timestamp,
            duration: self.duration,
            tunneled: self.tunneled,
            error: self.error.clone(),
            server_ip: self.server_ip.clone(),
            client_addr: self.client_addr.clone(),
            app_name: self.app_name.clone(),
            request_size: self.request_size,
            response_size: self.response_size,
            streaming: self.streaming,
            total_size: self.total_size,
            request_body_binary: self.request_body_binary,
            response_body_binary: self.response_body_binary,
            ws_message_count: self.ws_message_count,
            ws_retained_count: self.ws_messages.len(),
            ws_truncated_count: self.ws_truncated_count,
            ws_dropped_count: self.ws_dropped_count,
            ws_revision: self.ws_revision,
            dissect_status: self.dissect_status.clone(),
            dissector_id: self.dissector_id.clone(),
            dissect_label: self.dissect_label.clone(),
            dissect_cmd: self.dissect_cmd.clone(),
            dissect_tags: self.dissect_tags.clone(),
            dissect_summary: self.dissect_summary.clone(),
        }
    }

    pub fn estimate_stored_bytes(&self) -> i64 {
        self.stored_bytes_with_ws(self.ws_bytes())
    }

    pub(crate) fn ws_bytes(&self) -> usize {
        self.ws_messages
            .iter()
            .map(WsFrame::retained_bytes)
            .fold(0usize, usize::saturating_add)
    }

    pub(crate) fn stored_bytes_with_ws(&self, ws_bytes: usize) -> i64 {
        // Charge the retained body once, even when a large transfer is truncated.
        let response = if self.resp_body_file.is_some() {
            0
        } else if self.resp_body_raw.is_empty() {
            self.response_body.len()
        } else {
            self.resp_body_raw.len()
        };
        self.stored_bytes_with_parts(response, ws_bytes)
    }

    pub(crate) fn estimate_with_response(&self, response_bytes: usize) -> i64 {
        self.stored_bytes_with_parts(response_bytes, self.ws_bytes())
    }

    pub(crate) fn sse_timeline_bytes(&self) -> i64 {
        self.sse_stats
            .as_ref()
            .map_or(0, |stats| (stats.timeline.len() * size_of::<u64>()) as i64)
    }

    fn stored_bytes_with_parts(&self, response_bytes: usize, ws_bytes: usize) -> i64 {
        let mut n = self.body_file_bytes;
        if self.req_body_file.is_none() {
            n = n.saturating_add(if self.req_body_raw.is_empty() {
                self.request_body.len()
            } else {
                self.req_body_raw.len()
            });
        }
        n = n.saturating_add(response_bytes);
        n = n.saturating_add(ws_bytes);
        i64::try_from(n)
            .unwrap_or(i64::MAX)
            .max(256)
            .saturating_add(self.sse_timeline_bytes())
    }
}

impl WsFrame {
    pub(crate) fn retained_bytes(&self) -> usize {
        if self.content_raw.is_empty() {
            self.text.len().max(self.content_hex.len() / 2)
        } else {
            self.content_raw.len()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSummary {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
    pub id: String,
    pub seq: i64,
    pub method: String,
    pub url: String,
    pub host: String,
    pub path: String,
    pub scheme: String,
    pub protocol: String,
    pub http_version: String,
    pub status_code: i32,
    pub status_class: String,
    pub content_type: String,
    pub content_category: String,
    pub timestamp: DateTime<Utc>,
    pub duration: i64,
    pub tunneled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(rename = "serverIP")]
    pub server_ip: String,
    pub client_addr: String,
    pub app_name: String,
    pub request_size: usize,
    pub response_size: usize,
    #[serde(default)]
    pub streaming: bool,
    pub total_size: usize,
    #[serde(default, skip_serializing_if = "is_false")]
    pub request_body_binary: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub response_body_binary: bool,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub ws_message_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub ws_retained_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub ws_truncated_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub ws_dropped_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub ws_revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissect_status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissector_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissect_label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissect_cmd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dissect_tags: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dissect_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturePage {
    #[serde(default)]
    pub revision: u64,
    pub items: Vec<CaptureSummary>,
    pub has_more: bool,
    pub next_before: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturePartChunk {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sse_stats: Option<Box<SseStats>>,
    pub data: String,
    pub byte_offset: i64,
    pub total: i64,
    pub eof: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureStatus {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub draining: bool,
    pub running: bool,
    pub port: u16,
    pub mitm_enabled: bool,
    pub request_count: u64,
    pub last_request: String,
    pub system_proxy_enabled: bool,
    pub system_proxy_server: String,
    #[serde(default)]
    pub system_proxy_state: String,
    #[serde(default)]
    pub system_proxy_message: String,
    pub transparent_mode: bool,
    pub win_http_sync_limited: bool,
    pub host: String,
    pub listen_addr: String,
    pub store_bytes: i64,
    pub store_limit: i64,
    pub store_full: bool,
    #[serde(default)]
    pub persist_bodies: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedirectStatus {
    pub shim_running: bool,
    pub shim_addr: String,
    pub windivert_ready: bool,
    pub proxy_running: bool,
    pub proxy_port: u16,
    #[serde(default)]
    pub helper_connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertStatus {
    pub exists: bool,
    pub installed: bool,
    pub cert_dir: String,
    pub cert_path: String,
    pub export_crt_path: String,
    pub common_name: String,
    #[serde(default)]
    pub thumbprint: String,
}

// ── NIC Packet Capture Types ────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub loopback: bool,
    #[serde(default)]
    pub r#virtual: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketData {
    pub id: String,
    pub capture_seq: u64,
    pub timestamp: DateTime<Utc>,
    #[serde(rename = "srcIP")]
    pub src_ip: String,
    #[serde(rename = "dstIP")]
    pub dst_ip: String,
    pub src_port: u16,
    pub dst_port: u16,
    pub protocol: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub direction: String,
    pub payload_size: usize,
    pub length: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_type: Option<u16>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub seq: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stream_start: bool,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub file_offset: i64,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub cap_len: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub payload_off: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub payload: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub raw_hex: String,
    #[serde(skip)]
    pub frame: Vec<u8>,
}

impl PacketData {
    pub fn meta_copy(&self) -> Self {
        let mut c = self.clone();
        c.frame.clear();
        c.payload.clear();
        c.raw_hex.clear();
        c
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NicConnSummary {
    pub key: String,
    #[serde(rename = "srcIP")]
    pub src_ip: String,
    pub src_port: u16,
    #[serde(rename = "dstIP")]
    pub dst_ip: String,
    pub dst_port: u16,
    pub protocol: String,
    pub kind: String,
    pub packet_count: usize,
    pub total_bytes: i64,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "String::is_empty", rename = "lastHTTP")]
    pub last_http: String,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub pid: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketPage {
    pub packets: Vec<PacketData>,
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketStatus {
    pub running: bool,
    pub count: usize,
    pub dropped_queue: u64,
    pub session_bytes: i64,
    pub session_frames: i64,
    pub session_max: i64,
    pub write_stopped: bool,
    pub last_error: String,
    pub warn: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerField {
    pub label: String,
    pub value: String,
    pub offset: usize,
    pub length: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerInfo {
    pub proto: String,
    pub summary: String,
    pub offset: usize,
    pub length: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<LayerField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketTree {
    pub layers: Vec<LayerInfo>,
    pub raw_hex: String,
    pub length: usize,
}

// ── Shared helpers ──────────────────────────────────────────────────────────

pub fn status_class(code: i32) -> String {
    match code {
        100..=199 => "1xx".into(),
        200..=299 => "2xx".into(),
        300..=399 => "3xx".into(),
        400..=499 => "4xx".into(),
        500..=599 => "5xx".into(),
        _ => String::new(),
    }
}

pub fn content_category(ct: &str) -> String {
    let lower = ct.to_ascii_lowercase();
    let media = lower.split(';').next().unwrap_or("").trim();
    if media.contains("json") {
        "json".into()
    } else if media.contains("xml") {
        "xml".into()
    } else if media.contains("html") {
        "html".into()
    } else if media.contains("javascript") || media.contains("ecmascript") {
        "js".into()
    } else if media.contains("css") {
        "css".into()
    } else if media.starts_with("image/") {
        "image".into()
    } else if media.starts_with("font/") || media.contains("woff") {
        "font".into()
    } else if media.starts_with("video/") || media.starts_with("audio/") {
        "media".into()
    } else if media.contains("protobuf") || media.contains("grpc") || media.contains("octet-stream")
    {
        "binary".into()
    } else if media.starts_with("text/") || media.contains("form-urlencoded") {
        "text".into()
    } else {
        "other".into()
    }
}

pub fn is_binary_body(data: &[u8]) -> bool {
    if data.is_empty() {
        return false;
    }
    let sample = &data[..data.len().min(4096)];
    if sample.contains(&0) {
        return true;
    }
    if std::str::from_utf8(sample).is_ok() {
        let ctrl = sample
            .iter()
            .filter(|&&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'))
            .count();
        return ctrl * 10 > sample.len();
    }
    // Check if trimming at most 3 trailing bytes fixes UTF-8 (split multibyte char at sample boundary)
    for trim in 1..=3 {
        if sample.len() > trim && std::str::from_utf8(&sample[..sample.len() - trim]).is_ok() {
            return false;
        }
    }
    true
}

pub fn latin1_preview(data: &[u8]) -> String {
    data.iter().map(|&b| b as char).collect()
}

pub fn encode_body_preview(raw: &[u8]) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let slice = &raw[..raw.len().min(BODY_PREVIEW_LIMIT)];
    if is_binary_body(slice) {
        latin1_preview(slice)
    } else {
        String::from_utf8_lossy(slice).into_owned()
    }
}

pub fn format_http_request_raw(
    method: &str,
    version: &str,
    path: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
) -> String {
    let mut out = format!("{method} {path} {version}\r\n");
    for (k, v) in headers {
        out.push_str(k);
        out.push_str(": ");
        out.push_str(v);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    if !body.is_empty() {
        out.push_str(&encode_body_preview(body));
    }
    out
}

pub fn format_http_response_raw(
    version: &str,
    status: i32,
    headers: &BTreeMap<String, String>,
    body: &[u8],
) -> String {
    let reason = http::StatusCode::from_u16(status as u16)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("");
    let mut out = if reason.is_empty() {
        format!("{version} {status}\r\n")
    } else {
        format!("{version} {status} {reason}\r\n")
    };
    for (k, v) in headers {
        out.push_str(k);
        out.push_str(": ");
        out.push_str(v);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    if !body.is_empty() {
        out.push_str(&encode_body_preview(body));
    }
    out
}

pub fn is_sensitive_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cookie"
            | "set-cookie"
            | "authorization"
            | "proxy-authorization"
            | "x-api-key"
            | "x-auth-token"
            | "x-access-token"
            | "x-csrf-token"
    )
}

pub fn connection_key(
    src_ip: &str,
    dst_ip: &str,
    src_port: u16,
    dst_port: u16,
    proto: &str,
) -> String {
    let fmt_ep = |ip: &str, port: u16| -> String {
        if ip.contains(':') {
            format!("[{ip}]:{port}")
        } else {
            format!("{ip}:{port}")
        }
    };
    let a = fmt_ep(src_ip, src_port);
    let b = fmt_ep(dst_ip, dst_port);
    if a <= b {
        format!("{a}-{b}-{proto}")
    } else {
        format!("{b}-{a}-{proto}")
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}
fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}
fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}
fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}
fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
