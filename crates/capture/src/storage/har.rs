use super::export::{Body, ExportRows, write_json};
use crate::storage::CaptureStore;
use crate::types::{CaptureRequest, MAX_CAPTURE_SESSIONS, is_binary_body};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use serde::{
    Deserialize, Serialize, Serializer,
    ser::{Error, SerializeSeq},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Deserialize)]
struct SessionKey {
    id: String,
    seq: i64,
    timestamp: DateTime<Utc>,
}

/// A scoped export always requires explicit identities and always redacts.
pub struct HarSelection(Vec<SessionKey>);

const STALE_SELECTION: &str = "所选会话已过期或被替换，请重新选择";

impl HarSelection {
    pub fn parse(value: Option<&Value>) -> Result<Self, &'static str> {
        let invalid = "请选择有效且不重复的会话";
        let items = value.and_then(Value::as_array).ok_or(invalid)?;
        if items.is_empty() || items.len() > MAX_CAPTURE_SESSIONS {
            return Err(invalid);
        }
        let mut keys = items
            .iter()
            .map(SessionKey::deserialize)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| invalid)?;
        let mut seen = HashSet::with_capacity(keys.len());
        for key in &keys {
            if key.seq <= 0 || key.id.trim().is_empty() || !seen.insert(&key.id) {
                return Err(invalid);
            }
        }
        keys.sort_unstable_by_key(|key| key.seq);
        Ok(Self(keys))
    }

    pub fn write(self, store: &CaptureStore, path: &Path) -> Result<usize, String> {
        // ExportRows preserves the supplied order but skips missing IDs for
        // legacy JSON snapshots. A partial selection is never valid for HAR.
        let ids = self.0.iter().map(|key| key.id.clone()).collect::<Vec<_>>();
        let rows = ExportRows::new(store, Some(&ids));
        if rows.keys.len() != ids.len() {
            return Err(STALE_SELECTION.into());
        }
        write_archive(
            path,
            HarEntries {
                rows,
                redacted: true,
                selection: Some(self),
            },
        )
    }
}

pub fn write_har_to_file(
    store: &CaptureStore,
    path: &Path,
    redacted: bool,
) -> Result<usize, String> {
    let mut rows = ExportRows::new(store, None);
    rows.keys.sort_by_key(|(_, seq)| *seq);
    write_archive(
        path,
        HarEntries {
            rows,
            redacted,
            selection: None,
        },
    )
}

fn write_archive(path: &Path, entries: HarEntries<'_>) -> Result<usize, String> {
    #[derive(Serialize)]
    struct Archive<'a> {
        log: Log<'a>,
    }
    #[derive(Serialize)]
    struct Log<'a> {
        version: &'static str,
        creator: Value,
        entries: HarEntries<'a>,
    }
    let count = entries.rows.keys.len();
    let log = Log {
        version: "1.2",
        creator: json!({"name": "Mercury Rust", "version": env!("CARGO_PKG_VERSION")}),
        entries,
    };
    write_json(path, &Archive { log })?;
    Ok(count)
}

struct HarEntries<'a> {
    rows: ExportRows<'a>,
    redacted: bool,
    selection: Option<HarSelection>,
}

impl Serialize for HarEntries<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut hosts = HashMap::new();
        let mut seq = serializer.serialize_seq(Some(self.rows.keys.len()))?;
        for (index, key) in self.rows.keys.iter().enumerate() {
            // HAR does not contain WS frames. Project just the HTTP fields,
            // including for a connection holding a large message history.
            let (mut entry, bodies, decoded_file) = self
                .rows
                .read(key, |req| {
                    if let Some(selection) = &self.selection {
                        let expected = &selection.0[index];
                        if req.seq != expected.seq || req.timestamp != expected.timestamp {
                            return None;
                        }
                    }
                    let mut entry = har_metadata(req, self.redacted, &mut hosts);
                    let mut decoded_file = None;
                    if req.response_body_decoded && !req.response_body_truncated && !req.streaming {
                        if let Some(file) = &req.resp_body_file {
                            decoded_file = Some(self.rows.store.body_dir().join(file));
                        } else {
                            let len = if req.resp_body_raw.is_empty() {
                                req.response_body.len()
                            } else {
                                req.resp_body_raw.len()
                            };
                            entry["response"]["content"]["size"] = json!(len);
                        }
                    }
                    let bodies = (!self.redacted).then(|| {
                        let mime = req
                            .headers
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                            .map(|(_, v)| v.to_owned())
                            .unwrap_or_else(|| "application/octet-stream".to_owned());
                        (
                            mime,
                            har_body(self.rows.store, req, false),
                            har_body(self.rows.store, req, true),
                        )
                    });
                    Some((entry, bodies, decoded_file))
                })
                .map_err(S::Error::custom)?
                .ok_or_else(|| S::Error::custom(STALE_SELECTION))?;
            if let Some(file) = decoded_file
                && let Ok(metadata) = std::fs::metadata(file)
            {
                entry["response"]["content"]["size"] = json!(metadata.len());
            }
            if let Some((mime, request, response)) = bodies {
                let bytes = request
                    .map_err(S::Error::custom)?
                    .into_bytes()
                    .map_err(S::Error::custom)?;
                if !bytes.is_empty() {
                    let post = &mut entry["request"]["postData"];
                    *post = json!({"mimeType":mime});
                    let binary = is_binary_body(&bytes);
                    post["text"] = Value::String(har_text(bytes, binary));
                }
                let bytes = response
                    .map_err(S::Error::custom)?
                    .into_bytes()
                    .map_err(S::Error::custom)?;
                if !bytes.is_empty() {
                    let content = &mut entry["response"]["content"];
                    let binary = is_binary_body(&bytes);
                    if binary {
                        content["encoding"] = json!("base64");
                    }
                    content["text"] = Value::String(har_text(bytes, binary));
                }
            }
            seq.serialize_element(&entry)?;
        }
        self.rows.check_reset().map_err(S::Error::custom)?;
        seq.end()
    }
}

fn har_body(store: &CaptureStore, req: &CaptureRequest, response: bool) -> Result<Body, String> {
    let name = if response {
        &req.resp_body_file
    } else {
        &req.req_body_file
    };
    match name {
        Some(file) => Ok(Body::File(store.body_dir().join(file))),
        // Keep the existing inline hex and text fallback for old records.
        None => store.read_full_body(req, response).map(Body::Inline),
    }
}

fn har_text(bytes: Vec<u8>, binary: bool) -> String {
    if binary {
        B64.encode(bytes)
    } else {
        String::from_utf8(bytes)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
    }
}

fn har_timings(req: &CaptureRequest) -> Value {
    if let Some(t) = req.timings
        && !req.streaming
    {
        let phases = [
            t.blocked,
            t.dns.unwrap_or(0),
            t.connect.unwrap_or(0),
            t.send,
            t.wait,
            t.receive,
        ];
        if phases.iter().all(|&n| n >= 0)
            && phases.into_iter().try_fold(0i64, i64::checked_add) == Some(req.duration)
        {
            // Export only standard HAR fields. SSL is nested in connect,
            // while firstBody is a timestamp and must not enter the sum.
            let mut fields =
                json!({"blocked": t.blocked, "send": t.send, "wait": t.wait, "receive": t.receive});
            if let Some(dns) = t.dns {
                fields["dns"] = dns.into();
            }
            if let Some(connect) = t.connect {
                fields["connect"] = connect.into();
                if let Some(ssl) = t.ssl.filter(|n| (0..=connect).contains(n)) {
                    fields["ssl"] = ssl.into();
                }
            }
            return fields;
        }
    }
    // HAR readers expect all three mandatory fields. Keep the elapsed time
    // separately for tunnels, local responses, live streams and older snapshots.
    json!({
        "send": 0, "wait": 0, "receive": 0,
        "_mercuryUnattributed": req.duration.max(0),
        "comment": "Only total duration was observed. Phase values are placeholders."
    })
}

fn har_metadata(
    req: &CaptureRequest,
    redacted: bool,
    host_map: &mut HashMap<String, String>,
) -> Value {
    let http_ver = if req.http_version.eq_ignore_ascii_case("HTTP2") {
        "HTTP/2.0"
    } else {
        "HTTP/1.1"
    };
    let mut content = json!({
        "size": req.response_size,
        "mimeType": if redacted { "application/octet-stream" } else { &req.content_type },
    });
    if req.response_body_truncated || req.streaming {
        content["_truncated"] = json!(true);
    }

    if redacted {
        let host_key = req.host.to_ascii_lowercase();
        let next_idx = host_map.len() + 1;
        let anon_host = host_map
            .entry(host_key)
            .or_insert_with(|| format!("host-{next_idx}.example.invalid"))
            .clone();
        // Even method, scheme and Content-Type can carry arbitrary imported
        // text or header parameters. Only copy known protocol tokens.
        let scheme = match req.scheme.as_str() {
            scheme @ ("http" | "https" | "ws" | "wss") => scheme,
            _ => "https",
        };
        let method = match req.method.as_str() {
            method @ ("GET" | "HEAD" | "OPTIONS" | "POST" | "PUT" | "PATCH" | "DELETE"
            | "TRACE" | "CONNECT") => method,
            _ => "OTHER",
        };
        return json!({
            "startedDateTime": req.timestamp.to_rfc3339(),
            "time": req.duration.max(0),
            "request": {
                "method": method,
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
                "content": content,
                "redirectURL": "",
                "headersSize": -1,
                "bodySize": req.response_size,
            },
            "cache": {},
            "timings": har_timings(req),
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
    if req.request_body_truncated {
        request_obj["_truncated"] = json!(true);
    }
    if req.request_body_decode_failed {
        request_obj["_decodeFailed"] = json!(true);
    }
    if req.response_body_decode_failed {
        content["_decodeFailed"] = json!(true);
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
        "timings": har_timings(req),
    })
}

fn status_text(code: i32) -> &'static str {
    http::StatusCode::from_u16(code as u16)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CaptureTimings;

    #[test]
    fn redacted_metadata_never_copies_untrusted_text() {
        let req = CaptureRequest {
            method: "private-method".into(),
            scheme: "private-scheme".into(),
            content_type: "multipart/form-data; boundary=private-marker".into(),
            host: "private-site.invalid".into(),
            url: "https://private-user@private-site.invalid/private-path?q=private-query".into(),
            headers: [("Cookie".into(), "private-cookie".into())].into(),
            response_headers: [("Set-Cookie".into(), "private-session".into())].into(),
            error: "private-error".into(),
            ..Default::default()
        };
        let mut hosts = HashMap::new();
        let raw = har_metadata(&req, false, &mut hosts);
        assert_eq!(raw["request"]["method"], req.method);
        assert_eq!(raw["response"]["content"]["mimeType"], req.content_type);
        let redacted = har_metadata(&req, true, &mut hosts);
        assert!(!redacted.to_string().contains("private-"));
        assert_eq!(redacted["request"]["method"], "OTHER");
        assert_eq!(
            redacted["request"]["url"],
            "https://host-1.example.invalid/"
        );
    }

    #[test]
    fn dns_is_separate_and_only_standard_nested_ssl_is_exported() {
        let mut req = CaptureRequest {
            duration: 51,
            timings: Some(CaptureTimings {
                blocked: 2,
                dns: Some(1),
                connect: Some(9),
                tcp: Some(1),
                proxy: Some(3),
                ssl: Some(4),
                reused: Some(false),
                first_body: Some(42),
                send: 4,
                wait: 20,
                receive: 15,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            har_timings(&req),
            json!({"blocked":2, "dns":1, "connect":9, "ssl":4, "send":4, "wait":20, "receive":15})
        );
        req.timings.as_mut().unwrap().ssl = Some(10);
        assert!(har_timings(&req).get("ssl").is_none());
        req.timings.as_mut().unwrap().dns = Some(-1);
        assert_eq!(har_timings(&req)["_mercuryUnattributed"], 51);
    }

    #[test]
    fn missing_invalid_and_live_timings_never_turn_total_duration_into_wait() {
        let mut req = CaptureRequest {
            duration: 429,
            ..Default::default()
        };
        let unknown = har_timings(&req);
        assert_eq!(unknown["_mercuryUnattributed"], 429);
        assert_eq!(unknown["wait"], 0);
        let mut t = CaptureTimings {
            send: 8,
            wait: 100,
            receive: 321,
            ..Default::default()
        };
        req.timings = Some(t);
        assert_eq!(har_timings(&req)["wait"], 100);
        req.streaming = true;
        assert_eq!(har_timings(&req), unknown);
        req.streaming = false;
        for invalid in [-1, 0, i64::MAX] {
            t.receive = invalid;
            req.timings = Some(t);
            assert_eq!(har_timings(&req), unknown);
        }
    }
}
