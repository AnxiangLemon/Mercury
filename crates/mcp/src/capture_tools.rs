use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use mercury_capture::CaptureService;
use mercury_capture::storage::search::SearchQuery;
use mercury_capture::types::{is_binary_body, is_sensitive_header};
use mercury_client::{HttpPayload, TransportOptions};
use mercury_core::Context;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::tools::ToolResult;

#[derive(Clone)]
pub(super) struct McpCaptureCtx {
    pub capture: Option<CaptureService>,
    pub show_secrets: Arc<AtomicBool>,
    pub allow_send: Arc<AtomicBool>,
}

impl McpCaptureCtx {
    fn show_secrets(&self) -> bool {
        self.show_secrets.load(Ordering::Relaxed)
    }

    fn allow_send(&self) -> bool {
        self.allow_send.load(Ordering::Relaxed)
    }

    fn require_capture(&self) -> Result<&CaptureService, String> {
        self.capture
            .as_ref()
            .ok_or_else(|| "抓包模块未初始化".to_owned())
    }
}

fn redact_value(v: &str) -> String {
    let chars: Vec<char> = v.chars().collect();
    if chars.len() <= 8 {
        "***".into()
    } else {
        let head: String = chars[..6].iter().collect();
        format!("{head}…（已隐藏 {} 字符）", chars.len() - 6)
    }
}

fn format_headers(out: &mut String, headers: &BTreeMap<String, String>, show_secrets: bool) {
    for (k, v) in headers {
        if !show_secrets && is_sensitive_header(k) {
            let _ = writeln!(out, "{k}: {}", redact_value(v));
        } else {
            let _ = writeln!(out, "{k}: {v}");
        }
    }
}

fn render_bytes(data: &[u8], format: &str, max_bytes: usize) -> (String, &'static str) {
    let slice = &data[..data.len().min(max_bytes)];
    match format.to_ascii_lowercase().as_str() {
        "hex" => (hex::encode(slice), "hex"),
        "base64" => (B64.encode(slice), "base64"),
        "text" => (String::from_utf8_lossy(slice).into_owned(), "text"),
        _ => {
            if is_binary_body(slice) {
                (hex::encode(slice), "hex")
            } else {
                (String::from_utf8_lossy(slice).into_owned(), "text")
            }
        }
    }
}

fn empty_dash(s: &str) -> &str {
    if s.is_empty() { "-" } else { s }
}

fn clip(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Empty {}

const MAX_WAIT_MS: u64 = 30_000;

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SniffWaitChangesIn {
    #[serde(default)]
    after_revision: u64,
    #[serde(default = "default_wait_ms")]
    #[schemars(range(max = MAX_WAIT_MS))]
    timeout_ms: u64,
}

fn default_wait_ms() -> u64 {
    10_000
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct SniffListIn {
    host: String,
    keyword: String,
    method: String,
    status: i32,
    content_type: String,
    app: String,
    after_seq: i64,
    limit: usize,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SniffGetIn {
    id: String,
    #[serde(default)]
    max_body_bytes: usize,
    #[serde(default)]
    format: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SniffReadBodyIn {
    id: String,
    #[serde(default)]
    part: String,
    #[serde(default)]
    offset: u64,
    #[serde(default)]
    limit: usize,
    #[serde(default)]
    format: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SniffSearchIn {
    query: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    case_sensitive: bool,
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    limit: usize,
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct NicConnectionsIn {
    keyword: String,
    protocol: String,
    limit: usize,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct NicPacketsIn {
    conn_key: String,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: usize,
    #[serde(default)]
    payload: i32,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct NicReadPacketIn {
    id: String,
    #[serde(default)]
    format: String,
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct NicDissectIn {
    conn_key: String,
    limit: usize,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SymmetricIn {
    #[serde(default)]
    data: String,
    #[serde(default)]
    encoding: String,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    part: String,
    #[serde(default)]
    action: String,
    algorithm: String,
    mode: String,
    #[serde(default)]
    padding: String,
    key: String,
    #[serde(default)]
    key_kind: String,
    #[serde(default)]
    iv: String,
    #[serde(default)]
    iv_kind: String,
    #[serde(default)]
    aad: String,
    #[serde(default)]
    tag: String,
    #[serde(default)]
    format: String,
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct HttpSendIn {
    session_id: String,
    method: String,
    url: String,
    headers: BTreeMap<String, String>,
    body: Option<String>,
    body_encoding: String,
    timeout: u32,
    insecure: bool,
    follow_redirects: bool,
    proxy_mode: String,
    max_body_bytes: usize,
}

pub(super) fn sniff_status(cap: &McpCaptureCtx) -> ToolResult {
    let svc = cap.require_capture()?;
    let st = svc.proxy.status();
    serde_json::to_string_pretty(&st).map_err(|e| e.to_string())
}

pub(super) async fn sniff_wait_changes(
    cap: &McpCaptureCtx,
    input: SniffWaitChangesIn,
) -> ToolResult {
    let store = &cap.require_capture()?.proxy.store;
    if input.timeout_ms > MAX_WAIT_MS {
        return Err(format!("timeoutMs 不能超过 {MAX_WAIT_MS}"));
    }
    let since = input.after_revision;
    let window = store
        .wait_for_revision(since, Duration::from_millis(input.timeout_ms))
        .await;
    let revision = *window.end();
    let (status, count) = if !window.contains(&since) {
        ("reset", 0)
    } else if revision == since {
        ("timeout", 0)
    } else {
        ("changed", revision - since)
    };
    Ok(json!({"status": status, "revision": revision, "changeCount": count}).to_string())
}

pub(super) fn sniff_list(cap: &McpCaptureCtx, input: SniffListIn) -> ToolResult {
    let svc = cap.require_capture()?;
    let all = svc.proxy.get_captures();
    let limit = if input.limit == 0 {
        50
    } else {
        input.limit.min(500)
    };
    let host_kw = input.host.to_ascii_lowercase();
    let url_kw = input.keyword.to_ascii_lowercase();
    let ct_kw = input.content_type.to_ascii_lowercase();
    let app_kw = input.app.to_ascii_lowercase();

    let mut hits: Vec<_> = all
        .iter()
        .filter(|c| input.after_seq <= 0 || c.seq > input.after_seq)
        .filter(|c| host_kw.is_empty() || c.host.to_ascii_lowercase().contains(&host_kw))
        .filter(|c| url_kw.is_empty() || c.url.to_ascii_lowercase().contains(&url_kw))
        .filter(|c| input.method.is_empty() || c.method.eq_ignore_ascii_case(&input.method))
        .filter(|c| input.status == 0 || c.status_code == input.status)
        .filter(|c| ct_kw.is_empty() || c.content_type.to_ascii_lowercase().contains(&ct_kw))
        .filter(|c| app_kw.is_empty() || c.app_name.to_ascii_lowercase().contains(&app_kw))
        .collect();
    hits.sort_by_key(|c| c.seq);
    let total = hits.len();
    let slice = if input.after_seq > 0 {
        &hits[..hits.len().min(limit)]
    } else if hits.len() > limit {
        &hits[hits.len() - limit..]
    } else {
        &hits[..]
    };

    let mut out = format!(
        "共 {total} 条匹配（全部 {} 条），显示 {} 条\n",
        all.len(),
        slice.len()
    );
    for c in slice {
        let mut status = if c.status_code == 0 {
            "-".to_owned()
        } else {
            c.status_code.to_string()
        };
        if !c.error.is_empty() {
            status.push_str("(err)");
        }
        let mut extra = String::new();
        if !c.dissect_label.is_empty() {
            extra.push_str(&format!(" [{}]", c.dissect_label));
        }
        if c.ws_message_count > 0 {
            extra.push_str(&format!(" ws:{}帧", c.ws_message_count));
        }
        let _ = writeln!(
            out,
            "#{} {} {} {} {} {} {}/{}B {}ms {}{}",
            c.seq,
            c.id,
            c.method,
            status,
            c.url,
            empty_dash(&c.content_type),
            c.request_size,
            c.response_size,
            c.duration,
            empty_dash(&c.app_name),
            extra
        );
    }
    Ok(out)
}

pub(super) fn sniff_get(cap: &McpCaptureCtx, input: SniffGetIn) -> ToolResult {
    let svc = cap.require_capture()?;
    let d = svc.proxy.get_detail(&input.id)?;
    let max_body = if input.max_body_bytes == 0 {
        4096
    } else {
        input.max_body_bytes.min(65536)
    };
    let show = cap.show_secrets();

    let mut out = String::new();
    let _ = writeln!(
        out,
        "#{} {}  {}  {}  耗时 {}ms  进程 {}  服务器 {}",
        d.seq,
        d.id,
        d.protocol,
        d.http_version,
        d.duration,
        empty_dash(&d.app_name),
        empty_dash(&d.server_ip)
    );
    if !d.error.is_empty() {
        let _ = writeln!(out, "错误: {}", d.error);
    }

    let _ = writeln!(out, "\n=== 请求 ===\n{} {}", d.method, d.url);
    format_headers(&mut out, &d.headers, show);
    write_body(&mut out, svc, &d.id, false, max_body, &input.format);

    let _ = writeln!(out, "\n=== 响应 {} ===", d.status_code);
    format_headers(&mut out, &d.response_headers, show);
    write_body(&mut out, svc, &d.id, true, max_body, &input.format);

    if !d.ws_messages.is_empty() {
        let _ = writeln!(
            out,
            "\n=== WebSocket 帧（共 {}，显示前 30）===",
            d.ws_message_count
        );
        for f in d.ws_messages.iter().take(30) {
            let dir = if f.from_client { "→" } else { "←" };
            let content = if f.binary || f.text.is_empty() {
                format!("hex:{}", clip(&f.content_hex, 256))
            } else {
                clip(&f.text, 200)
            };
            let _ = writeln!(out, "{dir} #{} {}B {content}", f.index, f.size);
        }
    }

    if !d.dissect_summary.is_empty() || !d.dissect_frames.is_empty() {
        let _ = writeln!(
            out,
            "\n=== 解析器 {} {} ===\n{}",
            d.dissect_label, d.dissect_cmd, d.dissect_summary
        );
        for f in &d.dissect_frames {
            let _ = writeln!(out, "- [{}] {} {}", f.direction, f.title, f.summary);
            if !f.body.is_empty() {
                let _ = writeln!(out, "{}", clip(&f.body, 4000));
            }
        }
    }

    Ok(out)
}

fn write_body(
    out: &mut String,
    svc: &CaptureService,
    id: &str,
    response: bool,
    max: usize,
    format: &str,
) {
    match svc.proxy.store.read_body_bytes(id, response, 0, max) {
        Err(e) => {
            let _ = writeln!(out, "\n（正文读取失败: {e}）");
        }
        Ok((_, 0)) => {
            out.push_str("\n（无正文）\n");
        }
        Ok((data, total)) => {
            let (body, used) = render_bytes(&data, format, max);
            let _ = write!(out, "\n[正文 {total} 字节，格式 {used}");
            if total > data.len() as u64 {
                let _ = write!(
                    out,
                    "，仅显示前 {} 字节，可用 sniff_read_body 继续读取",
                    data.len()
                );
            }
            let _ = writeln!(out, "]\n{body}");
        }
    }
}

pub(super) fn sniff_read_body(cap: &McpCaptureCtx, input: SniffReadBodyIn) -> ToolResult {
    let svc = cap.require_capture()?;
    let limit = if input.limit == 0 {
        16384
    } else {
        input.limit.min(262144)
    };
    let response = !input.part.eq_ignore_ascii_case("request");
    let (data, total) =
        svc.proxy
            .store
            .read_body_bytes(&input.id, response, input.offset, limit)?;
    let (body, used) = render_bytes(&data, &input.format, data.len());
    let next = input.offset + data.len() as u64;
    let eof = next >= total;
    Ok(format!(
        "总长 {total} 字节，本段 [{}, {next}) 格式 {used}，eof={eof}\n{body}",
        input.offset
    ))
}

pub(super) fn sniff_search(cap: &McpCaptureCtx, input: SniffSearchIn) -> ToolResult {
    let svc = cap.require_capture()?;
    let mut skip_headers = HashSet::new();
    if !cap.show_secrets() {
        for h in [
            "cookie",
            "set-cookie",
            "authorization",
            "proxy-authorization",
            "x-api-key",
            "x-auth-token",
            "x-access-token",
            "x-csrf-token",
        ] {
            skip_headers.insert(h.to_owned());
        }
    }
    let query = SearchQuery {
        query: input.query,
        mode: input.mode,
        case_sensitive: input.case_sensitive,
        scopes: input.scopes,
        limit: if input.limit == 0 {
            50
        } else {
            input.limit.min(500)
        },
        skip_headers,
    };
    let res = svc.proxy.search(&query)?;
    let mut out = format!(
        "命中 {} 条，已扫描 {}/{}",
        res.hits.len(),
        res.scanned,
        res.total
    );
    if res.failed > 0 {
        let _ = write!(out, "，{} 条正文读取失败", res.failed);
    }
    out.push('\n');
    for hit in res.hits {
        let _ = writeln!(
            out,
            "#{} {} {} {} {}",
            hit.seq, hit.id, hit.method, hit.status_code, hit.url
        );
        for m in hit.matches {
            let _ = writeln!(
                out,
                "  {}@{} …{}【{}】{}…",
                m.scope, m.offset, m.before, m.r#match, m.after
            );
        }
    }
    Ok(out)
}

pub(super) fn nic_status(cap: &McpCaptureCtx) -> ToolResult {
    let svc = cap.require_capture()?;
    serde_json::to_string_pretty(&svc.nic.status()).map_err(|e| e.to_string())
}

pub(super) fn nic_connections(cap: &McpCaptureCtx, input: NicConnectionsIn) -> ToolResult {
    let svc = cap.require_capture()?;
    let all = svc.nic.get_connections();
    let total = all.len();
    let kw = input.keyword.to_ascii_lowercase();
    let limit = if input.limit == 0 {
        50
    } else {
        input.limit.min(500)
    };
    let mut filtered: Vec<_> = all
        .into_iter()
        .filter(|c| input.protocol.is_empty() || c.protocol.eq_ignore_ascii_case(&input.protocol))
        .filter(|c| {
            kw.is_empty()
                || format!("{} {}", c.key, c.last_http)
                    .to_ascii_lowercase()
                    .contains(&kw)
        })
        .collect();
    filtered.sort_by_key(|b| std::cmp::Reverse(b.last_seen));
    let matched = filtered.len();
    filtered.truncate(limit);

    let mut out = format!(
        "共 {matched} 条匹配（全部 {total} 条），显示 {} 条\n",
        filtered.len()
    );
    for c in filtered {
        let _ = writeln!(
            out,
            "{} {} {}:{}→{}:{} {}包 {}B {} {}",
            c.key,
            c.protocol,
            c.src_ip,
            c.src_port,
            c.dst_ip,
            c.dst_port,
            c.packet_count,
            c.total_bytes,
            c.last_seen.format("%H:%M:%S%.3f"),
            c.last_http
        );
    }
    Ok(out)
}

pub(super) fn nic_packets(cap: &McpCaptureCtx, input: NicPacketsIn) -> ToolResult {
    let svc = cap.require_capture()?;
    let conn = svc
        .nic
        .get_connection_summary(&input.conn_key)
        .ok_or_else(|| format!("连接不存在: {}", input.conn_key))?;
    let limit = if input.limit == 0 {
        50
    } else {
        input.limit.min(500)
    };
    let preview = if input.payload == 0 {
        64usize
    } else if input.payload < 0 {
        0
    } else {
        (input.payload as usize).min(2048)
    };
    let page = svc
        .nic
        .get_connection_packets(&input.conn_key, input.offset as i64, limit);
    let end = page.offset + page.packets.len();
    let mut out = format!(
        "{} 共 {} 包，显示 [{}, {})\n",
        input.conn_key, page.total, page.offset, end
    );
    for p in page.packets {
        let dir = if p.src_ip == conn.src_ip && p.src_port == conn.src_port {
            "→"
        } else {
            "←"
        };
        let _ = write!(
            out,
            "{} {} {dir} {}B",
            p.id,
            p.timestamp.format("%H:%M:%S%.3f"),
            p.payload_size
        );
        if preview > 0
            && p.payload_size > 0
            && let Ok(data) = svc.nic.read_packet_payload(&p)
        {
            let take = data.len().min(preview);
            let _ = write!(out, " {}", hex::encode(&data[..take]));
        }
        out.push('\n');
    }
    Ok(out)
}

pub(super) fn nic_read_packet(cap: &McpCaptureCtx, input: NicReadPacketIn) -> ToolResult {
    let svc = cap.require_capture()?;
    let pkt = svc
        .nic
        .lookup_packet(&input.id)
        .ok_or_else(|| format!("数据包不存在: {}", input.id))?;
    let data = svc.nic.read_packet_payload(&pkt)?;
    let fmt = if input.format.is_empty() {
        "hex"
    } else {
        &input.format
    };
    let (body, used) = render_bytes(&data, fmt, 64 << 10);
    Ok(format!(
        "{}:{}→{}:{} 载荷 {} 字节，格式 {used}\n{body}",
        pkt.src_ip,
        pkt.src_port,
        pkt.dst_ip,
        pkt.dst_port,
        data.len()
    ))
}

pub(super) fn nic_dissect_results(cap: &McpCaptureCtx, input: NicDissectIn) -> ToolResult {
    let svc = cap.require_capture()?;
    let limit = if input.limit == 0 {
        30
    } else {
        input.limit.min(200)
    };
    let events = svc.dissect.tail_log(&input.conn_key, limit);
    if events.is_empty() {
        return Ok("没有解析结果".into());
    }
    let mut out = String::new();
    for ev in events {
        let _ = writeln!(
            out,
            "- {} #{} [{}] {} {} {}",
            ev.conn_key, ev.frame_index, ev.direction, ev.dissector_id, ev.title, ev.summary
        );
        if !ev.error.is_empty() {
            let _ = writeln!(out, "  错误: {}", ev.error);
        }
        for text in [&ev.body, &ev.plain_text, &ev.plain_hex] {
            if !text.is_empty() {
                let _ = writeln!(out, "{}", clip(text, 4000));
                break;
            }
        }
    }
    Ok(out)
}

pub(super) fn symmetric_crypto(
    ctx: &Context,
    cap: &McpCaptureCtx,
    input: SymmetricIn,
) -> ToolResult {
    let (raw, desc) = resolve_bytes(
        cap,
        &input.session_id,
        &input.part,
        &input.data,
        &input.encoding,
    )?;
    let params = json!({
        "algorithm": input.algorithm,
        "mode": input.mode.to_uppercase(),
        "padding": if input.padding.is_empty() { "pkcs7" } else { &input.padding },
        "key": input.key,
        "keyKind": if input.key_kind.is_empty() { "hex" } else { &input.key_kind },
        "iv": input.iv,
        "ivKind": if input.iv_kind.is_empty() { "hex" } else { &input.iv_kind },
        "aad": input.aad,
        "aadKind": "hex",
        "tag": input.tag,
        "tagKind": "hex",
        "data": hex::encode(&raw),
        "dataKind": "hex",
        "output": "hex",
    });
    let method = match input.action.as_str() {
        "" | "decrypt" => "SymmetricDecrypt",
        "encrypt" => "SymmetricEncrypt",
        _ => return Err("action 只能是 decrypt 或 encrypt".into()),
    };
    let res = mercury_crypto::dispatch(
        method,
        &[serde_json::Value::String(params.to_string())],
        ctx,
    )?;
    let out_hex = res["output"].as_str().unwrap_or("");
    let out_bytes = hex::decode(out_hex).map_err(|e| format!("解码输出失败: {e}"))?;
    let (body, used) = render_bytes(&out_bytes, &input.format, 32 << 10);
    let mut text = format!("{desc} → {} 字节，格式 {used}\n{body}", out_bytes.len());
    if let Some(tag) = res["tag"].as_str().filter(|s| !s.is_empty()) {
        let _ = write!(text, "\nTag: {tag}");
    }
    Ok(text)
}

pub(super) async fn http_send(ctx: Context, cap: McpCaptureCtx, input: HttpSendIn) -> ToolResult {
    if !cap.allow_send() {
        return Err("发包未开启：请用户在 Mercury 的 MCP 设置里打开「允许发包」".into());
    }
    if input.proxy_mode == "custom" {
        return Err("proxyMode 只能是 none、system 或 mercury".into());
    }
    let show = cap.show_secrets();
    let timeout = if input.timeout == 0 {
        30
    } else {
        input.timeout.min(120)
    };
    let mercury_proxy = cap.capture.as_ref().and_then(|c| c.active_proxy_url());

    let mut payload = HttpPayload {
        method: "GET".into(),
        url: String::new(),
        headers: BTreeMap::new(),
        body: String::new(),
        body_base64: String::new(),
        no_redirect: !input.follow_redirects,
        use_cookie_jar: false,
        options: TransportOptions {
            request_id: format!("mcp-{}", uuid::Uuid::new_v4().simple()),
            timeout: Some(timeout),
            proxy_mode: input.proxy_mode.clone(),
            proxy_url: String::new(),
            insecure: input.insecure,
            fingerprint: String::new(),
            mercury_proxy,
        },
    };

    if !input.session_id.is_empty() {
        let svc = cap.require_capture()?;
        let session = svc.proxy.get_detail(&input.session_id)?;
        payload.method = session.method.clone();
        payload.url = session.url.clone();
        for (k, v) in &session.headers {
            if !show && is_sensitive_header(k) {
                continue;
            }
            payload.headers.insert(k.clone(), v.clone());
        }
        if let Some(raw_sess) = svc.proxy.store.get_raw_session(&input.session_id)
            && let Ok(bytes) = svc.proxy.store.read_full_body(&raw_sess, false)
            && !bytes.is_empty()
        {
            payload.body_base64 = B64.encode(bytes);
        }
    }

    if !input.method.is_empty() {
        payload.method = input.method.to_ascii_uppercase();
    }
    if !input.url.is_empty() {
        payload.url = input.url.clone();
    }
    for (k, v) in input.headers {
        let existing: Vec<String> = payload
            .headers
            .keys()
            .filter(|ek| ek.eq_ignore_ascii_case(&k))
            .cloned()
            .collect();
        for ek in existing {
            payload.headers.remove(&ek);
        }
        if !v.is_empty() {
            payload.headers.insert(k, v);
        }
    }
    if let Some(body_str) = input.body {
        payload.body.clear();
        payload.body_base64.clear();
        if !body_str.is_empty() {
            let enc = if input.body_encoding.is_empty() {
                "text"
            } else {
                &input.body_encoding
            };
            let bytes = decode_inline_bytes(&body_str, enc)?;
            payload.body_base64 = B64.encode(bytes);
        }
    }

    let method_disp = payload.method.clone();
    let url_disp = payload.url.clone();
    let res = mercury_client::send_http(payload, &ctx).await;
    if let Some(err) = res["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(err.to_owned());
    }
    let body_bytes = if let Some(b64) = res["bodyBase64"].as_str().filter(|s| !s.is_empty()) {
        B64.decode(b64).unwrap_or_default()
    } else {
        res["body"].as_str().unwrap_or("").as_bytes().to_vec()
    };
    let max_body = if input.max_body_bytes == 0 {
        8192
    } else {
        input.max_body_bytes.min(65536)
    };
    let mut out = format!(
        "{method_disp} {url_disp}\n{} {} {}ms\n",
        res["protocol"].as_str().unwrap_or("HTTP/1.1"),
        res["status"].as_str().unwrap_or(""),
        res["durationMs"].as_u64().unwrap_or(0)
    );
    if let Some(map) = res["headers"].as_object() {
        let btree: BTreeMap<String, String> = map
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned()))
            .collect();
        format_headers(&mut out, &btree, show);
    }
    let (rendered, used) = render_bytes(&body_bytes, "auto", max_body);
    let _ = write!(
        out,
        "\n[正文 {} 字节，格式 {used}]\n{rendered}",
        body_bytes.len()
    );
    Ok(out)
}

fn resolve_bytes(
    cap: &McpCaptureCtx,
    session_id: &str,
    part: &str,
    data: &str,
    encoding: &str,
) -> Result<(Vec<u8>, String), String> {
    if !session_id.trim().is_empty() {
        let svc = cap.require_capture()?;
        let is_resp = !part.eq_ignore_ascii_case("request");
        let req = svc
            .proxy
            .store
            .get_raw_session(session_id.trim())
            .ok_or_else(|| format!("会话 {} 不存在", session_id.trim()))?;
        let raw = svc.proxy.store.read_full_body(&req, is_resp)?;
        let label = format!(
            "会话 {} {}",
            session_id.trim(),
            if is_resp {
                "响应正文"
            } else {
                "请求正文"
            }
        );
        return Ok((raw, label));
    }
    let bytes = decode_inline_bytes(data, if encoding.is_empty() { "hex" } else { encoding })?;
    Ok((bytes, "输入数据".into()))
}

fn decode_inline_bytes(data: &str, encoding: &str) -> Result<Vec<u8>, String> {
    match encoding.to_ascii_lowercase().as_str() {
        "hex" => {
            let clean: String = data
                .chars()
                .filter(|c| !c.is_whitespace() && *c != ':')
                .collect();
            let stripped = clean
                .strip_prefix("0x")
                .or_else(|| clean.strip_prefix("0X"))
                .unwrap_or(&clean);
            hex::decode(stripped).map_err(|_| "Hex 格式无效".into())
        }
        "base64" => {
            let clean: String = data.chars().filter(|c| !c.is_whitespace()).collect();
            B64.decode(clean).map_err(|e| format!("Base64 无效: {e}"))
        }
        "text" | "utf8" => Ok(data.as_bytes().to_vec()),
        other => Err(format!("不支持的编码: {other}")),
    }
}
