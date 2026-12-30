//! Mercury's optional, loopback-only Streamable HTTP service.
#![forbid(unsafe_code)]

mod capture_tools;
mod notes;
mod text;
mod tools;
mod transport;

use std::{
    fs,
    io::ErrorKind,
    net::Ipv4Addr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use mercury_capture::CaptureService;
use mercury_core::{Context, atomic_write};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Mutex};

use capture_tools::McpCaptureCtx;
use transport::Running;

pub const METHODS: &[&str] = &[
    "GetMcpStatus",
    "SetMcpEnabled",
    "SetMcpPort",
    "ResetMcpToken",
    "SetMcpShowSecrets",
    "SetMcpAllowSend",
];

const DEFAULT_PORT: u16 = 47821;
const CONFIG: &str = "mcp.json";

#[derive(Default)]
struct Metrics {
    calls: AtomicU64,
    last_call: AtomicU64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// Intentionally no persisted enabled flag. Connecting an external client
// requires a fresh opt-in each time the desktop process starts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    port: u16,
    token: String,
    #[serde(default)]
    show_secrets: bool,
    #[serde(default)]
    allow_send: bool,
}

fn fresh_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "不能生成 MCP 随机令牌")?;
    Ok(hex::encode(bytes))
}

impl Config {
    fn load(ctx: &Context) -> Result<Self, String> {
        let path = ctx.data_dir.join(CONFIG);
        let error = "MCP 配置无效，请重置令牌";
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() || meta.len() > 4096 => Err(error.into()),
            Ok(_) => {
                let saved: Self =
                    serde_json::from_slice(&fs::read(path).map_err(|_| "不能读取 MCP 配置")?)
                        .map_err(|_| error)?;
                if saved.port < 1024
                    || !matches!(saved.token.len(), 48 | 64)
                    || !saved.token.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(error.into());
                }
                Ok(saved)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let config = Self {
                    port: DEFAULT_PORT,
                    token: fresh_token()?,
                    show_secrets: false,
                    allow_send: false,
                };
                config.save(ctx)?;
                Ok(config)
            }
            Err(_) => Err("不能读取 MCP 配置".into()),
        }
    }

    fn save(&self, ctx: &Context) -> Result<(), String> {
        let path = ctx.data_dir.join(CONFIG);
        if path.is_symlink() || self.token.is_empty() {
            return Err("MCP 配置无效，请检查配置或重置令牌".into());
        }
        let data = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        atomic_write(&path, &data).map_err(|_| "无法保存 MCP 配置，请检查数据目录权限".into())
    }
}

struct State {
    config: Config,
    listener: Option<Running>,
    error: String,
}

pub struct Service {
    ctx: Context,
    state: Mutex<State>,
    metrics: Arc<Metrics>,
    capture_ctx: McpCaptureCtx,
}

impl Service {
    pub fn new(ctx: Context) -> Self {
        Self::build(ctx, None)
    }

    pub fn with_capture(ctx: Context, capture: CaptureService) -> Self {
        Self::build(ctx, Some(capture))
    }

    fn build(ctx: Context, capture: Option<CaptureService>) -> Self {
        let (config, error) = match Config::load(&ctx) {
            Ok(config) => (config, String::new()),
            Err(error) => (
                Config {
                    port: DEFAULT_PORT,
                    token: String::new(),
                    show_secrets: false,
                    allow_send: false,
                },
                error,
            ),
        };
        let capture_ctx = McpCaptureCtx {
            capture,
            show_secrets: Arc::new(AtomicBool::new(config.show_secrets)),
            allow_send: Arc::new(AtomicBool::new(config.allow_send)),
        };
        Self {
            ctx,
            state: Mutex::new(State {
                config,
                listener: None,
                error,
            }),
            metrics: Arc::default(),
            capture_ctx,
        }
    }

    fn status(&self, state: &State) -> Value {
        let running = state.listener.as_ref().is_some_and(Running::is_running);
        let error = if !running && state.listener.is_some() && state.error.is_empty() {
            "MCP 已停止，请重新开启"
        } else {
            &state.error
        };
        json!({
            "enabled": state.listener.is_some(),
            "running": running,
            "port": state.config.port,
            "url": format!("http://127.0.0.1:{}/mcp", state.config.port),
            "token": state.config.token,
            "showSecrets": state.config.show_secrets,
            "allowSend": state.config.allow_send,
            "calls": self.metrics.calls.load(Ordering::Relaxed),
            "lastCallAt": self.metrics.last_call.load(Ordering::Relaxed),
            "error": error
        })
    }

    pub async fn dispatch(&self, method: &str, args: &[Value]) -> Result<Value, String> {
        let mut state = self.state.lock().await;
        if method == "GetMcpStatus" {
            return Ok(self.status(&state));
        }
        let result = self.change(&mut state, method, args).await;
        state.error = result.as_ref().err().cloned().unwrap_or_default();
        let status = self.status(&state);
        drop(state);
        // The token belongs only in the direct desktop response, never in broadcasts.
        self.ctx.emit("mcp:status", Value::Null);
        result.map(|_| status)
    }

    async fn change(&self, state: &mut State, method: &str, args: &[Value]) -> Result<(), String> {
        let mut next = state.config.clone();
        let mut enabled = state.listener.is_some();
        match method {
            "SetMcpEnabled" => {
                enabled = args
                    .first()
                    .and_then(Value::as_bool)
                    .ok_or("启用开关必须是布尔值")?;
            }
            "SetMcpPort" => {
                let port = args
                    .first()
                    .and_then(Value::as_u64)
                    .filter(|p| (1024..=65535).contains(p))
                    .ok_or("端口需在 1024–65535 之间")?;
                next.port = port as u16;
            }
            "ResetMcpToken" => {
                next.token = fresh_token()?;
                next.save(&self.ctx)?;
                if let Some(listener) = &state.listener {
                    listener.rotate(&next.token);
                }
                state.config = next;
                return Ok(());
            }
            "SetMcpShowSecrets" => {
                let show = args
                    .first()
                    .and_then(Value::as_bool)
                    .ok_or("显示敏感头开关必须是布尔值")?;
                next.show_secrets = show;
                next.save(&self.ctx)?;
                self.capture_ctx.show_secrets.store(show, Ordering::Relaxed);
                state.config = next;
                return Ok(());
            }
            "SetMcpAllowSend" => {
                let allow = args
                    .first()
                    .and_then(Value::as_bool)
                    .ok_or("允许发包开关必须是布尔值")?;
                next.allow_send = allow;
                next.save(&self.ctx)?;
                self.capture_ctx.allow_send.store(allow, Ordering::Relaxed);
                state.config = next;
                return Ok(());
            }
            _ => return Err("未知的 MCP 设置".into()),
        }
        if enabled && next.token.is_empty() {
            return Err("请先重置 MCP 令牌".into());
        }

        // Bind and persist the new port before retiring the current server.
        // A busy port or a failed write leaves the previous endpoint working.
        let port_changed = state.config.port != next.port;
        let new_listener = if enabled
            && (port_changed || !state.listener.as_ref().is_some_and(Running::is_running))
        {
            Some(
                TcpListener::bind((Ipv4Addr::LOCALHOST, next.port))
                    .await
                    .map_err(|e| format!("无法监听 127.0.0.1:{}：{e}", next.port))?,
            )
        } else {
            None
        };
        if port_changed {
            next.save(&self.ctx)?;
        }
        if (!enabled || new_listener.is_some())
            && let Some(old) = state.listener.take()
        {
            old.stop().await;
        }
        if let Some(socket) = new_listener {
            state.listener = Some(Running::start(
                socket,
                &next,
                self.ctx.clone(),
                self.metrics.clone(),
                self.capture_ctx.clone(),
            ));
        }
        state.config = next;
        Ok(())
    }
}
