//! Offline import. Parse only timing and display metadata, never message contents.
use crate::Reply;
use serde::{
    Deserialize, Deserializer,
    de::{SeqAccess, Visitor},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt, marker::PhantomData, path::Path};
use url::Url;

const MAX_ROWS: usize = 50_000;
struct Rows<T>(Vec<T>);

// Reject an oversized array during parsing instead of first materializing an unbounded Vec.
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Rows<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Entries<T> {
            type Value = Rows<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of traffic records")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = sequence.next_element()? {
                    if items.len() == MAX_ROWS {
                        return Err(serde::de::Error::custom("超过 50,000 条记录"));
                    }
                    items.push(item);
                }
                Ok(Rows(items))
            }
        }
        deserializer.deserialize_seq(Entries(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Archive {
    log: Option<Log>,
    sessions: Option<Rows<Session>>,
    export_schema: Option<String>,
    version: Option<u32>,
}

#[derive(Deserialize)]
struct Log {
    entries: Rows<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    started_date_time: Option<String>,
    time: Option<f64>,
    request: Request,
    response: Response,
    timings: Option<BTreeMap<String, Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    url: String,
    method: String,
    http_version: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    status: u16,
    http_version: Option<String>,
    content: Option<Content>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Content {
    size: Option<i64>,
    mime_type: Option<String>,
}

// The original JSON export has many other fields. Serde skips those fields entirely.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    url: String,
    method: String,
    http_version: Option<String>,
    #[serde(default)]
    status_code: u16,
    timestamp: Option<String>,
    duration: Option<f64>,
    timings: Option<BTreeMap<String, Value>>,
    content_type: Option<String>,
    response_size: Option<i64>,
}

impl From<Session> for Entry {
    fn from(s: Session) -> Self {
        Self {
            started_date_time: s.timestamp,
            time: s.duration,
            request: Request {
                url: s.url,
                method: s.method,
                http_version: s.http_version,
            },
            response: Response {
                status: s.status_code,
                http_version: None,
                content: Some(Content {
                    size: s.response_size,
                    mime_type: s.content_type,
                }),
            },
            timings: s.timings,
        }
    }
}

pub fn load(path: &Path) -> Reply {
    let raw = crate::files::read_limited(path, 64 << 20)?;
    parse(
        &path.file_name().unwrap_or_default().to_string_lossy(),
        &raw,
    )
}

pub fn sample() -> Reply {
    parse(
        "mercury-demo.har",
        include_bytes!("../../docs/samples/mercury-demo.har"),
    )
}

pub fn application_sample() -> Reply {
    parse(
        "app-diagnostics.json",
        include_bytes!("../../docs/samples/app-diagnostics.json"),
    )
}

fn parse(name: &str, raw: &[u8]) -> Reply {
    let data: Archive = serde_json::from_slice(
        raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw),
    )
    .map_err(|e| {
        if e.to_string().starts_with("超过 50,000") {
            "单个文件最多支持 50,000 条记录".to_string()
        } else {
            format!("记录格式无效（第 {} 行，第 {} 列）", e.line(), e.column())
        }
    })?;
    let (format, entries) = match (data.log, data.sessions) {
        (Some(log), None) => (
            "HAR",
            log.entries
                .0
                .into_iter()
                .enumerate()
                .map(summary)
                .collect::<Vec<_>>(),
        ),
        (None, Some(list)) if data.export_schema.as_deref() == Some("mercury-sniff-sessions") => {
            if data.version != Some(3) {
                return Err("仅支持 Mercury v3 会话 JSON，请选择兼容文件或导入 HAR".into());
            }
            (
                "Mercury v3",
                list.0
                    .into_iter()
                    .map(Entry::from)
                    .enumerate()
                    .map(summary)
                    .collect(),
            )
        }
        _ => return Err("请选择 HAR 或 Mercury v3 会话 JSON 文件".into()),
    };
    let mut result = json!({"name":name,"format":format});
    result["entries"] = Value::Array(entries);
    Ok(result)
}

fn summary((id, row): (usize, Entry)) -> Value {
    let url = Url::parse(&row.request.url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https" | "ws" | "wss"))
        .map(|u| format!("{}{}", u.origin().ascii_serialization(), u.path()))
        .unwrap_or_default();
    let phases: BTreeMap<_, _> = row
        .timings
        .filter(|fields| !fields.contains_key("_mercuryUnattributed"))
        .unwrap_or_default()
        .into_iter()
        .filter(|(key, value)| {
            matches!(
                key.as_str(),
                "blocked" | "dns" | "connect" | "ssl" | "send" | "wait" | "receive"
            ) && value.as_f64().is_some_and(|n| n >= 0.0)
        })
        .collect();
    let content = row.response.content;
    let size = content.as_ref().and_then(|c| c.size);
    let mime = content
        .and_then(|c| c.mime_type)
        .map(|m| m.split(';').next().unwrap_or("").trim().to_owned());
    json!({
        "id": id,
        "at": row.started_date_time.unwrap_or_default(),
        "url": url,
        "method": row.request.method,
        "statusCode": row.response.status,
        "durationMs": row.time.filter(|n|*n>=0.0),
        "protocol": row.response.http_version.or(row.request.http_version),
        "bytes": size,
        "contentType": mime,
        "phases": phases,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_only_summary_fields() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("test.har");
        let e = json!({"request":{"url":"https://omit:omit@a.local/sample?secret=omit#omit","method":"GET","headers":[{"name":"Cookie","value":"omit"}]},
            "response":{"status":200,"content":{"size":42,"mimeType":"text/plain; charset=UTF-8","text":"omit"}},
            "timings":{"wait":3,"_extra":"omit","connect":-1},"time":4});
        std::fs::write(&p, json!({"log":{"entries":[e]}}).to_string()).unwrap();
        let result = load(&p).unwrap();
        assert!(!result.to_string().contains("omit"));
        assert_eq!(result["entries"][0]["url"], "https://a.local/sample");
        assert_eq!(result["entries"][0]["phases"], json!({"wait":3}));
        std::fs::write(&p, "[]").unwrap();
        assert!(load(&p).is_err());
    }

    #[test]
    fn v3_uses_metadata_only_and_rejects_other_schemas() {
        let mut v = json!({"exportSchema":"mercury-sniff-sessions","version":3,
            "sessions":[{"id":"private","url":"https://demo.invalid/v1?private","method":"GET","httpVersion":"HTTP/2",
            "statusCode":201,"contentType":"application/json; hidden=private","duration":13,
            "timestamp":"2026-01-01T00:00:00Z","responseSize":5,"reqBodyB64":"private",
            "headers":{"X-Test":"private"},"wsMessages":[{"data":"private"}]}]});
        let parse_sample = |v: &Value| parse("fixture.json", &serde_json::to_vec(v).unwrap());
        let result = parse_sample(&v).unwrap();
        assert_eq!(result["format"], "Mercury v3");
        assert_eq!(result["entries"][0]["contentType"], "application/json");
        assert_eq!(result["entries"][0]["bytes"], 5);
        assert_eq!(result["entries"][0]["durationMs"], 13.0);
        assert_eq!(result["entries"][0]["phases"], json!({}));
        v["sessions"][0]["timings"] =
            json!({"blocked":1,"send":2,"wait":4,"receive":6,"extra":"private"});
        let result = parse_sample(&v).unwrap();
        assert_eq!(
            result["entries"][0]["phases"],
            json!({"blocked":1,"send":2,"wait":4,"receive":6})
        );
        assert!(!result.to_string().contains("private"));
        v["version"] = json!(99);
        assert!(parse_sample(&v).is_err());
        v["version"] = json!(3);
        v["exportSchema"] = json!("other");
        assert!(parse_sample(&v).is_err());
    }

    #[test]
    fn an_unmeasured_phase_is_different_from_a_measured_zero() {
        let mut entry = json!({"request":{"url":"https://example.invalid/","method":"GET"},
            "response":{"status":200},"time":37,
            "timings":{"send":0,"wait":0,"receive":0,"_mercuryUnattributed":37}});
        let old = entry.clone();
        entry["timings"] = json!({"send":0,"wait":12,"receive":25});
        let data = json!({"log":{"entries":[old,entry]}});
        let doc = parse("timing.har", &serde_json::to_vec(&data).unwrap()).unwrap();
        assert_eq!(doc["entries"][0]["durationMs"], 37.0);
        assert_eq!(doc["entries"][0]["phases"], json!({}));
        assert_eq!(
            doc["entries"][1]["phases"],
            json!({"send":0,"wait":12,"receive":25})
        );
    }

    #[test]
    fn own_application_summary_and_missing_status() {
        let data = application_sample().unwrap();
        let rows = data["entries"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[1]["durationMs"].as_f64().unwrap() - rows[0]["durationMs"].as_f64().unwrap(),
            720.0
        );
        assert_eq!(rows[2]["statusCode"], 0);
        let v=br#"{"exportSchema":"mercury-sniff-sessions","version":3,"sessions":[{"url":"https://test.invalid/list","method":"GET"}]}"#;
        let r = parse("test.json", v).unwrap();
        assert!(r["entries"][0]["durationMs"].is_null());
        assert_eq!(r["entries"][0]["statusCode"], 0);
    }

    #[test]
    fn loads_bundled_example_and_bounds_entry_count() {
        let result = sample().unwrap();
        let rows = result["entries"].as_array().unwrap();
        assert_eq!(rows.len(), 12);
        assert_eq!(rows.iter().filter(|r| r["statusCode"] == 503).count(), 1);
        let raw = serde_json::to_vec(&vec![0; MAX_ROWS + 1]).unwrap();
        assert!(serde_json::from_slice::<Rows<u8>>(&raw).is_err());
    }
}
