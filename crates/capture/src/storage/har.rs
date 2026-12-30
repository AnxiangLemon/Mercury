use crate::storage::CaptureStore;
use crate::types::{CaptureRequest, is_binary_body};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use mercury_core::atomic_write;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;

pub fn write_har_to_file(
    store: &CaptureStore,
    path: &Path,
    redacted: bool,
) -> Result<usize, String> {
    let summaries = store.list_summaries();
    let mut host_map: HashMap<String, String> = HashMap::new();
    let mut entries = Vec::with_capacity(summaries.len());

    for summary in &summaries {
        let Some(req) = store.get_raw_session(&summary.id) else {
            continue;
        };
        entries.push(build_har_entry(store, &req, redacted, &mut host_map));
    }

    let doc = json!({
        "log": {
            "version": "1.2",
            "creator": {
                "name": "Mercury Rust",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "entries": entries,
        }
    });
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| format!("序列化 HAR 失败：{e}"))?;
    atomic_write(path, &bytes)?;
    Ok(summaries.len())
}

fn build_har_entry(
    store: &CaptureStore,
    req: &CaptureRequest,
    redacted: bool,
    host_map: &mut HashMap<String, String>,
) -> Value {
    let http_ver = if req.http_version.eq_ignore_ascii_case("HTTP2") {
        "HTTP/2.0"
    } else {
        "HTTP/1.1"
    };

    if redacted {
        let host_key = req.host.to_ascii_lowercase();
        let next_idx = host_map.len() + 1;
        let anon_host = host_map
            .entry(host_key)
            .or_insert_with(|| format!("host-{next_idx}.example.invalid"))
            .clone();
        let scheme = if req.scheme.is_empty() {
            "https"
        } else {
            &req.scheme
        };
        return json!({
            "startedDateTime": req.timestamp.to_rfc3339(),
            "time": req.duration.max(0),
            "request": {
                "method": req.method,
                "url": format!("{scheme}://{anon_host}/"),
                "httpVersion": http_ver,
                "cookies": [],
                "headers": [],
                "queryString": [],
                "headersSize": -1,
                "bodySize": req.request_size,
            },
            "response": {
                "status": req.status_code,
                "statusText": status_text(req.status_code),
                "httpVersion": http_ver,
                "cookies": [],
                "headers": [],
                "content": {
                    "size": req.response_size,
                    "mimeType": req.content_type,
                },
                "redirectURL": "",
                "headersSize": -1,
                "bodySize": req.response_size,
            },
            "cache": {},
            "timings": {
                "send": 0,
                "wait": req.duration.max(0),
                "receive": 0,
            }
        });
    }

    let req_headers: Vec<Value> = req
        .headers
        .iter()
        .map(|(k, v)| json!({ "name": k, "value": v }))
        .collect();
    let resp_headers: Vec<Value> = req
        .response_headers
        .iter()
        .map(|(k, v)| json!({ "name": k, "value": v }))
        .collect();

    let req_body = store.read_full_body(req, false).unwrap_or_default();
    let resp_body = store.read_full_body(req, true).unwrap_or_default();

    let mut request_obj = json!({
        "method": req.method,
        "url": req.url,
        "httpVersion": http_ver,
        "cookies": [],
        "headers": req_headers,
        "queryString": [],
        "headersSize": -1,
        "bodySize": req.request_size,
    });
    if !req_body.is_empty() {
        let ct = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.as_str())
            .unwrap_or("application/octet-stream");
        let text = if is_binary_body(&req_body) {
            B64.encode(&req_body)
        } else {
            String::from_utf8_lossy(&req_body).into_owned()
        };
        request_obj["postData"] = json!({
            "mimeType": ct,
            "text": text,
        });
    }

    let mut content = json!({
        "size": req.response_size,
        "mimeType": req.content_type,
    });
    if !resp_body.is_empty() {
        if is_binary_body(&resp_body) {
            content["text"] = json!(B64.encode(&resp_body));
            content["encoding"] = json!("base64");
        } else {
            content["text"] = json!(String::from_utf8_lossy(&resp_body));
        }
    }

    json!({
        "startedDateTime": req.timestamp.to_rfc3339(),
        "time": req.duration.max(0),
        "request": request_obj,
        "response": {
            "status": req.status_code,
            "statusText": status_text(req.status_code),
            "httpVersion": http_ver,
            "cookies": [],
            "headers": resp_headers,
            "content": content,
            "redirectURL": "",
            "headersSize": -1,
            "bodySize": req.response_size,
        },
        "cache": {},
        "timings": {
            "send": 0,
            "wait": req.duration.max(0),
            "receive": 0,
        }
    })
}

fn status_text(code: i32) -> &'static str {
    http::StatusCode::from_u16(code as u16)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("")
}
