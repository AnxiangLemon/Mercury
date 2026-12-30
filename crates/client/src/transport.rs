use crate::timings::NetworkClock;
use mercury_core::Context;
use reqwest::{
    Client, Proxy, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

pub type Headers = BTreeMap<String, String>;
type Key = (PathBuf, String);
static RUNNING: LazyLock<Mutex<HashMap<Key, CancellationToken>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Default, Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    #[serde(skip_serializing)]
    pub request_id: String,
    pub timeout: Option<u32>,
    pub proxy_mode: String,
    pub proxy_url: String,
    pub insecure: bool,
    pub fingerprint: String,
    #[serde(skip)]
    pub mercury_proxy: Option<String>,
}

impl Options {
    pub fn client(&self, http2: bool, clock: &NetworkClock) -> Result<Client, String> {
        // Keep the original response headers and apply bounded decoding ourselves.
        let mut builder = Client::builder()
            .tls_backend_native()
            .dns_resolver(std::sync::Arc::new(clock.clone()))
            .connector_layer(clock.clone())
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .no_gzip()
            .no_zstd()
            .no_brotli()
            .no_deflate()
            .user_agent("MercuryRust/0.1");
        if http2 {
            builder = builder.http2_prior_knowledge();
        }
        if self.insecure {
            builder = builder.danger_accept_invalid_certs(true);
        }
        builder = match self.proxy_mode.as_str() {
            "" | "none" => builder.no_proxy(),
            "system" => builder,
            "mercury" => {
                let raw = self
                    .mercury_proxy
                    .as_deref()
                    .ok_or("Mercury 抓包代理未启动")?;
                let url = Url::parse(raw).map_err(|_| "Mercury 代理地址无效")?;
                builder.proxy(Proxy::all(url).map_err(|_| "代理配置无效")?)
            }
            "custom" => {
                let url =
                    Url::parse(self.proxy_url.trim()).map_err(|_| "请填写有效的自定义代理地址")?;
                if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h")
                    || !url.has_host()
                {
                    return Err("代理地址应使用 http://、https:// 或 socks5://".into());
                }
                builder.proxy(Proxy::all(url).map_err(|_| "代理配置无效")?)
            }
            _ => return Err("不支持该代理模式".into()),
        };
        builder
            .build()
            .map_err(|e| format!("创建客户端失败：{}", e.without_url()))
    }
}

pub fn target(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|_| "请填写完整的 HTTP 或 HTTPS 地址")?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return Err("仅支持 HTTP 或 HTTPS 地址".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("请在 Auth 选项中填写认证信息，URL 中不能包含用户名或密码".into());
    }
    Ok(url)
}

/// Framing and routing headers must be calculated from the current request.
pub fn managed_header(key: &str) -> bool {
    matches!(
        key,
        "content-length"
            | "host"
            | "transfer-encoding"
            | "proxy-authorization"
            | "proxy-connection"
            | "connection"
            | "upgrade"
            | "te"
            | "trailer"
            | ":authority"
    )
}

pub fn request_headers(input: &Headers, grpc: bool) -> Result<HeaderMap, String> {
    let mut out = HeaderMap::new();
    for (k, v) in input {
        let key = k.trim();
        if key.is_empty() || key == ":authority" {
            continue;
        }
        let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| "无效的请求头名称")?;
        if managed_header(name.as_str())
            || (grpc
                && matches!(
                    name.as_str(),
                    "content-type" | "grpc-encoding" | "grpc-accept-encoding"
                ))
        {
            continue;
        }
        let value = HeaderValue::from_str(v).map_err(|_| format!("无效的请求头值：{name}"))?;
        out.try_append(name, value).map_err(|_| "请求头过多")?;
    }
    Ok(out)
}

pub fn headers(input: &HeaderMap, grpc: bool) -> Headers {
    let mut out = Headers::new();
    for key in input.keys() {
        let name = if grpc {
            key.as_str().to_owned()
        } else if key == "set-cookie" {
            continue;
        } else {
            let mut start = true;
            key.as_str()
                .chars()
                .map(|ch| {
                    let c = if start { ch.to_ascii_uppercase() } else { ch };
                    start = ch == '-';
                    c
                })
                .collect()
        };
        let value = input
            .get_all(key)
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()))
            .collect::<Vec<_>>()
            .join(", ");
        out.insert(name, value);
    }
    out
}

pub fn cancel(ctx: &Context, id: &str) -> bool {
    let key = (ctx.data_dir.clone(), id.to_owned());
    if let Some(token) = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        token.cancel();
        true
    } else {
        false
    }
}

/// Drop unregisters even when an in-flight Tauri future is discarded.
pub struct Request {
    key: Option<Key>,
    pub stop: CancellationToken,
    pub clock: NetworkClock,
    pub deadline: tokio::time::Instant,
    start: Instant,
    headers_at: Option<Duration>,
}

impl Request {
    pub fn register(ctx: &Context, options: &Options) -> Result<Self, String> {
        let stop = CancellationToken::new();
        let key = if options.request_id.is_empty() {
            None
        } else {
            let key = (ctx.data_dir.clone(), options.request_id.clone());
            let mut map = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
            if map.contains_key(&key) {
                return Err("请求已在进行中".into());
            }
            map.insert(key.clone(), stop.clone());
            Some(key)
        };
        let timeout = options.timeout.filter(|&n| n > 0).unwrap_or(30).min(3600);
        Ok(Self {
            key,
            stop,
            clock: NetworkClock::default(),
            start: Instant::now(),
            headers_at: None,
            deadline: tokio::time::Instant::now() + Duration::from_secs(timeout as u64),
        })
    }

    pub fn received_headers(&mut self) {
        self.headers_at = Some(self.start.elapsed());
    }

    pub fn finish(&self, out: &mut Value) {
        let total = self.start.elapsed();
        let wait = self.headers_at.unwrap_or(total);
        out["durationMs"] = json!(total.as_millis() as u64);
        out["timings"] = self.clock.report(total, wait);
    }

    pub async fn run<T>(
        &self,
        action: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        tokio::select! {
            biased;
            _ = self.stop.cancelled() => Err("请求已取消".into()),
            _ = tokio::time::sleep_until(self.deadline) => Err("请求超时".into()),
            result = action => result,
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        if let Some(key) = &self.key {
            RUNNING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(key);
        }
    }
}

pub fn network_error(error: reqwest::Error) -> String {
    use std::error::Error;
    if error.is_timeout() {
        return "请求超时".into();
    }
    let error = error.without_url();
    let mut cause: &dyn Error = &error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    format!("请求失败：{cause}")
}
