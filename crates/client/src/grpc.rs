//! gRPC over HTTP/2. Keep body frames (including trailers) instead of converting
//! to a plain byte stream, so a service error cannot be mistaken for HTTP 200.
use crate::{
    decode, now_ms,
    transport::{self, Headers, Options, Request},
};
use bytes::{Buf, BytesMut};
use http_body_util::BodyExt;
use mercury_core::Context;
use percent_encoding::percent_decode_str;
use prost_reflect::{DescriptorPool, MethodDescriptor};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_MESSAGE: usize = 16 << 20;
const MAX_MESSAGES: usize = 1000;
const MAX_TOTAL: usize = 32 << 20;
const STATUS: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Payload {
    target: String,
    method: String,
    message: String,
    message_kind: String,
    metadata: Headers,
    #[serde(flatten)]
    pub options: Options,
}

fn append(buffer: &mut Vec<u8>, message: &[u8]) -> Result<(), String> {
    if message.len() > MAX_MESSAGE || buffer.len() + message.len() + 5 > MAX_TOTAL {
        return Err("gRPC 请求超过大小限制（单条 16 MiB，总计 32 MiB）".into());
    }
    buffer.push(0);
    buffer.extend_from_slice(&(message.len() as u32).to_be_bytes());
    buffer.extend_from_slice(message);
    Ok(())
}

fn encode(
    req: &Payload,
    pool: &DescriptorPool,
    method: Option<&MethodDescriptor>,
) -> Result<(Vec<u8>, usize), String> {
    let mut body = vec![];
    let mut count = 1;
    if req.message_kind == "hex" {
        let compact: String = req.message.split_whitespace().collect();
        if compact.len() > MAX_MESSAGE * 2 {
            return Err("Hex 消息超过 16 MiB".into());
        }
        append(
            &mut body,
            &hex::decode(compact).map_err(|_| "Hex 消息无效")?,
        )?;
    } else {
        let method = method.ok_or("Schema 中没有该方法，请导入 .proto 或使用 Hex 消息")?;
        let input = method.input();
        let mut push = |text: &str| {
            let message = mercury_proto::encode_json(pool, input.full_name(), text)?;
            append(&mut body, &message)
        };
        if method.is_client_streaming() && req.message.trim_start().starts_with('[') {
            // Keep JSON numbers and duplicate keys exactly as supplied to the schema decoder.
            let messages: Vec<&serde_json::value::RawValue> = serde_json::from_str(&req.message)
                .map_err(|e| format!("客户端流需要 JSON 数组：{e}"))?;
            if messages.len() > MAX_MESSAGES {
                return Err("客户端流最多发送 1000 条消息".into());
            }
            count = messages.len();
            for message in messages {
                push(message.get())?;
            }
        } else {
            push(&req.message)?;
        }
    }
    Ok((body, count))
}

fn describe(ctx: &Context, pool: &DescriptorPool, output: Option<&str>, data: &[u8]) -> String {
    if let Some(name) = output
        && let Ok((text, _)) = mercury_proto::decode_json(pool, name, data)
    {
        return text;
    }
    if data.is_empty() {
        return "{}".into();
    }
    mercury_proto::decode_text(ctx, data, "").unwrap_or_else(|_| hex::encode(data))
}

pub async fn send(payload: Payload, ctx: &Context) -> Value {
    let mut out = json!({"httpStatus":0,"grpcStatus":-1, "statusName":"",
        "durationMs":0,"headers":{}, "trailers":{}, "messages":[]});
    let mut running = match Request::register(ctx, &payload.options) {
        Ok(r) => r,
        Err(error) => {
            out["error"] = Value::String(error);
            return out;
        }
    };
    if let Err(e) = execute(ctx, &payload, &mut running, &mut out).await {
        out["error"] = Value::String(e);
    }
    running.finish(&mut out);
    out
}

async fn execute(
    ctx: &Context,
    req: &Payload,
    running: &mut Request,
    out: &mut Value,
) -> Result<(), String> {
    let target = req.target.trim();
    if target.is_empty() {
        return Err("请填写 gRPC 目标地址".into());
    }
    let mut url = if target.contains("://") {
        transport::target(target)?
    } else {
        transport::target(&format!("https://{target}"))?
    };
    let path = req.method.trim().trim_start_matches('/');
    let (service, name) = path
        .split_once('/')
        .ok_or("方法名格式应为 /pkg.Service/Method")?;
    if service.split('.').chain([name]).any(|part| {
        part.is_empty() || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    }) {
        return Err("方法名格式应为 /pkg.Service/Method".into());
    }
    url.set_path(path);
    url.set_fragment(None);
    url.set_query(None);

    let pool = match mercury_proto::descriptor_pool(ctx) {
        Ok(pool) => pool,
        Err(_) if req.message_kind == "hex" => DescriptorPool::new(),
        Err(error) => return Err(error),
    };
    let method = pool
        .get_service_by_name(service)
        .and_then(|s| s.methods().find(|m| m.name() == name));
    let (body, sent) = encode(req, &pool, method.as_ref())?;
    let sent_bytes = body.len() - 5 * sent;
    let streaming = method
        .as_ref()
        .is_some_and(MethodDescriptor::is_server_streaming);
    let output = method.map(|m| m.output());
    let client = req.options.client(true, &running.clock)?;
    let secure = url.scheme() == "https";
    let request = client
        .post(url)
        .headers(transport::request_headers(&req.metadata, true)?)
        .header("content-type", "application/grpc+proto")
        .header("te", "trailers")
        .header("grpc-accept-encoding", "gzip")
        .body(body);
    let (response, _, _) = running
        .run(running.clock.send(
            request,
            secure,
            matches!(req.options.proxy_mode.as_str(), "custom" | "system"),
        ))
        .await?;
    running.received_headers();
    out["httpStatus"] = json!(response.status().as_u16());
    out["sentCount"] = json!(sent);
    out["sentBytes"] = json!(sent_bytes);
    out["protocol"] = json!(format!("{:?}", response.version()));
    if let Some(address) = response.remote_addr() {
        out["remoteAddr"] = json!(address.to_string());
    }
    ctx.emit(
        "request-stream",
        json!({
            "type":"grpc-open", "at":now_ms(), "requestId":req.options.request_id,
            "httpStatus":out["httpStatus"], "sentCount":sent, "sentBytes":sent_bytes,
        }),
    );
    out["headers"] = json!(transport::headers(response.headers(), true));
    let encoding = out["headers"]["grpc-encoding"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut stream = reqwest::Body::from(response);
    let mut pending = BytesMut::new();
    let mut total = 0;
    let mut total_text = 0;
    let mut seen = 0;
    loop {
        let next = tokio::select! {
            biased;
            _ = running.stop.cancelled() => {
                out["grpcStatus"] = json!(1);
                out["statusName"] = json!("CANCELLED");
                return Ok(());
            }
            _ = tokio::time::sleep_until(running.deadline), if !streaming => return Err("请求超时".into()),
            next = stream.frame() => next,
        };
        let Some(frame) = next else {
            break;
        };
        let frame = frame.map_err(transport::network_error)?;
        if let Some(trailers) = frame.trailers_ref() {
            out["trailers"] = json!(transport::headers(trailers, true));
        } else if let Some(data) = frame.data_ref() {
            pending.extend_from_slice(data);
        }
        while pending.len() >= 5 {
            let flag = pending[0];
            let size = (&pending[1..5]).get_u32() as usize;
            if flag > 1 || size > MAX_MESSAGE {
                return Err(format!("无效 gRPC 帧（标志 {flag}，长度 {size}）"));
            }
            if pending.len() < 5 + size {
                break;
            }
            pending.advance(5);
            let bytes = pending.split_to(size);
            let decoded;
            let data = if flag == 1 {
                if !encoding.eq_ignore_ascii_case("gzip") {
                    return Err("gRPC 压缩帧缺少有效的 gzip 编码".into());
                }
                decoded = decode::decompress(&bytes, &encoding, MAX_MESSAGE)
                    .await
                    .map_err(|e| format!("gRPC 消息解压失败：{e}"))?;
                if decoded.len() > MAX_MESSAGE {
                    return Err("gRPC 解压消息超过 16 MiB".into());
                }
                decoded.as_slice()
            } else {
                bytes.as_ref()
            };
            total += data.len();
            seen += 1;
            out["receivedCount"] = json!(seen);
            out["receivedBytes"] = json!(total);
            if total > MAX_TOTAL || seen > MAX_MESSAGES || total_text >= MAX_TOTAL {
                out["truncated"] = Value::Bool(true);
                continue;
            }
            let text = describe(ctx, &pool, output.as_ref().map(|d| d.full_name()), data);
            total_text += text.len();
            if total_text > MAX_TOTAL {
                out["truncated"] = Value::Bool(true);
                continue;
            }
            if streaming {
                ctx.emit(
                    "request-stream",
                    json!({"requestId":req.options.request_id,
                    "type":"message","at":now_ms(),"data":text,"bytes":data.len()}),
                );
            }
            let item = json!({"text":text,"hex":hex::encode(data),"size":data.len()});
            out["messages"]
                .as_array_mut()
                .expect("messages initialized as an array")
                .push(item);
        }
    }
    if !pending.is_empty() {
        return Err("gRPC 响应中存在不完整的帧".into());
    }
    let meta = if out["trailers"]["grpc-status"].is_string() {
        &out["trailers"]
    } else {
        &out["headers"]
    };
    let code = meta["grpc-status"]
        .as_str()
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(|| {
            format!(
                "响应缺少 grpc-status（HTTP {}），请检查目标服务",
                out["httpStatus"]
            )
        })?;
    let message = percent_decode_str(meta["grpc-message"].as_str().unwrap_or_default())
        .decode_utf8_lossy()
        .into_owned();
    out["grpcMessage"] = Value::String(message);
    out["grpcStatus"] = json!(code);
    out["statusName"] = json!(STATUS.get(code).copied().unwrap_or("UNKNOWN"));
    Ok(())
}
