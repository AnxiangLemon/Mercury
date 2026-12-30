//! Native API client used by Mercury's desktop UI.
//! Requests are only sent by the two explicit Send commands.
#![forbid(unsafe_code)]

mod cookies;
mod decode;
mod grpc;
mod history;
mod http_client;
mod timings;
mod transport;

use mercury_core::Context;
use serde_json::Value;

pub const METHODS: &[&str] = &[
    "SendHTTPRequest",
    "SendGRPCRequest",
    "CancelHTTPRequest",
    "ListRequestHistory",
    "GetRequestHistory",
    "ClearRequestHistory",
    "ListRequestCookies",
    "DeleteRequestCookie",
];

pub use http_client::Payload as HttpPayload;
pub use transport::Options as TransportOptions;

pub async fn send_http(payload: http_client::Payload, ctx: &Context) -> Value {
    http_client::send(payload, ctx).await
}

pub async fn dispatch(method: &str, args: &[Value], ctx: &Context) -> Result<Value, String> {
    dispatch_with_proxy(method, args, ctx, None).await
}

pub async fn dispatch_with_proxy(
    method: &str,
    args: &[Value],
    ctx: &Context,
    mercury_proxy: Option<String>,
) -> Result<Value, String> {
    let text = |n: usize| {
        args.get(n)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{method} 缺少字符串参数 {}", n + 1))
    };
    match method {
        "SendHTTPRequest" => {
            let mut request: http_client::Payload =
                serde_json::from_str(text(0)?).map_err(|e| format!("请求参数无效：{e}"))?;
            request.options.mercury_proxy = mercury_proxy;
            let response = http_client::send(request, ctx).await;
            Ok(Value::String(response.to_string()))
        }
        "SendGRPCRequest" => {
            let mut request: grpc::Payload =
                serde_json::from_value(args.first().cloned().unwrap_or_default())
                    .map_err(|e| format!("gRPC 参数无效：{e}"))?;
            request.options.mercury_proxy = mercury_proxy;
            Ok(grpc::send(request, ctx).await)
        }
        "CancelHTTPRequest" => Ok(Value::Bool(transport::cancel(ctx, text(0)?))),
        "ListRequestHistory" => history::list(ctx).await,
        "GetRequestHistory" => history::get(ctx, text(0)?.to_owned()).await,
        "ClearRequestHistory" => history::clear(ctx).await,
        "ListRequestCookies" => cookies::list(ctx).await,
        "DeleteRequestCookie" => cookies::delete(ctx, text(0)?, text(1)?, text(2)?).await,
        _ => Err(format!("未知客户端命令：{method}")),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// Serialize read/modify/write per store, outside the async runtime's I/O workers.
async fn records<T, F, R>(
    ctx: &Context,
    name: &'static str,
    lock: &'static std::sync::Mutex<()>,
    edit: F,
) -> Result<R, String>
where
    T: serde::de::DeserializeOwned + serde::Serialize,
    F: FnOnce(&mut Vec<T>) -> Result<(R, bool), String> + Send + 'static,
    R: Send + 'static,
{
    let path = ctx.data_dir.join(name);
    tokio::task::spawn_blocking(move || {
        let _guard = lock.lock().map_err(|_| format!("{name} 数据锁异常"))?;
        let mut rows: Vec<T> = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Option<Vec<T>>>(&bytes)
                .map_err(|e| format!("无法解析 {name}，已保留原文件：{e}"))?
                .unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("读取 {name} 失败：{e}")),
        };
        let (result, save) = edit(&mut rows)?;
        if save {
            let bytes =
                serde_json::to_vec(&rows).map_err(|e| format!("序列化 {name} 失败：{e}"))?;
            mercury_core::atomic_write(&path, &bytes)?;
        }
        Ok(result)
    })
    .await
    .map_err(|e| format!("处理 {name} 失败：{e}"))?
}
