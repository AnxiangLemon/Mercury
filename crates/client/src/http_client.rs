use crate::{
    cookies, decode, history,
    transport::{self, Headers, Options, Request},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use mercury_core::Context;
use reqwest::{Method, Response, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Payload {
    pub method: String,
    pub url: String,
    pub headers: Headers,
    pub body: String,
    pub body_base64: String,
    pub no_redirect: bool,
    pub use_cookie_jar: bool,
    #[serde(flatten)]
    pub options: Options,
}

pub async fn send(mut payload: Payload, ctx: &Context) -> Value {
    payload.method = payload.method.trim().to_ascii_uppercase();
    if payload.method.is_empty() {
        payload.method = "GET".into();
    }
    let mut out =
        json!({"statusCode":0, "status":"", "headers":{}, "body":"", "size":0, "redirects":[]});
    {
        let mut running = match Request::register(ctx, &payload.options) {
            Ok(r) => r,
            Err(error) => return json!({"error":error,"durationMs":0}),
        };
        if let Err(error) = execute(ctx, &payload, &mut running, &mut out).await {
            out["error"] = Value::String(error);
        }
        running.finish(&mut out);
    }
    if let Err(error) = history::add(ctx, payload, &out).await {
        out["historyError"] = Value::String(error);
    }
    out
}

fn set_cookies(response: &Response) -> Vec<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .collect()
}

async fn exchange(
    ctx: &Context,
    req: &Payload,
    out: &mut Value,
    clock: &crate::timings::NetworkClock,
) -> Result<Response, String> {
    let mut url = transport::target(&req.url)?;
    let mut method = Method::from_bytes(req.method.as_bytes()).map_err(|_| "无效的请求方法")?;
    if matches!(method, Method::CONNECT | Method::TRACE) {
        return Err("仅支持常规 HTTP API 请求".into());
    }
    let mut headers = transport::request_headers(&req.headers, false)?;
    if !headers.contains_key(header::ACCEPT_ENCODING) && !headers.contains_key(header::RANGE) {
        headers.insert(
            header::ACCEPT_ENCODING,
            header::HeaderValue::from_static("gzip, deflate, br, zstd"),
        );
    }
    let mut body = if !req.body_base64.is_empty() {
        Bytes::from(
            STANDARD
                .decode(&req.body_base64)
                .map_err(|_| "Body Base64 解码失败")?,
        )
    } else {
        Bytes::copy_from_slice(req.body.as_bytes())
    };
    let client = req.options.client(false, clock)?;
    let mut count = 0;
    loop {
        let mut current = headers.clone();
        if req.use_cookie_jar {
            cookies::attach(ctx, &url, &mut current).await?;
        }
        let mut builder = client.request(method.clone(), url.clone()).headers(current);
        if !body.is_empty() {
            builder = builder.body(body.clone());
        }
        let (response, elapsed, reused) = clock
            .send(
                builder,
                url.scheme() == "https",
                matches!(
                    req.options.proxy_mode.as_str(),
                    "custom" | "system" | "mercury"
                ),
            )
            .await?;
        if req.use_cookie_jar {
            cookies::save(ctx, &url, &set_cookies(&response)).await?;
        }
        let status = response.status().as_u16();
        if !req.no_redirect
            && matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(location) = response.headers().get(header::LOCATION)
            && let Ok(value) = location.to_str()
        {
            if count >= 10 {
                return Err("重定向超过 10 次".into());
            }
            let next = url.join(value).map_err(|_| "重定向地址无效")?;
            let next = transport::target(next.as_str())?;
            if url.scheme() == "https" && next.scheme() != "https" {
                return Err("已阻止 HTTPS 降级重定向".into());
            }
            if matches!(status, 301..=303) {
                if method != Method::HEAD {
                    method = Method::GET;
                }
                body = Bytes::new();
                headers.remove(header::CONTENT_TYPE);
                headers.remove(header::CONTENT_ENCODING);
            }
            if url.origin() != next.origin() {
                if !body.is_empty() {
                    return Err("请手动确认携带正文的跨站重定向".into());
                }
                // User-defined credentials may use arbitrary header names.
                let mut safe = header::HeaderMap::new();
                for key in [
                    header::ACCEPT,
                    header::ACCEPT_LANGUAGE,
                    header::ACCEPT_ENCODING,
                    header::USER_AGENT,
                ] {
                    if let Some(value) = headers.get(&key) {
                        safe.insert(key, value.clone());
                    }
                }
                headers = safe;
            }
            out["redirects"]
                .as_array_mut()
                .expect("redirects initialized as an array")
                .push(json!({
                    "statusCode":status, "url":url.as_str(),
                    "durationMs":elapsed.as_secs_f64()*1000.0, "reused":reused
                }));
            count += 1;
            out["finalUrl"] = Value::String(next.to_string());
            url = next;
            continue;
        }
        return Ok(response);
    }
}

async fn execute(
    ctx: &Context,
    req: &Payload,
    running: &mut Request,
    out: &mut Value,
) -> Result<(), String> {
    let response = running.run(exchange(ctx, req, out, &running.clock)).await?;
    running.received_headers();
    out["statusCode"] = json!(response.status().as_u16());
    out["status"] = Value::String(response.status().to_string());
    out["protocol"] = Value::String(format!("{:?}", response.version()));
    out["headers"] = json!(transport::headers(response.headers(), false));
    out["setCookies"] = json!(set_cookies(&response));
    if let Some(address) = response.remote_addr() {
        out["remoteAddr"] = Value::String(address.to_string());
    }
    let coding = out["headers"]["Content-Encoding"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let content_type = out["headers"]["Content-Type"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let sse = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("text/event-stream");
    let data = if sse {
        out["stream"] = Value::Bool(true);
        ctx.emit(
            "request-stream",
            json!({
                "requestId":req.options.request_id, "type":"open", "at":crate::now_ms(),
                "statusCode":out["statusCode"],"headers":out["headers"],
            }),
        );
        let mut raw = vec![];
        let mut events = decode::Event::default();
        // An open event stream lives until EOF or explicit cancellation.
        tokio::select! {
            biased;
            _ = running.stop.cancelled() => out["streamCancelled"] = Value::Bool(true),
            result = decode::stream(response,&coding,&mut raw,ctx,&req.options.request_id,&mut events) => {
                if let Err(e) = result { out["streamError"] = Value::String(e); }
            }
        }
        out["receivedCount"] = json!(events.count);
        out["receivedBytes"] = json!(events.bytes);
        raw
    } else {
        running.run(decode::body(response, &coding, out)).await?
    };
    decode::present(out, data, &content_type, sse);
    Ok(())
}
