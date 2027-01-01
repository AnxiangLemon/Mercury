use super::{session, trust};
use crate::settings::ActiveSettings;
use crate::types::{CaptureTimings, UpstreamVersion};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use bytes::Bytes;
use http::Request;
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::Response;
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::client::conn::{http1, http2};
use hyper_util::rt::TokioIo;
use parking_lot::Mutex;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_util::either::Either;
use url::Url;

const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const ALPN_PROBE_TIMEOUT: Duration = Duration::from_secs(6);
const H1_IDLE_TTL: Duration = Duration::from_secs(45);
const ALPN_CACHE_TTL: Duration = Duration::from_secs(300);
const MAX_IDLE_H1_PER_ORIGIN: usize = 8;
const MAX_ORIGINS: usize = 256;

type OutgoingBody = BoxBody<Bytes, std::io::Error>;

/// BodyExt::map_frame drops the size hint, which makes hyper use chunked
/// framing for previously fixed-length requests. Forward the original hint.
struct TimedUpload {
    body: OutgoingBody,
    last_frame: Arc<Mutex<Option<Instant>>>,
}

impl Body for TimedUpload {
    type Data = Bytes;
    type Error = std::io::Error;

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let frame = Pin::new(&mut self.body).poll_frame(cx);
        if matches!(frame, Poll::Ready(Some(Ok(_)))) {
            *self.last_frame.lock() = Some(Instant::now());
        }
        frame
    }
}

#[derive(Clone, Copy, Default)]
struct DialTiming {
    resolved: Option<Instant>,
    tcp: Option<Instant>,
    proxy: Option<Instant>,
    tls: Option<Instant>,
}

/// Monotonic observations on the successful attempt, local to this response.
/// These extensions are never sent to the peer.
#[derive(Clone, Copy)]
pub(super) struct ExchangeTiming {
    connecting: Option<Instant>,
    dial: DialTiming,
    version: Option<UpstreamVersion>,
    ready: Instant,
    sent: Instant,
    headers: Instant,
    first_body: Option<Instant>,
}

impl ExchangeTiming {
    pub(super) fn observe_body(&mut self) {
        self.first_body.get_or_insert_with(Instant::now);
    }

    pub(super) fn first_body_ms(self, start: Instant) -> Option<i64> {
        self.first_body
            .map(|t| t.saturating_duration_since(start).as_millis() as i64)
    }

    pub(super) fn phases(self, start: Instant, duration: i64) -> CaptureTimings {
        // Round offsets once, then subtract so the durations add up exactly.
        let offset = |t: Instant| t.saturating_duration_since(start).as_millis() as i64;
        let ready = offset(self.ready);
        let headers = offset(self.headers);
        let sent = offset(self.sent).clamp(ready, headers);
        let blocked = self.connecting.map(offset).unwrap_or(ready);
        let mut boundary = blocked;
        let mut stage = |end: Option<Instant>| {
            end.map(|end| {
                let previous = boundary;
                boundary = offset(end);
                boundary - previous
            })
        };
        let dns = stage(self.dial.resolved);
        let tcp = stage(self.dial.tcp);
        let proxy = stage(self.dial.proxy);
        let ssl = stage(self.dial.tls);
        CaptureTimings {
            blocked,
            dns,
            connect: self.connecting.map(|_| ready - blocked - dns.unwrap_or(0)),
            tcp,
            proxy,
            ssl,
            reused: Some(self.connecting.is_none()),
            upstream_version: self.version,
            first_body: self.first_body_ms(start),
            send: sent - ready,
            wait: headers - sent,
            receive: duration - headers,
        }
    }
}

#[derive(Clone)]
pub(super) struct TlsProfiles {
    h1: Arc<ClientConfig>,
    h2: Arc<ClientConfig>,
}

impl TlsProfiles {
    pub(super) fn for_capture(isolated: bool, pem: &str) -> Result<Self, String> {
        Self::from_store(trust::roots(isolated, pem)?)
    }

    fn from_store(store: RootCertStore) -> Result<Self, String> {
        let mut h1 =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("上游 TLS 配置失败: {e}"))?
                .with_root_certificates(store)
                .with_no_client_auth();
        h1.alpn_protocols = vec![b"http/1.1".to_vec()];
        let mut h2 = h1.clone();
        h2.alpn_protocols.insert(0, b"h2".to_vec());
        Ok(Self {
            h1: Arc::new(h1),
            h2: Arc::new(h2),
        })
    }

    fn config(&self, allow_h2: bool) -> Arc<ClientConfig> {
        if allow_h2 {
            self.h2.clone()
        } else {
            self.h1.clone()
        }
    }

    fn connector(&self, allow_h2: bool) -> TlsConnector {
        TlsConnector::from(self.config(allow_h2))
    }
}

impl Default for TlsProfiles {
    fn default() -> Self {
        static DEFAULT: OnceLock<TlsProfiles> = OnceLock::new();
        DEFAULT
            .get_or_init(|| {
                // The bundled ring provider supports rustls' default protocol versions.
                Self::for_capture(false, "").expect("ring TLS defaults")
            })
            .clone()
    }
}

pub fn upstream_tls_config(allow_h2: bool) -> Arc<ClientConfig> {
    TlsProfiles::default().config(allow_h2)
}

pub fn upstream_tls_connector(allow_h2: bool) -> TlsConnector {
    TlsProfiles::default().connector(allow_h2)
}

#[derive(PartialEq, Eq, Hash)]
struct PoolKey {
    // A worker belongs to the session that spawned it. A second listener must
    // never borrow a connection the first listener can cancel during shutdown.
    session: u64,
    scheme: String,
    host: String,
    port: u16,
    proxy: Option<String>,
}

impl PoolKey {
    fn new(scheme: &str, host: &str, port: u16, proxy: Option<&Url>) -> Self {
        Self {
            session: session::current_id(),
            scheme: scheme.to_ascii_lowercase(),
            host: bare_host(host).to_ascii_lowercase(),
            port,
            // Keep the full URL, including the proxy identity, out of diagnostics.
            proxy: proxy.map(Url::to_string),
        }
    }

    fn uses_tls(&self) -> bool {
        self.scheme == "https"
            || self
                .proxy
                .as_deref()
                .is_some_and(|url| url.starts_with("https://"))
    }

    fn authority(&self) -> String {
        match (self.scheme.as_str(), self.port) {
            ("http", 80) | ("https", 443) if self.host.contains(':') => format!("[{}]", self.host),
            ("http", 80) | ("https", 443) => self.host.clone(),
            _ => format_host_port(&self.host, self.port),
        }
    }

    fn prepare(&self, request: &mut Request<OutgoingBody>, h2: bool) -> Result<(), String> {
        let path = request
            .uri()
            .path_and_query()
            .cloned()
            .unwrap_or_else(|| http::uri::PathAndQuery::from_static("/"));
        if h2 {
            *request.uri_mut() = http::Uri::builder()
                .scheme(self.scheme.as_str())
                .authority(self.authority())
                .path_and_query(path)
                .build()
                .map_err(|e| format!("无效的上游 HTTP/2 URI: {e}"))?;
            *request.version_mut() = http::Version::HTTP_2;
            request.headers_mut().remove(http::header::HOST);
            request
                .headers_mut()
                .remove(http::header::TRANSFER_ENCODING);
        } else {
            *request.uri_mut() = http::Uri::builder()
                .path_and_query(path)
                .build()
                .map_err(|e| format!("无效的上游 HTTP/1 请求目标: {e}"))?;
            *request.version_mut() = http::Version::HTTP_11;
            // Hyper treats unknown-length GET/HEAD bodies as empty unless the
            // HTTP/1.1 framing is explicit. Never carry that framing into HTTP/2.
            if matches!(*request.method(), http::Method::GET | http::Method::HEAD)
                && !request.body().is_end_stream()
                && request.body().size_hint().exact().is_none()
                && !request.headers().contains_key(http::header::CONTENT_LENGTH)
            {
                request.headers_mut().insert(
                    http::header::TRANSFER_ENCODING,
                    http::HeaderValue::from_static("chunked"),
                );
            }
            if !request.headers().contains_key(http::header::HOST) {
                request.headers_mut().insert(
                    http::header::HOST,
                    http::HeaderValue::from_str(&self.authority())
                        .map_err(|e| format!("无效的 Host: {e}"))?,
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct PooledH2 {
    sender: http2::SendRequest<OutgoingBody>,
    server_ip: String,
    identity: Arc<()>,
}

struct PooledH1 {
    sender: http1::SendRequest<OutgoingBody>,
    server_ip: String,
    idle_since: Instant,
}

enum Connection {
    H1(PooledH1),
    H2(PooledH2),
}

#[derive(Default)]
struct Origin {
    h2: Option<PooledH2>,
    h1: VecDeque<PooledH1>,
    alpn: Option<(bool, Instant)>,
    warn_after: Option<Instant>,
}

impl Origin {
    fn prune(&mut self, now: Instant) {
        self.h1
            .retain(|c| now.duration_since(c.idle_since) < H1_IDLE_TTL && !c.sender.is_closed());
        if self.h2.as_ref().is_some_and(|c| c.sender.is_closed()) {
            self.h2 = None;
        }
        if self.alpn.is_some_and(|(_, deadline)| deadline <= now) {
            self.alpn = None;
        }
        if self.warn_after.is_some_and(|deadline| deadline <= now) {
            self.warn_after = None;
        }
    }

    fn checkout(&mut self, allow_h2: bool) -> Option<Connection> {
        if allow_h2
            && let Some(h2) = &self.h2
            && h2.sender.is_ready()
        {
            return Some(Connection::H2(h2.clone()));
        }
        let idx = self.h1.iter().position(|c| c.sender.is_ready())?;
        self.h1.remove(idx).map(Connection::H1)
    }
}

struct PoolCache {
    tls: TlsProfiles,
    // Each route has its own generation. Arc identity survives unrelated
    // settings changes and cannot be reused while an old worker holds it.
    // None reserves a slot for an in-flight dial before its first check-in.
    entries: HashMap<Arc<PoolKey>, Option<Origin>>,
    sweep: VecDeque<Arc<PoolKey>>,
}

impl PoolCache {
    fn acquire(&mut self, key: PoolKey) -> Arc<PoolKey> {
        if let Some((existing, _)) = self.entries.get_key_value(&key) {
            return Arc::clone(existing);
        }
        let now = Instant::now();
        // Bound the work per insertion independently of the number of origins.
        for _ in 0..self.sweep.len().min(4) {
            let Some(candidate) = self.sweep.pop_front() else {
                break;
            };
            if let Some(slot) = self.entries.get_mut(&candidate) {
                let empty = slot.as_mut().is_none_or(|origin| {
                    origin.prune(now);
                    origin.h1.is_empty()
                        && origin.h2.is_none()
                        && origin.alpn.is_none()
                        && origin.warn_after.is_none()
                });
                // The map and sweep queue own one reference each. An in-flight
                // response can still return a sender to an otherwise empty slot.
                if empty && Arc::strong_count(&candidate) == 2 {
                    self.entries.remove(&candidate);
                } else {
                    self.sweep.push_back(candidate);
                }
            }
        }
        if self.entries.len() >= MAX_ORIGINS
            && let Some(old) = self.sweep.pop_front()
        {
            self.entries.remove(&old);
        }
        let key = Arc::new(key);
        self.sweep.push_back(key.clone());
        self.entries.insert(key.clone(), None);
        key
    }

    fn slot(&mut self, key: &Arc<PoolKey>) -> Option<&mut Option<Origin>> {
        // A route can change and change back before the original reply finishes.
        // Matching URL/session properties alone must never admit that late reply.
        match self.entries.entry(key.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) if Arc::ptr_eq(entry.key(), key) => {
                Some(entry.into_mut())
            }
            _ => None,
        }
    }

    fn get(&mut self, key: &Arc<PoolKey>) -> Option<&mut Origin> {
        let origin = self.slot(key)?.as_mut()?;
        origin.prune(Instant::now());
        Some(origin)
    }

    fn put(&mut self, key: &Arc<PoolKey>) -> Option<&mut Origin> {
        let origin = self.slot(key)?.get_or_insert_default();
        origin.prune(Instant::now());
        Some(origin)
    }

    fn return_h1(&mut self, key: &Arc<PoolKey>, mut conn: PooledH1) {
        if conn.sender.is_ready()
            && let Some(origin) = self.put(key)
        {
            if origin.h1.len() >= MAX_IDLE_H1_PER_ORIGIN {
                origin.h1.pop_front();
            }
            conn.idle_since = Instant::now();
            origin.h1.push_back(conn);
        }
    }

    fn remove_h2(&mut self, key: &Arc<PoolKey>, identity: &Arc<()>) {
        if let Some(Some(origin)) = self.slot(key)
            && origin
                .h2
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(identity, &c.identity))
        {
            origin.h2 = None;
        }
    }
}

/// One bounded set of origins holds HTTP/1.1, HTTP/2 and ALPN state.
pub struct UpstreamPool {
    cache: Arc<Mutex<PoolCache>>,
}

impl Default for UpstreamPool {
    fn default() -> Self {
        Self::from_profiles(TlsProfiles::default())
    }
}

impl UpstreamPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Explicit trust anchors apply only to this pool, never to other pools or the OS.
    pub fn with_extra_roots(roots: Vec<CertificateDer<'static>>) -> Result<Self, String> {
        let mut store = trust::roots(true, "")?;
        for cert in roots {
            store
                .add(cert)
                .map_err(|e| format!("无效的上游根证书: {e}"))?;
        }
        Ok(Self::from_profiles(TlsProfiles::from_store(store)?))
    }

    pub(super) fn from_profiles(tls: TlsProfiles) -> Self {
        Self {
            cache: Arc::new(Mutex::new(PoolCache {
                tls,
                entries: HashMap::new(),
                sweep: VecDeque::new(),
            })),
        }
    }

    fn profiles(&self) -> TlsProfiles {
        self.cache.lock().tls.clone()
    }

    pub fn clear(&self) {
        self.reset(None)
    }

    // Rotate connectors (including rustls resumption state), ALPN and cached
    // connections under the same lock. Late workers cannot reinsert old entries.
    pub(super) fn reset(&self, tls: Option<TlsProfiles>) {
        let mut cache = self.cache.lock();
        if let Some(tls) = tls {
            cache.tls = tls;
        }
        cache.entries.clear();
        cache.sweep.clear();
    }

    /// Apply a successfully persisted settings change without interrupting
    /// in-flight transfers or evicting senders whose route and trust are intact.
    pub(super) fn reconfigure(
        &self,
        old: &ActiveSettings,
        new: &ActiveSettings,
        self_port: u16,
        tls: Option<TlsProfiles>,
    ) {
        let routes_changed = old.upstream != new.upstream
            || (new.upstream.is_some()
                && old.settings.upstream.bypass != new.settings.upstream.bypass);
        let a = &old.settings.ssl;
        let b = &new.settings.ssl;
        let decrypt_changed = a.mode != b.mode || a.exclude != b.exclude || a.include != b.include;
        let trust_changed = tls.is_some();
        if !routes_changed && !decrypt_changed && !trust_changed {
            return;
        }

        let mut cache = self.cache.lock();
        if let Some(tls) = tls {
            cache.tls = tls;
        }
        let PoolCache { entries, sweep, .. } = &mut *cache;
        entries.retain(|key, _| {
            if trust_changed && key.uses_tls() {
                return false;
            }
            if decrypt_changed
                && key.scheme == "https"
                && old.should_decrypt(&key.host) != new.should_decrypt(&key.host)
            {
                return false;
            }
            if routes_changed {
                let next = new.upstream_for(&key.host, self_port);
                // A paused request can still dial using a preceding snapshot.
                // Never treat its cached route as current merely because the
                // user happened to select that same proxy again.
                return old.upstream_for(&key.host, self_port) == next
                    && key.proxy.as_deref() == next.map(Url::as_str);
            }
            true
        });
        sweep.retain(|key| entries.contains_key(key));
    }

    pub(super) async fn dial_tcp(
        &self,
        host: &str,
        port: u16,
        upstream: Option<&Url>,
    ) -> Result<(UpstreamStream, String), String> {
        let profiles = self.profiles();
        dial_with_tls(host, port, upstream, &profiles, &mut DialTiming::default()).await
    }

    fn key(&self, scheme: &str, host: &str, port: u16, proxy: Option<&Url>) -> Arc<PoolKey> {
        let key = PoolKey::new(scheme, host, port, proxy);
        self.cache.lock().acquire(key)
    }

    /// Rate-limit only diagnostics. A failed probe never becomes a cached
    /// protocol decision or prevents a new verified handshake.
    pub(super) fn should_warn_probe(&self, host: &str, port: u16, proxy: Option<&Url>) -> bool {
        let key = self.key("https", host, port, proxy);
        let mut cache = self.cache.lock();
        let Some(origin) = cache.put(&key) else {
            return false;
        };
        let now = Instant::now();
        if origin.warn_after.is_some_and(|deadline| deadline > now) {
            return false;
        }
        origin.warn_after = Some(now + Duration::from_secs(30));
        true
    }

    pub async fn probe_https_alpn(
        &self,
        host: &str,
        port: u16,
        upstream_proxy: Option<&Url>,
        client_offers_h2: bool,
    ) -> Result<bool, String> {
        if !client_offers_h2 {
            return Ok(false);
        }
        let key = self.key("https", host, port, upstream_proxy);
        if let Some(origin) = self.cache.lock().get(&key) {
            if origin.h2.is_some() {
                return Ok(true);
            }
            if let Some((negotiated, _)) = origin.alpn {
                return Ok(negotiated);
            }
        }
        let conn = tokio::time::timeout(
            ALPN_PROBE_TIMEOUT,
            self.connect(
                &key,
                upstream_proxy,
                true,
                false,
                &mut DialTiming::default(),
            ),
        )
        .await
        .map_err(|_| "探测上游 TLS ALPN 超时".to_owned())??;
        match conn {
            Connection::H2(_) => Ok(true),
            Connection::H1(h1) => {
                self.cache.lock().return_h1(&key, h1);
                Ok(false)
            }
        }
    }

    async fn connect(
        &self,
        key: &Arc<PoolKey>,
        proxy: Option<&Url>,
        offer_h2: bool,
        upgrade: bool,
        dial: &mut DialTiming,
    ) -> Result<Connection, String> {
        let profiles = self.profiles();
        let (tcp, server_ip) = dial_with_tls(&key.host, key.port, proxy, &profiles, dial).await?;
        if proxy.is_some() {
            dial.proxy = Some(Instant::now());
        }
        let stream = if key.scheme == "https" {
            let tls = connect_tls(&profiles, &key.host, offer_h2, tcp).await?;
            dial.tls = Some(Instant::now());
            if tls.get_ref().1.alpn_protocol() == Some(b"h2") {
                let (sender, conn) = http2::handshake(session::SessionExecutor, TokioIo::new(tls))
                    .await
                    .map_err(|e| format!("上游 HTTP/2 握手失败: {e}"))?;
                let identity = Arc::new(());
                let item = PooledH2 {
                    sender,
                    server_ip,
                    identity: identity.clone(),
                };
                if let Some(origin) = self.cache.lock().put(key) {
                    origin.h2 = Some(item.clone());
                    origin.alpn = Some((true, Instant::now() + ALPN_CACHE_TTL));
                }
                let cache = Arc::downgrade(&self.cache);
                let key = key.clone();
                session::spawn(async move {
                    let _ = conn.await;
                    if let Some(cache) = cache.upgrade() {
                        cache.lock().remove_h2(&key, &identity);
                    }
                });
                return Ok(Connection::H2(item));
            }
            Either::Right(Box::new(tls))
        } else {
            Either::Left(tcp)
        };
        let (mut sender, conn) = http1::Builder::new()
            .preserve_header_case(true)
            .handshake(TokioIo::new(stream))
            .await
            .map_err(|e| format!("上游 HTTP/1 握手失败: {e}"))?;
        session::spawn(async move {
            if upgrade {
                let _ = conn.with_upgrades().await;
            } else {
                let _ = conn.await;
            }
        });
        sender
            .ready()
            .await
            .map_err(|e| format!("上游 HTTP/1 连接未就绪: {e}"))?;
        if offer_h2 && let Some(origin) = self.cache.lock().put(key) {
            origin.alpn = Some((false, Instant::now() + ALPN_CACHE_TTL));
        }
        Ok(Connection::H1(PooledH1 {
            sender,
            server_ip,
            idle_since: Instant::now(),
        }))
    }

    fn recycle_h1(&self, key: Arc<PoolKey>, mut item: PooledH1) {
        if item.sender.is_ready() {
            self.cache.lock().return_h1(&key, item);
        } else if !item.sender.is_closed() {
            // Response headers can precede the last body byte by minutes. Never queue a busy sender.
            let cache = Arc::downgrade(&self.cache);
            session::spawn(async move {
                if let Ok(Ok(())) = tokio::time::timeout(H1_IDLE_TTL, item.sender.ready()).await
                    && let Some(cache) = cache.upgrade()
                {
                    cache.lock().return_h1(&key, item);
                }
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_request(
        &self,
        scheme: &str,
        host: &str,
        port: u16,
        upstream_proxy: Option<&Url>,
        allow_h2: bool,
        with_upgrade: bool,
        req_builder: http::request::Builder,
        body_bytes: &[u8],
    ) -> Result<(Response<Incoming>, String), String> {
        let body = Full::new(Bytes::copy_from_slice(body_bytes))
            .map_err(|never| match never {})
            .boxed();
        let req = req_builder
            .body(body)
            .map_err(|e| format!("构造上游请求失败: {e}"))?;
        self.send(
            PoolKey::new(scheme, host, port, upstream_proxy),
            upstream_proxy,
            allow_h2,
            with_upgrade,
            req,
            true,
        )
        .await
    }

    /// The stream is consumed exactly once, even if a cached connection becomes stale.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_stream_request(
        &self,
        scheme: &str,
        host: &str,
        port: u16,
        upstream_proxy: Option<&Url>,
        allow_h2: bool,
        with_upgrade: bool,
        req_builder: http::request::Builder,
        body: OutgoingBody,
    ) -> Result<(Response<Incoming>, String), String> {
        let req = req_builder
            .body(body)
            .map_err(|e| format!("构造上游请求失败: {e}"))?;
        self.send(
            PoolKey::new(scheme, host, port, upstream_proxy),
            upstream_proxy,
            allow_h2,
            with_upgrade,
            req,
            false,
        )
        .await
    }

    async fn send(
        &self,
        key: PoolKey,
        proxy: Option<&Url>,
        allow_h2: bool,
        upgrade: bool,
        mut req: Request<OutgoingBody>,
        retry_unsent: bool,
    ) -> Result<(Response<Incoming>, String), String> {
        if !matches!(key.scheme.as_str(), "http" | "https") {
            return Err("不支持的上游协议".into());
        }
        let offer_h2 = key.scheme == "https" && allow_h2 && !upgrade;
        // Observe the last upload frame handed to hyper without reading ahead.
        // Header-only requests are submitted at dispatch. A server can answer
        // before the end of an upload, so clamp that boundary to the headers.
        let last_upload = if req.body().is_end_stream() {
            None
        } else {
            let stamp = Arc::new(Mutex::new(None));
            req = req.map(|body| {
                TimedUpload {
                    body,
                    last_frame: stamp.clone(),
                }
                .boxed()
            });
            Some(stamp)
        };
        let (key, mut cached) = if upgrade {
            (Arc::new(key), None)
        } else {
            let mut cache = self.cache.lock();
            let key = cache.acquire(key);
            let cached = cache.get(&key).and_then(|origin| origin.checkout(offer_h2));
            (key, cached)
        };
        loop {
            let reused = cached.is_some();
            let mut dial = DialTiming::default();
            let connecting = (!reused).then(Instant::now);
            let mut conn = match cached.take() {
                Some(conn) => conn,
                None => {
                    self.connect(&key, proxy, offer_h2, upgrade, &mut dial)
                        .await?
                }
            };
            key.prepare(&mut req, matches!(conn, Connection::H2(_)))?;
            let ready = Instant::now();
            let result = match &mut conn {
                Connection::H1(h1) => h1.sender.try_send_request(req).await,
                Connection::H2(h2) => h2.sender.try_send_request(req).await,
            };
            match result {
                Ok(mut resp) => {
                    let headers = Instant::now();
                    let sent = last_upload
                        .as_ref()
                        .and_then(|s| *s.lock())
                        .unwrap_or(ready);
                    let version = match resp.version() {
                        http::Version::HTTP_10 => Some(UpstreamVersion::Http10),
                        http::Version::HTTP_11 => Some(UpstreamVersion::Http11),
                        http::Version::HTTP_2 => Some(UpstreamVersion::Http2),
                        _ => None,
                    };
                    resp.extensions_mut().insert(ExchangeTiming {
                        connecting,
                        dial,
                        version,
                        ready,
                        sent,
                        headers,
                        first_body: None,
                    });
                    let server_ip = match conn {
                        Connection::H1(h1) if !upgrade => {
                            let ip = h1.server_ip.clone();
                            self.recycle_h1(key, h1);
                            ip
                        }
                        Connection::H1(h1) => h1.server_ip,
                        Connection::H2(h2) => h2.server_ip,
                    };
                    return Ok((resp, server_ip));
                }
                Err(mut err) => {
                    if let Connection::H2(h2) = &conn
                        && h2.sender.is_closed()
                    {
                        self.cache.lock().remove_h2(&key, &h2.identity);
                    }
                    // Hyper only returns the original request before serialization. An unknown
                    // outcome (including a response lost after a POST) is never replayed.
                    if reused
                        && retry_unsent
                        && let Some(unsent) = err.take_message()
                    {
                        req = unsent;
                        continue;
                    }
                    return Err(format!("发送上游请求失败: {}", err.error()));
                }
            }
        }
    }
}

fn bare_host(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

async fn connect_tls<S: AsyncRead + AsyncWrite + Unpin>(
    tls: &TlsProfiles,
    host: &str,
    allow_h2: bool,
    stream: S,
) -> Result<tokio_rustls::client::TlsStream<S>, String> {
    let name = ServerName::try_from(bare_host(host).to_owned())
        .map_err(|_| format!("无效的服务器名称: {host}"))?;
    tokio::time::timeout(
        TLS_HANDSHAKE_TIMEOUT,
        tls.connector(allow_h2).connect(name, stream),
    )
    .await
    .map_err(|_| "上游 TLS 握手超时".to_owned())?
    .map_err(|e| format!("上游 TLS 握手失败: {e}"))
}

pub type UpstreamStream = Either<TcpStream, Box<tokio_rustls::client::TlsStream<TcpStream>>>;

/// HTTP CONNECT runs inside a verified TLS stream for HTTPS proxies.
pub async fn dial_tcp(
    target_host: &str,
    target_port: u16,
    upstream: Option<&Url>,
) -> Result<(UpstreamStream, String), String> {
    dial_with_tls(
        target_host,
        target_port,
        upstream,
        &TlsProfiles::default(),
        &mut DialTiming::default(),
    )
    .await
}

/// Use Tokio's resolver and the original address order, under the same single
/// timeout as TcpStream::connect(host). Numeric addresses skip name resolution.
async fn connect_endpoint(addr: &str, dial: &mut DialTiming) -> std::io::Result<TcpStream> {
    let stream = if let Ok(socket) = addr.parse::<std::net::SocketAddr>() {
        TcpStream::connect(socket).await?
    } else {
        let addresses: Vec<_> = tokio::net::lookup_host(addr).await?.collect();
        dial.resolved = Some(Instant::now());
        TcpStream::connect(addresses.as_slice()).await?
    };
    dial.tcp = Some(Instant::now());
    Ok(stream)
}

async fn dial_with_tls(
    target_host: &str,
    target_port: u16,
    upstream: Option<&Url>,
    tls: &TlsProfiles,
    dial: &mut DialTiming,
) -> Result<(UpstreamStream, String), String> {
    let target_host = bare_host(target_host);
    let Some(proxy) = upstream else {
        let addr = format_host_port(target_host, target_port);
        let stream = tokio::time::timeout(TCP_CONNECT_TIMEOUT, connect_endpoint(&addr, dial))
            .await
            .map_err(|_| format!("连接 {addr} 超时"))?
            .map_err(|e| format!("连接 {addr} 失败: {e}"))?;
        let _ = stream.set_nodelay(true);
        let ip = stream
            .peer_addr()
            .map(|a| a.ip().to_string())
            .unwrap_or_default();
        return Ok((Either::Left(stream), ip));
    };
    tokio::time::timeout(TCP_CONNECT_TIMEOUT + TLS_HANDSHAKE_TIMEOUT, async {
        match proxy.scheme() {
            "socks5" | "socks5h" => dial_via_socks5(proxy, target_host, target_port, dial)
                .await
                .map(|(s, ip)| (Either::Left(s), ip)),
            "http" | "https" => {
                dial_via_http_connect(proxy, target_host, target_port, tls, dial).await
            }
            other => Err(format!("不支持的上游代理协议: {other}")),
        }
    })
    .await
    .map_err(|_| "上游代理握手超时".to_owned())?
}

async fn dial_via_http_connect(
    proxy_url: &Url,
    target_host: &str,
    target_port: u16,
    tls: &TlsProfiles,
    dial: &mut DialTiming,
) -> Result<(UpstreamStream, String), String> {
    let proxy_host = proxy_url
        .host_str()
        .ok_or_else(|| "上游代理缺少主机名".to_owned())?;
    let proxy_port = proxy_url.port_or_known_default().unwrap_or(8080);
    let proxy_addr = format_host_port(proxy_host, proxy_port);

    let stream = tokio::time::timeout(TCP_CONNECT_TIMEOUT, connect_endpoint(&proxy_addr, dial))
        .await
        .map_err(|_| format!("连接上游代理 {proxy_addr} 超时"))?
        .map_err(|e| format!("连接上游代理 {proxy_addr} 失败: {e}"))?;
    let _ = stream.set_nodelay(true);
    let ip = stream
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_default();

    let mut stream = if proxy_url.scheme() == "https" {
        Either::Right(Box::new(connect_tls(tls, proxy_host, false, stream).await?))
    } else {
        Either::Left(stream)
    };
    let authority = format_host_port(target_host, target_port);
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if !proxy_url.username().is_empty() || proxy_url.password().is_some() {
        let user = proxy_url.username();
        let pass = proxy_url.password().unwrap_or("");
        let auth = B64.encode(format!("{user}:{pass}"));
        req.push_str(&format!("Proxy-Authorization: Basic {auth}\r\n"));
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("发送上游 CONNECT 失败: {e}"))?;

    let mut resp_buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while resp_buf.len() < 16384 {
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|e| format!("读取上游 CONNECT 响应失败: {e}"))?;
        if n == 0 {
            return Err("上游代理提前断开连接".into());
        }
        resp_buf.push(byte[0]);
        if resp_buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !resp_buf.ends_with(b"\r\n\r\n") {
        return Err("上游 CONNECT 响应头过长".into());
    }
    let header_str = String::from_utf8_lossy(&resp_buf);
    let status_line = header_str.lines().next().unwrap_or("");
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if !(200..300).contains(&code) {
        return Err(format!("上游代理拒绝 CONNECT: {status_line}"));
    }
    Ok((stream, ip))
}

async fn dial_via_socks5(
    proxy_url: &Url,
    target_host: &str,
    target_port: u16,
    dial: &mut DialTiming,
) -> Result<(TcpStream, String), String> {
    let proxy_host = proxy_url
        .host_str()
        .ok_or_else(|| "SOCKS5 上游代理缺少主机名".to_owned())?;
    let proxy_port = proxy_url.port_or_known_default().unwrap_or(1080);
    let proxy_addr = format_host_port(proxy_host, proxy_port);

    let mut stream = tokio::time::timeout(TCP_CONNECT_TIMEOUT, connect_endpoint(&proxy_addr, dial))
        .await
        .map_err(|_| format!("连接 SOCKS5 代理 {proxy_addr} 超时"))?
        .map_err(|e| format!("连接 SOCKS5 代理 {proxy_addr} 失败: {e}"))?;
    let _ = stream.set_nodelay(true);
    let ip = stream
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_default();

    let has_auth = !proxy_url.username().is_empty() || proxy_url.password().is_some();
    if has_auth {
        stream
            .write_all(&[0x05, 0x02, 0x00, 0x02])
            .await
            .map_err(|e| format!("SOCKS5 握手发送失败: {e}"))?;
    } else {
        stream
            .write_all(&[0x05, 0x01, 0x00])
            .await
            .map_err(|e| format!("SOCKS5 握手发送失败: {e}"))?;
    }

    let mut method_resp = [0u8; 2];
    stream
        .read_exact(&mut method_resp)
        .await
        .map_err(|e| format!("SOCKS5 握手读取失败: {e}"))?;
    if method_resp[0] != 0x05 {
        return Err("上游代理不是有效的 SOCKS5 服务".into());
    }
    if method_resp[1] == 0x02 {
        let user = proxy_url.username().as_bytes();
        let pass = proxy_url.password().unwrap_or("").as_bytes();
        if user.len() > 255 || pass.len() > 255 {
            return Err("SOCKS5 用户名或密码过长".into());
        }
        let mut auth = Vec::with_capacity(3 + user.len() + pass.len());
        auth.push(0x01);
        auth.push(user.len() as u8);
        auth.extend_from_slice(user);
        auth.push(pass.len() as u8);
        auth.extend_from_slice(pass);
        stream
            .write_all(&auth)
            .await
            .map_err(|e| format!("SOCKS5 鉴权发送失败: {e}"))?;
        let mut auth_resp = [0u8; 2];
        stream
            .read_exact(&mut auth_resp)
            .await
            .map_err(|e| format!("SOCKS5 鉴权响应失败: {e}"))?;
        if auth_resp[1] != 0x00 {
            return Err("SOCKS5 代理鉴权失败".into());
        }
    } else if method_resp[1] != 0x00 {
        return Err("SOCKS5 代理不支持可用的认证方式".into());
    }

    let mut req = vec![0x05, 0x01, 0x00];
    if let Ok(ip_addr) = target_host.parse::<std::net::IpAddr>() {
        match ip_addr {
            std::net::IpAddr::V4(v4) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            std::net::IpAddr::V6(v6) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let host_bytes = target_host.as_bytes();
        if host_bytes.len() > 255 {
            return Err("目标主机名过长".into());
        }
        req.push(0x03);
        req.push(host_bytes.len() as u8);
        req.extend_from_slice(host_bytes);
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|e| format!("SOCKS5 CONNECT 发送失败: {e}"))?;

    let mut hdr = [0u8; 4];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|e| format!("SOCKS5 CONNECT 响应失败: {e}"))?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(format!("SOCKS5 连接目标失败 (code={})", hdr[1]));
    }
    match hdr[3] {
        0x01 => {
            let mut skip = [0u8; 6];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| e.to_string())?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|e| e.to_string())?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| e.to_string())?;
        }
        0x04 => {
            let mut skip = [0u8; 18];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| e.to_string())?;
        }
        _ => {}
    }

    Ok((stream, ip))
}

pub fn format_host_port(host: &str, port: u16) -> String {
    let clean = bare_host(host);
    if clean.contains(':') {
        format!("[{clean}]:{port}")
    } else {
        format!("{clean}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper_util::rt::TokioExecutor;
    use rustls::ServerConfig;
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use tokio::net::TcpListener;
    use tokio::time::timeout;
    use tokio_rustls::TlsAcceptor;

    #[test]
    fn phase_offsets_split_dns_and_partition_connection_without_rounding_drift() {
        let start = Instant::now();
        let at = |us| start + Duration::from_micros(us);
        let exchange = ExchangeTiming {
            connecting: Some(at(1_540)),
            dial: DialTiming {
                resolved: Some(at(2_200)),
                tcp: Some(at(2_800)),
                proxy: Some(at(6_400)),
                tls: Some(at(9_100)),
            },
            version: Some(UpstreamVersion::Http2),
            ready: at(10_100),
            sent: at(12_400),
            headers: at(24_060),
            first_body: Some(at(29_200)),
        };
        let phases = exchange.phases(start, 34);
        assert_eq!(
            serde_json::to_value(phases).unwrap(),
            serde_json::json!({
                "blocked":1, "dns":1, "connect":8, "tcp":0, "proxy":4, "ssl":3,
                "send":2, "wait":12, "receive":10, "reused":false,
                "upstreamVersion":"HTTP/2", "firstBody":29
            })
        );
        let reused = ExchangeTiming {
            connecting: None,
            dial: DialTiming::default(),
            first_body: None,
            ..exchange
        }
        .phases(start, 24);
        assert_eq!(reused.reused, Some(true));
        assert_eq!(reused.blocked, 10);
        assert_eq!(reused.connect, None);
        assert_eq!(reused.first_body, None);
    }

    #[tokio::test]
    async fn local_resolution_is_only_recorded_for_hostnames() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        for (endpoint, resolved) in [
            (address.to_string(), false),
            (format!("localhost:{}", address.port()), true),
        ] {
            let mut dial = DialTiming::default();
            let socket = timeout(TCP_CONNECT_TIMEOUT, connect_endpoint(&endpoint, &mut dial))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(socket.peer_addr().unwrap(), address);
            assert_eq!(dial.resolved.is_some(), resolved);
            assert!(dial.tcp.is_some());
            assert!(dial.resolved <= dial.tcp);
        }
    }

    fn test_server() -> (TlsAcceptor, CertificateDer<'static>) {
        test_server_with_alpn(vec![b"h2".to_vec(), b"http/1.1".to_vec()])
    }

    fn test_server_with_alpn(alpn: Vec<Vec<u8>>) -> (TlsAcceptor, CertificateDer<'static>) {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::default();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::OrganizationName, "Temporary test CA");
        let ca = params.self_signed(&ca_key).unwrap();
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["origin.test".into(), "127.0.0.1".into()])
            .unwrap()
            .signed_by(&leaf_key, &ca, &ca_key)
            .unwrap();
        let key = PrivatePkcs8KeyDer::from(leaf_key.serialize_der());
        let mut cfg =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![leaf.der().clone()], key.into())
                .unwrap();
        cfg.alpn_protocols = alpn;
        (TlsAcceptor::from(Arc::new(cfg)), ca.der().clone())
    }

    async fn test_handshake(
        connector: TlsConnector,
        acceptor: &TlsAcceptor,
        name: &'static str,
    ) -> std::io::Result<Option<Vec<u8>>> {
        let (client, server) = tokio::io::duplex(16384);
        let (client, _) = tokio::join!(
            connector.connect(ServerName::try_from(name).unwrap(), client),
            acceptor.accept(server),
        );
        Ok(client?.get_ref().1.alpn_protocol().map(<[u8]>::to_vec))
    }

    #[tokio::test]
    async fn saved_ca_is_scoped_persistent_and_revocable_without_a_restart() {
        use crate::CaptureService;
        use crate::settings::SNIFF_SETTINGS_FILE;
        use mercury_core::Context;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let service = CaptureService::isolated(ctx.clone());
        let pool = &service.proxy.upstream_pool;
        let (server, root) = test_server();
        let pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            B64.encode(root)
        );
        let old_settings = json!({"ssl":{"exclude":["legacy.test"]}});
        service
            .dispatch("SaveSniffSettings", std::slice::from_ref(&old_settings))
            .await
            .unwrap();
        assert!(service.proxy.settings().ssl.upstream_ca_pem.is_empty());
        assert!(
            test_handshake(pool.profiles().connector(false), &server, "origin.test")
                .await
                .is_err()
        );

        let mut settings = old_settings.clone();
        settings["ssl"]["upstreamCaPem"] = json!(pem);
        service
            .dispatch("SaveSniffSettings", std::slice::from_ref(&settings))
            .await
            .unwrap();
        for h2 in [false, true] {
            let connector = pool.profiles().connector(h2);
            assert!(
                test_handshake(connector.clone(), &server, "origin.test")
                    .await
                    .is_ok()
            );
            assert!(
                test_handshake(connector, &server, "wrong.test")
                    .await
                    .is_err()
            );
        }
        let saved_path = dir.path().join(SNIFF_SETTINGS_FILE);
        let saved = std::fs::read(&saved_path).unwrap();
        let trusted = pool.profiles();
        settings["ssl"]["upstreamCaPem"] = json!(format!(
            "{pem}-----BEGIN PRIVATE KEY-----\ninvalid\n-----END PRIVATE KEY-----"
        ));
        assert!(
            service
                .dispatch("SaveSniffSettings", &[settings])
                .await
                .is_err()
        );
        assert_eq!(saved, std::fs::read(&saved_path).unwrap());
        assert!(Arc::ptr_eq(&trusted.h1, &pool.profiles().h1));
        let reloaded = CaptureService::isolated(ctx);
        assert_eq!(reloaded.proxy.settings().ssl.exclude, ["legacy.test"]);
        assert!(
            test_handshake(
                reloaded.proxy.upstream_pool.profiles().connector(true),
                &server,
                "origin.test"
            )
            .await
            .is_ok()
        );

        let key = pool.key("https", "origin.test", 443, None);
        pool.cache.lock().put(&key).unwrap().alpn = Some((true, Instant::now() + ALPN_CACHE_TTL));
        service
            .dispatch("SaveSniffSettings", &[old_settings])
            .await
            .unwrap();
        assert!(pool.cache.lock().entries.is_empty());
        assert!(pool.cache.lock().put(&key).is_none());
        assert!(!Arc::ptr_eq(&trusted.h1, &pool.profiles().h1));
        assert!(
            test_handshake(pool.profiles().connector(true), &server, "origin.test")
                .await
                .is_err()
        );
    }

    #[test]
    fn a_host_update_cannot_restore_a_concurrently_removed_ca() {
        use crate::proxy::CaptureManager;
        use crate::settings::{SniffSettings, load_settings};
        use mercury_core::Context;

        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let proxy = CaptureManager::isolated(ctx.clone());
        let (_, root) = test_server();
        let mut settings = SniffSettings::default();
        settings.ssl.upstream_ca_pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----",
            B64.encode(root)
        );
        proxy.save_settings(settings).unwrap();

        let (inside, wait) = std::sync::mpsc::channel();
        let (resume, paused) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let updating = proxy.clone();
            let clearing = scope.spawn(move || {
                updating.update_settings(|| {
                    let mut current = updating.settings();
                    current.ssl.upstream_ca_pem.clear();
                    inside.send(()).unwrap();
                    paused.recv_timeout(Duration::from_secs(3)).unwrap();
                    current
                })
            });
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(proxy.settings_writer.try_lock().is_none());
            let (attempt, ready) = std::sync::mpsc::channel();
            let host_writer = proxy.clone();
            let bypass = scope.spawn(move || {
                attempt.send(()).unwrap();
                host_writer.bypass_host("internal.test")
            });
            ready.recv_timeout(Duration::from_secs(3)).unwrap();
            resume.send(()).unwrap();
            clearing.join().unwrap().unwrap();
            bypass.join().unwrap().unwrap();
        });
        for settings in [proxy.settings(), load_settings(&ctx).unwrap().settings] {
            assert!(settings.ssl.upstream_ca_pem.is_empty());
            assert!(!settings.ssl.decrypts("internal.test"));
        }
    }

    #[test]
    fn rule_changes_preserve_profiles_and_the_existing_alpn_cache() {
        let dir = tempfile::tempdir().unwrap();
        let mgr =
            crate::proxy::CaptureManager::isolated(mercury_core::Context::new(dir.path().into()));
        let pool = &mgr.upstream_pool;
        let profiles = pool.profiles();
        let key = pool.key("https", "origin.test", 443, None);
        pool.cache.lock().put(&key).unwrap().alpn = Some((true, Instant::now() + ALPN_CACHE_TTL));
        assert!(pool.should_warn_probe("origin.test", 443, None));
        let mut settings = mgr.settings();
        settings.rules_enabled = !settings.rules_enabled;
        mgr.save_settings(settings).unwrap();
        assert!(Arc::ptr_eq(&profiles.h1, &pool.profiles().h1));
        assert!(Arc::ptr_eq(&profiles.h2, &pool.profiles().h2));
        assert!(pool.cache.lock().get(&key).unwrap().alpn.unwrap().0);
        assert!(!pool.should_warn_probe("origin.test", 443, None));
        assert!(pool.should_warn_probe("other.test", 443, None));
        mgr.bypass_host("origin.test").unwrap();
        assert!(pool.cache.lock().put(&key).is_none());
        assert!(!pool.should_warn_probe("other.test", 443, None));
        assert!(Arc::ptr_eq(&profiles.h1, &pool.profiles().h1));
    }

    #[test]
    fn failed_settings_write_preserves_the_active_route_and_trust() {
        let dir = tempfile::tempdir().unwrap();
        let mgr =
            crate::proxy::CaptureManager::isolated(mercury_core::Context::new(dir.path().into()));
        let pool = &mgr.upstream_pool;
        let profiles = pool.profiles();
        assert!(pool.should_warn_probe("origin.test", 443, None));
        let mut settings = mgr.settings();
        settings.upstream.enabled = true;
        settings.upstream.url = "http://relay.test:3128".into();
        let (_, root) = test_server();
        settings.ssl.upstream_ca_pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            B64.encode(root)
        );
        // Refuse replacement at the persistence step, after successful validation.
        std::fs::create_dir(dir.path().join(crate::settings::SNIFF_SETTINGS_FILE)).unwrap();
        assert!(mgr.save_settings(settings).is_err());
        assert!(mgr.active_settings().upstream.is_none());
        assert!(mgr.settings().ssl.upstream_ca_pem.is_empty());
        assert!(Arc::ptr_eq(&profiles.h1, &pool.profiles().h1));
        assert!(!pool.should_warn_probe("origin.test", 443, None));
    }

    #[test]
    fn route_changes_keep_unaffected_origins_and_reject_late_returns_after_reverting() {
        use crate::settings::compile_settings;
        let mut config = crate::settings::SniffSettings::default();
        config.upstream.enabled = true;
        config.upstream.url = "http://profile-a@relay.test:3128".into();
        config.upstream.bypass = vec!["*.direct.test".into()];
        let initial = compile_settings(config.clone()).unwrap();
        let pool = UpstreamPool::with_extra_roots(vec![]).unwrap();
        let proxy = initial.upstream.as_ref();
        let affected = pool.key("https", "change.test", 443, proxy);
        let pending = pool.key("https", "pending.test", 443, proxy);
        for (host, via) in [
            ("change.test", proxy),
            ("keep.test", proxy),
            ("a.direct.test", None),
        ] {
            assert!(pool.should_warn_probe(host, 443, via));
        }
        let mut bypass = config.clone();
        bypass.upstream.bypass.push("CHANGE.test".into());
        let bypass = compile_settings(bypass).unwrap();
        pool.reconfigure(&initial, &bypass, 8888, None);
        assert!(pool.cache.lock().put(&affected).is_none());
        assert!(pool.cache.lock().put(&pending).is_some());
        assert!(!pool.should_warn_probe("keep.test", 443, proxy));
        assert!(!pool.should_warn_probe("a.direct.test", 443, None));
        let paused = pool.key("https", "change.test", 443, proxy);
        assert!(pool.should_warn_probe("change.test", 443, None));
        pool.reconfigure(&bypass, &initial, 8888, None);
        assert!(pool.should_warn_probe("change.test", 443, proxy));
        assert!(pool.cache.lock().put(&affected).is_none());
        assert!(pool.cache.lock().put(&paused).is_none());
        // A different account at the same endpoint is a different route.
        let keep = pool.key("https", "keep.test", 443, proxy);
        config.upstream.url = "http://profile-b@relay.test:3128".into();
        let changed = compile_settings(config).unwrap();
        pool.reconfigure(&initial, &changed, 8888, None);
        assert!(pool.cache.lock().put(&keep).is_none());
        assert!(!pool.should_warn_probe("a.direct.test", 443, None));
        let cache = pool.cache.lock();
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.sweep.len(), 1);
    }

    #[test]
    fn replacing_trust_invalidates_https_origins_and_https_proxies_only() {
        let dir = tempfile::tempdir().unwrap();
        let mgr =
            crate::proxy::CaptureManager::isolated(mercury_core::Context::new(dir.path().into()));
        let pool = &mgr.upstream_pool;
        let relay = Url::parse("https://relay.test:8443").unwrap();
        let direct = pool.key("http", "direct.test", 80, None);
        let tls_relay = pool.key("http", "relayed.test", 80, Some(&relay));
        let tls_origin = pool.key("https", "origin.test", 443, None);
        let pending = pool.key("https", "pending.test", 443, None);
        for key in [&direct, &tls_relay, &tls_origin] {
            pool.cache.lock().put(key).unwrap().warn_after = Some(Instant::now() + ALPN_CACHE_TTL);
        }
        let mut settings = mgr.settings();
        let (_, root) = test_server();
        settings.ssl.upstream_ca_pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            B64.encode(root)
        );
        mgr.save_settings(settings).unwrap();
        assert!(pool.cache.lock().get(&direct).unwrap().warn_after.is_some());
        assert!(pool.cache.lock().put(&tls_relay).is_none());
        assert!(pool.cache.lock().put(&pending).is_none());
        assert!(pool.should_warn_probe("origin.test", 443, None));
        assert!(pool.cache.lock().put(&tls_origin).is_none());
    }

    #[tokio::test]
    async fn revoking_trust_drains_the_active_reply_but_rejects_the_next_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let mgr =
            crate::proxy::CaptureManager::isolated(mercury_core::Context::new(dir.path().into()));
        let pool = &mgr.upstream_pool;
        let (acceptor, root) = test_server();
        let mut settings = mgr.settings();
        settings.ssl.upstream_ca_pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            B64.encode(root)
        );
        mgr.save_settings(settings).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (resume, wait) = tokio::sync::oneshot::channel();
        let server = async {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(tcp).await.unwrap();
            assert!(read_headers(&mut tls).await.starts_with("GET / "));
            tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\na")
                .await
                .unwrap();
            wait.await.unwrap();
            tls.write_all(b"bc").await.unwrap();
            // The old sender must be dropped, even if a new slot already exists.
            assert!(tls.read_u8().await.is_err());
            let (tcp, _) = listener.accept().await.unwrap();
            assert!(acceptor.accept(tcp).await.is_err());
        };
        let client = async {
            let send = || {
                pool.send_request(
                    "https",
                    "127.0.0.1",
                    port,
                    None,
                    false,
                    false,
                    Request::builder(),
                    b"",
                )
            };
            let (reply, _) = send().await.unwrap();
            let mut settings = mgr.settings();
            settings.ssl.upstream_ca_pem.clear();
            mgr.save_settings(settings).unwrap();
            let fresh = pool.key("https", "127.0.0.1", port, None);
            resume.send(()).unwrap();
            assert_eq!(reply.into_body().collect().await.unwrap().to_bytes(), "abc");
            assert!(send().await.is_err());
            assert!(pool.cache.lock().get(&fresh).is_none());
        };
        timeout(Duration::from_secs(5), async {
            tokio::join!(server, client)
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn changing_the_proxy_during_a_bypassed_download_preserves_h1_reuse() {
        let dir = tempfile::tempdir().unwrap();
        let mgr =
            crate::proxy::CaptureManager::isolated(mercury_core::Context::new(dir.path().into()));
        let pool = &mgr.upstream_pool;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (resume, wait) = tokio::sync::oneshot::channel();
        let server = async {
            let (mut tcp, _) = listener.accept().await.unwrap();
            drop(listener);
            assert!(read_headers(&mut tcp).await.starts_with("GET /first "));
            tcp.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\na")
                .await
                .unwrap();
            wait.await.unwrap();
            tcp.write_all(b"bc").await.unwrap();
            assert!(read_headers(&mut tcp).await.starts_with("GET /second "));
            tcp.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        };
        let client = async {
            let send = |path: &'static str| {
                pool.send_request(
                    "http",
                    "127.0.0.1",
                    port,
                    None,
                    false,
                    false,
                    Request::builder().uri(path),
                    b"",
                )
            };
            let (first, _) = send("/first").await.unwrap();
            let mut settings = mgr.settings();
            settings.upstream.enabled = true;
            settings.upstream.url = "http://relay.test:3128".into();
            mgr.save_settings(settings).unwrap();
            assert!(
                mgr.active_settings()
                    .upstream_for("127.0.0.1", mgr.port())
                    .is_none()
            );
            resume.send(()).unwrap();
            assert_eq!(first.into_body().collect().await.unwrap().to_bytes(), "abc");
            let key = pool.key("http", "127.0.0.1", port, None);
            while pool.cache.lock().get(&key).is_none_or(|o| o.h1.is_empty()) {
                tokio::task::yield_now().await;
            }
            let (second, _) = send("/second").await.unwrap();
            assert_eq!(second.status(), 204);
            assert!(
                second
                    .extensions()
                    .get::<ExchangeTiming>()
                    .unwrap()
                    .connecting
                    .is_none()
            );
        };
        timeout(Duration::from_secs(5), async {
            tokio::join!(server, client)
        })
        .await
        .unwrap();
    }

    #[test]
    fn failed_probe_limits_only_the_warning_and_resets_on_configuration_change() {
        let pool = UpstreamPool::with_extra_roots(Vec::new()).unwrap();
        let key = pool.key("https", "origin.test", 443, None);
        assert!(pool.should_warn_probe("origin.test", 443, None));
        assert!(!pool.should_warn_probe("ORIGIN.TEST", 443, None));
        assert!(pool.should_warn_probe("origin.test", 8443, None));
        assert!(pool.cache.lock().get(&key).unwrap().alpn.is_none());
        pool.cache.lock().get(&key).unwrap().warn_after = Some(Instant::now());
        assert!(pool.should_warn_probe("origin.test", 443, None));
        pool.clear();
        assert!(pool.should_warn_probe("origin.test", 443, None));
    }

    #[tokio::test]
    async fn default_tls_rejects_untrusted_origin() {
        let (server, _) = test_server();
        for h2 in [false, true] {
            assert!(
                test_handshake(upstream_tls_connector(h2), &server, "origin.test")
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn explicit_roots_are_scoped_and_keep_name_validation() {
        let (server, root) = test_server();
        let pool = UpstreamPool::with_extra_roots(vec![root]).unwrap();
        for h2 in [false, true] {
            let connector = pool.profiles().connector(h2);
            let alpn = test_handshake(connector.clone(), &server, "origin.test")
                .await
                .unwrap();
            let expected: &[u8] = if h2 { b"h2" } else { b"http/1.1" };
            assert_eq!(alpn.as_deref(), Some(expected));
            assert!(
                test_handshake(connector, &server, "different.test")
                    .await
                    .is_err()
            );
            assert!(
                test_handshake(
                    UpstreamPool::new().profiles().connector(h2),
                    &server,
                    "origin.test"
                )
                .await
                .is_err()
            );
        }
        assert!(UpstreamPool::with_extra_roots(vec![CertificateDer::from(vec![0])]).is_err());
    }

    #[tokio::test]
    async fn h2_probe_and_requests_share_one_verified_connection() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (acceptor, ca) = test_server();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            drop(listener); // No second connection is accepted.
            let tls = acceptor.accept(tcp).await.unwrap();
            let service = hyper::service::service_fn(move |req: Request<Incoming>| {
                let index = count.fetch_add(1, Ordering::Relaxed);
                async move {
                    let expected = format!("https://127.0.0.1:{port}/check?n={index}");
                    assert_eq!(req.uri().to_string(), expected);
                    assert_eq!(req.version(), http::Version::HTTP_2);
                    assert!(!req.headers().contains_key(http::header::TRANSFER_ENCODING));
                    let bytes = req.into_body().collect().await.unwrap().to_bytes();
                    assert_eq!(bytes, if index == 0 { "" } else { "abc" });
                    Ok::<_, std::convert::Infallible>(Response::new(Full::new(Bytes::from_static(
                        b"ok",
                    ))))
                }
            });
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(tls), service)
                .await;
        });
        let pool = Arc::new(UpstreamPool::with_extra_roots(vec![ca]).unwrap());
        let run = session::Session::default();
        let (done, wait) = tokio::sync::oneshot::channel();
        let client = pool.clone();
        run.spawn(async move {
            let pool = client;
            assert!(
                pool.probe_https_alpn("127.0.0.1", port, None, true)
                    .await
                    .unwrap()
            );
            // A late completion for another connection must not evict the current sender.
            let key = pool.key("https", "127.0.0.1", port, None);
            pool.cache.lock().remove_h2(&key, &Arc::new(()));
            let initial = ActiveSettings::default();
            let mut bypass = initial.clone();
            bypass.settings.ssl.exclude.push("unrelated.test".into());
            pool.reconfigure(&initial, &bypass, 8888, None);
            for i in 0..2 {
                let req = Request::builder().uri(format!("/check?n={i}"));
                let (response, _) = if i == 0 {
                    pool.send_request("https", "127.0.0.1", port, None, true, false, req, b"")
                        .await
                } else {
                    pool.send_stream_request(
                        "https",
                        "127.0.0.1",
                        port,
                        None,
                        true,
                        false,
                        req,
                        unknown_length_body(),
                    )
                    .await
                }
                .unwrap();
                assert_eq!(
                    response.into_body().collect().await.unwrap().to_bytes(),
                    "ok"
                );
            }
            assert_eq!(requests.load(Ordering::Relaxed), 2);
            done.send(key.session).unwrap();
        });
        let id = timeout(Duration::from_secs(5), wait)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(id, 0);
        let other = pool.key("https", "127.0.0.1", port, None);
        assert!(pool.cache.lock().get(&other).is_none());
        run.stop();
        run.drain().await.unwrap();
        // The open pool still owns the sender. Only cancellation of the session's
        // HTTP/2 connection and stream tasks can close the server at this point.
        timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        pool.clear();
    }

    async fn read_headers(stream: &mut (impl AsyncRead + Unpin)) -> String {
        let mut buf = Vec::new();
        while !buf.ends_with(b"\r\n\r\n") {
            assert!(buf.len() < 4096);
            buf.push(stream.read_u8().await.unwrap());
        }
        String::from_utf8(buf).unwrap()
    }

    #[tokio::test]
    async fn missing_alpn_falls_back_to_h1_and_reuses_probe() {
        let (acceptor, ca) = test_server_with_alpn(Vec::new());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            drop(listener);
            let mut tls = acceptor.accept(tcp).await.unwrap();
            assert!(tls.get_ref().1.alpn_protocol().is_none());
            let headers = read_headers(&mut tls).await.to_ascii_lowercase();
            assert!(headers.starts_with("get /check?n=1 http/1.1\r\n"));
            assert!(headers.contains(&format!("\r\nhost: 127.0.0.1:{port}\r\n")));
            tls.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
        });
        timeout(Duration::from_secs(5), async {
            let pool = UpstreamPool::with_extra_roots(vec![ca]).unwrap();
            assert!(
                !pool
                    .probe_https_alpn("127.0.0.1", port, None, true)
                    .await
                    .unwrap()
            );
            let req = Request::builder()
                .version(http::Version::HTTP_2)
                .uri("/check?n=1");
            let (response, _) = pool
                .send_request("https", "127.0.0.1", port, None, true, false, req, b"")
                .await
                .unwrap();
            assert_eq!(response.status(), 204);
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn https_proxy_exchanges_connect_only_after_authenticated_tls() {
        let (acceptor, ca) = test_server();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = Url::parse(&format!("https://{}", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            assert!(acceptor.accept(tcp).await.is_err());
            let (tcp, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(tcp).await.unwrap();
            assert_eq!(
                tls.get_ref().1.alpn_protocol(),
                Some(b"http/1.1".as_slice())
            );
            let headers = read_headers(&mut tls).await;
            assert!(headers.starts_with("CONNECT [::1]:443 HTTP/1.1\r\n"));
            tls.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        });
        timeout(Duration::from_secs(5), async {
            assert!(dial_tcp("[::1]", 443, Some(&proxy)).await.is_err());
            let pool = UpstreamPool::with_extra_roots(vec![ca]).unwrap();
            let (conn, _) = pool.dial_tcp("[::1]", 443, Some(&proxy)).await.unwrap();
            assert!(matches!(conn, Either::Right(_)));
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    fn unknown_length_body() -> OutgoingBody {
        let frame = hyper::body::Frame::data(Bytes::from_static(b"abc"));
        http_body_util::StreamBody::new(futures_util::stream::iter([Ok(frame)])).boxed()
    }

    #[tokio::test]
    async fn get_and_head_forward_unknown_length_bodies_as_h1_chunks() {
        for method in [http::Method::GET, http::Method::HEAD] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let line = format!("{method} /upload HTTP/1.1\r\n");
            let server = tokio::spawn(async move {
                let (mut conn, _) = listener.accept().await.unwrap();
                let headers = read_headers(&mut conn).await;
                assert!(headers.starts_with(&line));
                let headers = headers.to_ascii_lowercase();
                assert!(
                    headers.contains("\r\ntransfer-encoding: chunked\r\n"),
                    "{headers}"
                );
                assert!(!headers.contains("content-length"));
                const EXPECTED: &[u8] = b"3\r\nabc\r\n0\r\n\r\n";
                let mut body = [0; EXPECTED.len()];
                conn.read_exact(&mut body).await.unwrap();
                assert_eq!(&body, EXPECTED);
                conn.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                    .await
                    .unwrap();
            });
            timeout(Duration::from_secs(5), async {
                let response = UpstreamPool::new()
                    .send_stream_request(
                        "http",
                        "127.0.0.1",
                        port,
                        None,
                        false,
                        false,
                        Request::builder().method(method).uri("/upload"),
                        unknown_length_body(),
                    )
                    .await;
                server.await.unwrap();
                assert_eq!(response.unwrap().0.status(), 204);
            })
            .await
            .unwrap();
        }
    }

    #[test]
    fn chunked_framing_never_overrides_content_length_or_reaches_h2() {
        let key = UpstreamPool::new().key("https", "origin.test", 443, None);
        let mut req = Request::builder()
            .uri("/")
            .header(http::header::CONTENT_LENGTH, "3")
            .body(unknown_length_body())
            .unwrap();
        key.prepare(&mut req, false).unwrap();
        assert!(!req.headers().contains_key(http::header::TRANSFER_ENCODING));
        req.headers_mut().remove(http::header::CONTENT_LENGTH);
        key.prepare(&mut req, false).unwrap();
        assert_eq!(req.headers()[http::header::TRANSFER_ENCODING], "chunked");
        key.prepare(&mut req, true).unwrap();
        assert!(!req.headers().contains_key(http::header::TRANSFER_ENCODING));
    }

    #[tokio::test]
    async fn active_h1_body_does_not_block_known_length_upload() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            read_headers(&mut first).await;
            first
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nA")
                .await
                .unwrap();
            let (mut second, _) = listener.accept().await.unwrap();
            let headers = read_headers(&mut second).await.to_ascii_lowercase();
            assert!(headers.starts_with("post /upload http/1.1\r\n"));
            assert!(headers.contains("\r\ncontent-length: 3\r\n"));
            assert!(!headers.contains("transfer-encoding"));
            let mut body = [0; 3];
            second.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"abc");
            second
                .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
            first.write_all(b"BC").await.unwrap();
        });
        timeout(Duration::from_secs(5), async {
            let pool = UpstreamPool::new();
            let (download, _) = pool
                .send_request(
                    "http",
                    "127.0.0.1",
                    port,
                    None,
                    false,
                    false,
                    Request::builder().uri("/long"),
                    b"",
                )
                .await
                .unwrap();
            let body = Full::new(Bytes::from_static(b"abc"))
                .map_err(|e| match e {})
                .boxed();
            let (upload, _) = pool
                .send_stream_request(
                    "http",
                    "127.0.0.1",
                    port,
                    None,
                    false,
                    false,
                    Request::builder().method("POST").uri("/upload"),
                    body,
                )
                .await
                .unwrap();
            assert_eq!(upload.status(), 204);
            assert_eq!(
                download.into_body().collect().await.unwrap().to_bytes(),
                "ABC"
            );
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn stale_h1_retries_only_an_unsent_buffered_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            assert!(read_headers(&mut conn).await.starts_with("GET /buffered "));
            conn.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
        });
        timeout(Duration::from_secs(5), async {
            for streaming in [true, false] {
                let pool = UpstreamPool::new();
                let (client, _peer) = tokio::io::duplex(1024);
                let (sender, mut worker) = http1::handshake(TokioIo::new(client)).await.unwrap();
                // Make the sender ready, then stop driving the connection. Dropping it
                // after enqueue returns the unsent request deterministically.
                assert!(futures_util::poll!(&mut worker).is_pending());
                assert!(sender.is_ready());
                let key = pool.key("http", "127.0.0.1", port, None);
                pool.cache.lock().return_h1(
                    &key,
                    PooledH1 {
                        sender,
                        server_ip: String::new(),
                        idle_since: Instant::now(),
                    },
                );
                let send = async {
                    if streaming {
                        let body = Full::new(Bytes::new()).map_err(|e| match e {}).boxed();
                        pool.send_stream_request(
                            "http",
                            "127.0.0.1",
                            port,
                            None,
                            false,
                            false,
                            Request::builder().uri("/stream"),
                            body,
                        )
                        .await
                    } else {
                        pool.send_request(
                            "http",
                            "127.0.0.1",
                            port,
                            None,
                            false,
                            false,
                            Request::builder().uri("/buffered"),
                            b"",
                        )
                        .await
                    }
                };
                tokio::pin!(send);
                assert!(futures_util::poll!(&mut send).is_pending());
                drop(worker);
                if streaming {
                    assert!(send.await.unwrap_err().contains("发送上游请求失败"));
                } else {
                    assert_eq!(send.await.unwrap().0.status(), 204);
                }
            }
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn completed_post_with_lost_response_is_not_replayed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            read_headers(&mut conn).await;
            conn.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
            assert!(read_headers(&mut conn).await.starts_with("POST /write "));
            let mut body = [0; 3];
            conn.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"abc");
            drop(conn);
            // Keep the listener open so a second submission is observable.
            assert!(
                timeout(Duration::from_millis(200), listener.accept())
                    .await
                    .is_err()
            );
        });
        timeout(Duration::from_secs(5), async {
            let pool = UpstreamPool::new();
            let (warm, _) = pool
                .send_request(
                    "http",
                    "127.0.0.1",
                    port,
                    None,
                    false,
                    false,
                    Request::builder().uri("/warm"),
                    b"",
                )
                .await
                .unwrap();
            assert_eq!(warm.status(), 204);
            let key = pool.key("http", "127.0.0.1", port, None);
            while pool
                .cache
                .lock()
                .get(&key)
                .is_none_or(|entry| entry.h1.is_empty())
            {
                tokio::task::yield_now().await;
            }
            let err = pool
                .send_request(
                    "http",
                    "127.0.0.1",
                    port,
                    None,
                    false,
                    false,
                    Request::builder().method("POST").uri("/write"),
                    b"abc",
                )
                .await
                .unwrap_err();
            assert!(err.contains("发送上游请求失败"), "{err}");
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[test]
    fn bounded_origins_expire_and_clear_rejects_stale_returns() {
        let pool = UpstreamPool::new();
        let mut key = pool.key("https", "origin.test", 443, None);
        for i in 0..MAX_ORIGINS * 2 {
            key = pool.key("https", &format!("origin-{i}.test"), 443, None);
            pool.cache.lock().put(&key).unwrap().alpn =
                Some((true, Instant::now() + ALPN_CACHE_TTL));
        }
        let mut cache = pool.cache.lock();
        assert_eq!(cache.entries.len(), MAX_ORIGINS);
        assert_eq!(cache.sweep.len(), MAX_ORIGINS);
        cache.put(&key).unwrap().alpn = Some((true, Instant::now()));
        assert!(cache.get(&key).unwrap().alpn.is_none());
        drop(cache);
        pool.clear();
        assert!(pool.cache.lock().put(&key).is_none());
    }

    #[test]
    fn ipv6_host_is_bare_except_in_the_authority() {
        let pool = UpstreamPool::new();
        let key = pool.key("https", "[::1]", 8443, None);
        assert_eq!(key.host, "::1");
        assert!(matches!(
            ServerName::try_from(key.host.as_str()),
            Ok(ServerName::IpAddress(_))
        ));
        let body = Full::new(Bytes::new()).map_err(|e| match e {}).boxed();
        let mut req = Request::builder().uri("/v6?test").body(body).unwrap();
        key.prepare(&mut req, true).unwrap();
        assert_eq!(req.uri().to_string(), "https://[::1]:8443/v6?test");
        key.prepare(&mut req, false).unwrap();
        assert_eq!(req.uri().to_string(), "/v6?test");
        assert_eq!(req.headers()[http::header::HOST], "[::1]:8443");
        assert_eq!(req.version(), http::Version::HTTP_11);
    }
}
