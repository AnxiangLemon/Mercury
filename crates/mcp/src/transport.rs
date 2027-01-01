use std::{
    sync::{Arc, RwLock},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{
        StatusCode,
        header::{AUTHORIZATION, HOST, ORIGIN, WWW_AUTHENTICATE},
    },
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
};
use mercury_core::Context;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Semaphore, task::JoinHandle, time::timeout};
use tokio_util::sync::CancellationToken;

use super::{Config, Metrics, capture_tools::McpCaptureCtx, tools::Handler};

const MAX_REQUEST_BYTES: usize = 1 << 20;

struct Credential {
    token: String,
    valid: CancellationToken,
}

#[derive(Clone)]
pub(super) struct RequestLifetime(pub CancellationToken);

#[derive(Clone)]
struct Gate {
    credential: Arc<RwLock<Credential>>,
    hosts: [String; 2],
    requests: Arc<Semaphore>,
    shutdown: CancellationToken,
}

impl Gate {
    fn authorize(&self, bearer: &str) -> Option<CancellationToken> {
        let credential = self.credential.read().unwrap_or_else(|e| e.into_inner());
        (!self.shutdown.is_cancelled()
            && !credential.token.is_empty()
            && bool::from(credential.token.as_bytes().ct_eq(bearer.as_bytes())))
        .then(|| credential.valid.child_token())
    }
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(WWW_AUTHENTICATE, "Bearer realm=\"mercury\"")],
    )
        .into_response()
}

async fn protect(State(gate): State<Gate>, request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    let headers = &mut parts.headers;
    if headers.contains_key(ORIGIN)
        || headers.get_all(HOST).iter().count() != 1
        || !headers
            .get(HOST)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|host| gate.hosts.iter().any(|h| h.eq_ignore_ascii_case(host)))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if headers.get_all(AUTHORIZATION).iter().count() != 1 {
        return unauthorized();
    }
    // Do not pass credentials into the JSON-RPC layer or its request metadata.
    let Some(auth) = headers.remove(AUTHORIZATION) else {
        return unauthorized();
    };
    let Some((scheme, token)) = auth.to_str().ok().and_then(|s| s.split_once(' ')) else {
        return unauthorized();
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return unauthorized();
    }
    let Some(lifetime) = gate.authorize(token) else {
        return unauthorized();
    };
    let Ok(_permit) = gate.requests.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let body = tokio::select! {
        _ = gate.shutdown.cancelled() => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        body = timeout(Duration::from_secs(10), to_bytes(body, MAX_REQUEST_BYTES)) => body,
    };
    let data = match body {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    // Token reset and disable also apply to clients still uploading a body.
    if lifetime.is_cancelled() {
        return unauthorized();
    }
    // Stateless JSON requests run in detached rmcp tasks. A client dropping
    // this HTTP request must also release any outstanding long-poll slot.
    let _cancel_on_drop = lifetime.clone().drop_guard();
    parts.extensions.insert(RequestLifetime(lifetime));
    next.run(Request::from_parts(parts, Body::from(data))).await
}

pub(super) struct Running {
    gate: Gate,
    task: JoinHandle<()>,
}

impl Running {
    pub(super) fn start(
        listener: TcpListener,
        config: &Config,
        ctx: Context,
        metrics: Arc<Metrics>,
        capture_ctx: McpCaptureCtx,
    ) -> Self {
        let shutdown = CancellationToken::new();
        let gate = Gate {
            credential: Arc::new(RwLock::new(Credential {
                token: config.token.clone(),
                valid: shutdown.child_token(),
            })),
            hosts: [
                format!("127.0.0.1:{}", config.port),
                format!("localhost:{}", config.port),
            ],
            requests: Arc::new(Semaphore::new(8)),
            shutdown,
        };
        let handler = Handler::new(ctx, metrics, gate.shutdown.clone(), capture_ctx);
        let service: StreamableHttpService<Handler, LocalSessionManager> =
            StreamableHttpService::new(
                move || Ok(handler.clone()),
                Default::default(),
                StreamableHttpServerConfig::default()
                    .with_stateful_mode(false)
                    .with_json_response(true)
                    .with_sse_keep_alive(None)
                    .with_allowed_hosts(gate.hosts.clone())
                    .with_cancellation_token(gate.shutdown.child_token()),
            );
        let router = Router::new()
            .route_service("/mcp", service)
            .layer(from_fn_with_state(gate.clone(), protect));
        let shutdown = gate.shutdown.clone();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await;
        });
        Self { gate, task }
    }

    pub(super) fn is_running(&self) -> bool {
        !self.gate.shutdown.is_cancelled() && !self.task.is_finished()
    }

    pub(super) fn rotate(&self, next: &str) {
        let mut credential = self
            .gate
            .credential
            .write()
            .unwrap_or_else(|e| e.into_inner());
        credential.valid.cancel();
        credential.token = next.into();
        credential.valid = self.gate.shutdown.child_token();
    }

    pub(super) async fn stop(mut self) {
        self.gate.shutdown.cancel();
        if timeout(Duration::from_millis(500), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = (&mut self.task).await;
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.gate.shutdown.cancel();
    }
}
