use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PROTOCOL_VERSION: i32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PingMsg {
    pub v: i32,
    #[serde(rename = "type")]
    pub msg_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PongMsg {
    pub v: i32,
    #[serde(rename = "type")]
    pub msg_type: String,
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct HttpMeta {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub capture_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub scheme: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub status_code: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub content_type: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub request_headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub response_headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ConnMeta {
    pub conn_key: String,
    pub protocol: String,
    #[serde(rename = "srcIP")]
    pub src_ip: String,
    pub src_port: u16,
    #[serde(rename = "dstIP")]
    pub dst_ip: String,
    pub dst_port: u16,
    pub process: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http: Option<HttpMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamChunk {
    pub hex: String,
    pub byte_offset: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub direction: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(skip_serializing_if = "is_false")]
    pub start: bool,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub gap: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenMsg {
    pub v: i32,
    #[serde(rename = "type")]
    pub msg_type: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub binding: String,
    pub meta: ConnMeta,
    pub stream: StreamChunk,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<StreamChunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppendMsg {
    pub v: i32,
    #[serde(rename = "type")]
    pub msg_type: String,
    pub session_id: String,
    pub stream: StreamChunk,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseMsg {
    pub v: i32,
    #[serde(rename = "type")]
    pub msg_type: String,
    pub session_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FieldMeta {
    pub offset: i32,
    pub length: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub encoding: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub severity: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub base: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TreeNode {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<TreeNode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<FieldMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct HeadField {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Expert {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub severity: String,
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ResultMsg {
    pub v: i32,
    #[serde(rename = "type")]
    pub msg_type: String,
    pub session_id: String,
    pub status: String,
    pub have: i64,
    pub want: i64,
    pub consumed: i64,
    pub title: String,
    pub summary: String,
    pub plain_hex: String,
    pub plain_text: String,
    pub wire_hex: String,
    pub tree: Vec<TreeNode>,
    pub head: Vec<HeadField>,
    pub body: String,
    pub proto_stack: Vec<String>,
    pub expert: Vec<Expert>,
    pub error: String,
    pub direction: String,
    pub parse_status: String,
    pub decrypt_status: String,
    pub encrypt_type: i32,
    pub body_decrypt_status: String,
    pub cgi: i32,
    pub label: String,
    pub cmd: String,
    pub tags: Vec<String>,
    pub pack_seq: i32,
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionEvent {
    pub session_id: String,
    pub conn_key: String,
    pub dissector_id: String,
    pub status: String,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub have: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub want: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub plain_hex: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub plain_text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub wire_hex: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tree: Vec<TreeNode>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub head: Vec<HeadField>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proto_stack: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub expert: Vec<Expert>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub frame_index: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub direction: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub timestamp: String,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub capture_index: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub frame_id: String,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub wire_start: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub wire_end: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start_capture_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub end_capture_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub capture_ids: Vec<String>,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub capture_seq: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub parse_status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub decrypt_status: String,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub encrypt_type: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body_decrypt_status: String,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub cgi: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cmd: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub pack_seq: i32,
    #[serde(skip_serializing_if = "is_false")]
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PbDecodeRequest {
    pub v: i32,
    pub hex: String,
    pub cgi: i32,
    pub direction: String,
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}
fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}
fn is_false(v: &bool) -> bool {
    !*v
}
