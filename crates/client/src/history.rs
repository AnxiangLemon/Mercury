use crate::{http_client::Payload, now_ms, records};
use mercury_core::Context;
use percent_encoding::percent_decode_str;
use reqwest::Url;
use serde_json::{Value, json};
use std::sync::Mutex;

const FILE: &str = "request_history.json";
const MAX_ITEMS: usize = 200;
const MAX_BODY: usize = 64 << 10;
static LOCK: Mutex<()> = Mutex::new(());

fn sensitive(name: &str) -> bool {
    let key = name.trim().to_ascii_lowercase().replace(['-', '_'], "");
    matches!(
        key.as_str(),
        "authorization"
            | "proxyauthorization"
            | "cookie"
            | "setcookie"
            | "key"
            | "password"
            | "passwd"
            | "pwd"
            | "signature"
            | "sessionid"
    ) || key.ends_with("token")
        || key.ends_with("apikey")
        || key.ends_with("secret")
}

fn sensitive_fields(value: &Value) -> bool {
    match value {
        Value::Object(obj) => obj.iter().any(|(k, v)| sensitive(k) || sensitive_fields(v)),
        Value::Array(items) => items.iter().any(sensitive_fields),
        _ => false,
    }
}

fn snapshot(mut req: Payload, result: &Value) -> Value {
    let mut redacted = false;
    req.headers.retain(|name, _| {
        let omit = sensitive(name);
        redacted |= omit;
        !omit && !crate::transport::managed_header(&name.trim().to_ascii_lowercase())
    });
    if let Ok(mut url) = Url::parse(req.url.trim())
        && matches!(url.scheme(), "http" | "https")
        && url.has_host()
    {
        if !url.username().is_empty() || url.password().is_some() {
            let _ = url.set_password(None);
            let _ = url.set_username("");
            redacted = true;
        }
        if url.query_pairs().any(|(key, _)| sensitive(&key)) {
            let pairs: Vec<_> = url
                .query_pairs()
                .filter(|(key, _)| !sensitive(key))
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            url.set_query(None);
            if !pairs.is_empty() {
                url.query_pairs_mut().extend_pairs(pairs);
            }
            redacted = true;
        }
        if url.fragment().is_some() {
            url.set_fragment(None);
            redacted = true;
        }
        if redacted {
            req.url = url.into();
        }
    } else {
        // Do not save malformed, potentially credential-bearing URLs.
        req.url.clear();
        redacted = true;
    }
    if req.options.proxy_url.contains('@') {
        req.options.proxy_url.clear();
        redacted = true;
    }
    let body_omitted = req.body.len() + req.body_base64.len() > MAX_BODY;
    if body_omitted {
        req.body.clear();
        req.body_base64.clear();
    } else if !req.body.is_empty() {
        let protected = serde_json::from_str::<Value>(&req.body)
            .is_ok_and(|v| sensitive_fields(&v))
            || req
                .body
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .any(|(key, _)| sensitive(&percent_decode_str(key).decode_utf8_lossy()));
        if protected {
            req.body.clear();
            redacted = true;
        }
    }
    let media_type = result["headers"]["Content-Type"]
        .as_str()
        .and_then(|s| s.parse::<mime::Mime>().ok())
        .map(|m| m.essence_str().to_owned());
    json!({
        "id": uuid::Uuid::new_v4().to_string(), "at": now_ms(),
        "method": req.method, "url": req.url,
        "statusCode": result["statusCode"].as_u64().unwrap_or(0),
        "durationMs": result["durationMs"].as_u64().unwrap_or(0),
        "size": result["size"].as_u64().unwrap_or(0),
        "bytes": result["size"], "protocol": result["protocol"], "contentType": media_type,
        "phases": {"blocked": result["timings"]["prepare"], "dns": result["timings"]["dns"],
            "connect": result["timings"]["connect"], "wait":result["timings"]["ttfb"], "receive":result["timings"]["download"]},
        "error": result["error"].as_str().unwrap_or(""),
        "bodyOmitted": body_omitted, "redacted": redacted,
        "request": req
    })
}

pub async fn add(ctx: &Context, request: Payload, result: &Value) -> Result<(), String> {
    let entry = snapshot(request, result);
    records(ctx, FILE, &LOCK, move |items| {
        items.insert(0, entry);
        items.truncate(MAX_ITEMS);
        Ok(((), true))
    })
    .await?;
    ctx.emit("mercury:history-changed", Value::Null);
    Ok(())
}

pub async fn list(ctx: &Context) -> Result<Value, String> {
    records(ctx, FILE, &LOCK, |items: &mut Vec<Value>| {
        for row in items.iter_mut() {
            if let Some(obj) = row.as_object_mut() {
                obj.remove("request");
            }
        }
        Ok((Value::Array(std::mem::take(items)), false))
    })
    .await
}

pub async fn get(ctx: &Context, id: String) -> Result<Value, String> {
    records(ctx, FILE, &LOCK, move |items: &mut Vec<Value>| {
        let entry = items
            .iter()
            .find(|r| r["id"] == id)
            .ok_or("历史记录不存在")?;
        Ok((entry.clone(), false))
    })
    .await
}

pub async fn clear(ctx: &Context) -> Result<Value, String> {
    records(ctx, FILE, &LOCK, |items: &mut Vec<Value>| {
        items.clear();
        Ok(((), true))
    })
    .await?;
    ctx.emit("mercury:history-changed", Value::Null);
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_body_limit_and_obvious_private_fields() {
        for (body, omitted) in [
            ("x".repeat(MAX_BODY + 1), true),
            ("key=abc&n=1".into(), false),
            (r#"{"user":{"password":"test"}}"#.into(), false),
        ] {
            let req = Payload {
                body,
                url: "https://example.invalid/path".into(),
                ..Payload::default()
            };
            let snap = snapshot(req, &json!({}));
            assert_eq!(snap["bodyOmitted"], omitted);
            assert_eq!(snap["redacted"], !omitted);
            assert_eq!(snap["request"]["body"], "");
        }
    }
}
