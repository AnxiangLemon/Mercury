use std::{collections::BTreeMap, fmt::Write};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use mercury_core::Context;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::capture_tools::McpCaptureCtx;
use super::tools::ToolResult;
pub(super) mod pipeline;

type Params = BTreeMap<String, String>;

// Only these pure operations may be delegated to the desktop codec library.
// A new codec operation does not implicitly become an MCP capability.
const SHARED_OPS: &[&str] = &[
    "slice",
    "reverse",
    "url_encode",
    "url_decode",
    "json_get",
    "msgpack_decode",
    "msgpack_encode",
    "cbor_decode",
    "cbor_encode",
    "grpc_unframe",
    "grpc_frame",
];

fn shared_op(op: &str, params: &Params, bytes: &[u8]) -> Result<Vec<u8>, String> {
    if !SHARED_OPS.contains(&op) {
        return Err("不支持的操作，请用 codec_ops 查看可选项".into());
    }
    if op == "json_get"
        && params
            .get("path")
            .is_some_and(|p| p.contains(['/', '\\', ':']) || p.contains(".."))
    {
        return Err("path 仅允许 JSON 字段选择器".into());
    }
    if bytes.len() > 1 << 20
        && matches!(
            op,
            "json_get"
                | "msgpack_decode"
                | "msgpack_encode"
                | "cbor_decode"
                | "cbor_encode"
                | "grpc_unframe"
        )
    {
        return Err("该解析步骤输入超过 1 MiB".into());
    }
    if op == "url_encode" && bytes.len() > pipeline::MAX_STEP / 3 {
        return Err("URL 编码结果可能超过 32 MiB".into());
    }
    let out = mercury_codec::run_op_bytes(op, &json!(params), bytes)?.0;
    if out.len() > pipeline::MAX_STEP {
        return Err("操作结果超过 32 MiB".into());
    }
    Ok(out)
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Empty {}

#[derive(Default, Clone, Copy, JsonSchema)]
#[schemars(rename_all = "lowercase")]
pub(super) enum Encoding {
    #[default]
    Hex,
    Base64,
    Base64url,
    Text,
    Utf8,
}

impl<'de> Deserialize<'de> for Encoding {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match String::deserialize(deserializer)?
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "hex" => Ok(Self::Hex),
            "text" => Ok(Self::Text),
            "utf8" => Ok(Self::Utf8),
            "base64" => Ok(Self::Base64),
            "base64url" => Ok(Self::Base64url),
            _ => Err(serde::de::Error::custom("不支持的 encoding")),
        }
    }
}

// An omitted alphabet auto-detects URL-safe input. The pipeline can also
// require a specific alphabet. Allow missing padding but never discard it.
fn from_base64(mut bytes: Vec<u8>, url: Option<bool>) -> Result<Vec<u8>, String> {
    bytes.retain(|b| !b.is_ascii_whitespace());
    let url = url.unwrap_or_else(|| bytes.contains(&b'-') || bytes.contains(&b'_'));
    let engine = match (url, bytes.ends_with(b"=")) {
        (true, true) => URL_SAFE,
        (true, false) => URL_SAFE_NO_PAD,
        (false, true) => STANDARD,
        (false, false) => STANDARD_NO_PAD,
    };
    engine
        .decode(bytes)
        .map_err(|e| format!("Base64 解码失败：{e}"))
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Source {
    /// 输入数据；与 sessionId 二选一。
    #[serde(default)]
    pub(super) data: String,
    /// 默认 hex。纯文本请用 text。
    #[serde(default)]
    pub(super) encoding: Encoding,
    /// 改用 Sniff 抓包会话正文作为输入（不经过大模型中转）。
    #[serde(default)]
    pub(super) session_id: String,
    /// 指定 sessionId 时取哪部分：response（默认）| request。
    #[serde(default)]
    pub(super) part: String,
}

impl Source {
    pub(super) fn resolve(self, cap: &McpCaptureCtx) -> Result<(Vec<u8>, String), String> {
        let sid = self.session_id.trim();
        if !sid.is_empty() {
            if !self.data.is_empty() {
                return Err("data 与 sessionId 二选一，请勿同时传入".into());
            }
            let svc = cap
                .capture
                .as_ref()
                .ok_or_else(|| "抓包模块未初始化".to_owned())?;
            let is_response = match self.part.trim().to_ascii_lowercase().as_str() {
                "" | "response" => true,
                "request" => false,
                other => return Err(format!("part 仅支持 response 或 request，收到：{other}")),
            };
            let part_label = if is_response { "响应" } else { "请求" };
            let (bytes, total) =
                svc.proxy
                    .store
                    .read_body_bytes(sid, is_response, 0, pipeline::MAX_STEP + 1)?;
            if total as usize > pipeline::MAX_STEP || bytes.len() > pipeline::MAX_STEP {
                return Err(format!(
                    "会话{part_label}正文 {total} 字节，超过 32 MiB 上限"
                ));
            }
            if bytes.is_empty() {
                return Err(format!("会话 {sid} 的{part_label}正文为空"));
            }
            let desc = format!("会话 {sid} {part_label}正文（{} 字节）", bytes.len());
            return Ok((bytes, desc));
        }
        let bytes = match self.encoding {
            Encoding::Hex => from_hex(&self.data),
            Encoding::Base64 => from_base64(self.data.into_bytes(), None),
            Encoding::Base64url => from_base64(self.data.into_bytes(), Some(true)),
            Encoding::Text | Encoding::Utf8 => Ok(self.data.into_bytes()),
        }?;
        if bytes.len() > pipeline::MAX_STEP {
            return Err("输入超过 32 MiB 上限".into());
        }
        let desc = format!("输入 {} 字节", bytes.len());
        Ok((bytes, desc))
    }
}

fn from_hex(data: &str) -> Result<Vec<u8>, String> {
    let clean: String = data
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .collect();
    let hex = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
        .unwrap_or(&clean);
    hex::decode(hex).map_err(|_| "Hex 格式无效".into())
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Codec {
    /// 使用 codec_ops 列出的一个操作。
    op: String,
    /// 输入数据；与 sessionId 二选一。
    #[serde(default)]
    data: String,
    /// 默认 hex。编码纯文本请用 text。
    #[serde(default)]
    encoding: Encoding,
    /// 改用 Sniff 抓包会话正文作为输入。
    #[serde(default)]
    session_id: String,
    /// 指定 sessionId 时取哪部分：response（默认）| request。
    #[serde(default)]
    part: String,
    /// 字符串参数，支持的名称和取值见 codec_ops。
    #[serde(default)]
    params: Params,
}

pub(super) fn ops(_: &Context, _: Empty) -> ToolResult {
    let mut out = String::from(
        "codec 和 run_analysis 共用：hex_encode, hex_decode, base64_encode, base64_decode\n\
         仅 codec：base64url_encode, base64url_decode, varint_decode, md5, sha1, sha256, sha384, sha512, sm3\n\
         仅 run_analysis：decompress, protobuf, utf8_decode。Base64 步骤可传 alphabet=standard|url\n\
         其它共用操作及参数（* 必填）\n",
    );
    for spec in mercury_codec::list_ops() {
        let id = spec["id"].as_str().unwrap_or_default();
        if !SHARED_OPS.contains(&id) {
            continue;
        }
        let _ = write!(
            out,
            "{id}（{}）",
            spec["label"].as_str().unwrap_or_default()
        );
        for p in spec["params"].as_array().into_iter().flatten() {
            let _ = write!(out, " {}", p["key"].as_str().unwrap_or_default());
            if p["required"] == true {
                out.push('*');
            }
            if let Some(opts) = p["options"].as_array() {
                let _ = write!(
                    out,
                    "={}",
                    opts.iter()
                        .filter_map(|o| o.as_str())
                        .collect::<Vec<_>>()
                        .join("|")
                );
            }
            if let Some(default) = p["default"].as_str() {
                let _ = write!(out, "（默认 {default}）");
            }
        }
        out.push('\n');
    }
    Ok(out)
}

fn looks_text(data: &[u8]) -> bool {
    std::str::from_utf8(data).is_ok()
        && !data
            .iter()
            .any(|b| *b < 0x20 && !matches!(b, b'\r' | b'\n' | b'\t'))
}

fn render(data: Vec<u8>) -> String {
    if data.len() > 32 << 10 {
        return pipeline::preview_auto(&data);
    }
    if looks_text(&data) {
        String::from_utf8_lossy(&data).into_owned()
    } else {
        format!("[{} 字节，格式 hex]\n{}", data.len(), hex::encode(data))
    }
}

pub(super) fn codec(ctx: &Context, cap: &McpCaptureCtx, input: Codec) -> ToolResult {
    let (bytes, _) = Source {
        data: input.data,
        encoding: input.encoding,
        session_id: input.session_id,
        part: input.part,
    }
    .resolve(cap)?;
    let text = || std::str::from_utf8(&bytes).map_err(|_| "输入需要 UTF-8 文本");
    let op = input.op.to_ascii_lowercase();
    if SHARED_OPS.contains(&op.as_str()) {
        let out = shared_op(&op, &input.params, &bytes)?;
        return Ok(if op == "url_encode" {
            String::from_utf8_lossy(&out).replace("%20", "+")
        } else {
            render(out)
        });
    }
    if !input.params.is_empty() {
        return Err("该操作不支持 params".into());
    }
    match op.as_str() {
        "base64_encode" => Ok(STANDARD.encode(bytes)),
        "base64url_encode" => Ok(URL_SAFE_NO_PAD.encode(bytes)),
        "base64_decode" => Ok(render(from_base64(bytes, None)?)),
        "base64url_decode" => Ok(render(from_base64(bytes, Some(true))?)),
        "hex_encode" => Ok(hex::encode(bytes)),
        "hex_decode" => Ok(render(from_hex(text()?)?)),
        "varint_decode" => {
            mercury_codec::dispatch("VarintDecode", &[json!(hex::encode(bytes))], ctx)?
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "Varint 解析失败".into())
        }
        "md5" | "sha1" | "sha256" | "sha384" | "sha512" | "sm3" => {
            let hashes = mercury_codec::dispatch(
                "ComputeHashes",
                &[json!(STANDARD.encode(bytes)), json!("base64")],
                ctx,
            )?;
            hashes[&op]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "无法计算摘要".into())
        }
        _ => Err("不支持的操作，请用 codec_ops 查看可选项".into()),
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Protobuf {
    /// 输入数据；与 sessionId 二选一。
    #[serde(default)]
    data: String,
    #[serde(default)]
    encoding: Encoding,
    /// 改用 Sniff 抓包会话正文作为输入。
    #[serde(default)]
    session_id: String,
    /// 指定 sessionId 时取哪部分：response（默认）| request。
    #[serde(default)]
    part: String,
    /// 跳过输入开头指定字节数。
    #[serde(default)]
    skip: usize,
    /// 已在本机导入的完整消息类型名，例如 demo.Ping。
    #[serde(default)]
    message: String,
}

pub(super) fn unpb(ctx: &Context, cap: &McpCaptureCtx, input: Protobuf) -> ToolResult {
    let (bytes, _) = Source {
        data: input.data,
        encoding: input.encoding,
        session_id: input.session_id,
        part: input.part,
    }
    .resolve(cap)?;
    let payload = bytes
        .get(input.skip..)
        .filter(|v| !v.is_empty())
        .ok_or("skip 超出数据长度或输入为空")?;
    protobuf_text(ctx, payload, &input.message)
}

fn valid_message(message: &str) -> bool {
    message.len() <= 512
        && message
            .strip_prefix('.')
            .unwrap_or(message)
            .split('.')
            .all(|part| {
                !part.is_empty()
                    && !part.as_bytes()[0].is_ascii_digit()
                    && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
}

fn protobuf_text(ctx: &Context, payload: &[u8], message: &str) -> ToolResult {
    const MAX_PROTO: usize = 256 * 1024;
    if payload.len() > MAX_PROTO {
        return Err("MCP Protobuf 输入超过 256 KiB，请分段处理".into());
    }
    if !message.is_empty() && !valid_message(message) {
        return Err("message 只能是已导入的 Protobuf 消息类型名".into());
    }
    // Apply the same limit after expanding compressed gRPC frames. Reframe
    // uncompressed, keeping message boundaries without decompressing twice.
    let mut frames = Vec::new();
    let bytes = if matches!(payload.first(), Some(0 | 1)) {
        for msg in mercury_codec::split_grpc_frames(payload)? {
            if frames.len() + 5 + msg.len() > MAX_PROTO {
                return Err("gRPC 解压后超过 256 KiB".into());
            }
            frames.push(0);
            frames.extend_from_slice(&(msg.len() as u32).to_be_bytes());
            frames.extend_from_slice(&msg);
        }
        &frames[..]
    } else {
        payload
    };
    if message.is_empty() {
        mercury_proto::decode_text(ctx, bytes, "")
    } else {
        mercury_proto::decode_text(ctx, bytes, message)
            .map_err(|_| "无法按该消息类型解析，请检查已导入的定义和输入内容".to_owned())
    }
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum View {
    #[default]
    Auto,
    Text,
    Hex,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Diff {
    left: Source,
    right: Source,
    #[serde(default, rename = "as")]
    view: View,
}

pub(super) fn diff(ctx: &Context, cap: &McpCaptureCtx, input: Diff) -> ToolResult {
    let (a, left_desc) = input.left.resolve(cap)?;
    let (b, right_desc) = input.right.resolve(cap)?;
    if a == b {
        return Ok("完全相同".into());
    }
    let hex = match input.view {
        View::Auto => !(looks_text(&a) && looks_text(&b)),
        View::Text => false,
        View::Hex => true,
    };
    if hex && (a.len().div_ceil(16) + b.len().div_ceil(16) > 20_000) {
        return Err("MCP 对比两侧合计最多 20000 行，请分段比较".into());
    }
    let format = |bytes: Vec<u8>| -> ToolResult {
        if hex {
            let mut out = String::with_capacity(bytes.len() * 3);
            for (i, byte) in bytes.iter().enumerate() {
                if i > 0 {
                    out.push(if i % 16 == 0 { '\n' } else { ' ' });
                }
                let _ = write!(out, "{byte:02x}");
            }
            Ok(out)
        } else {
            String::from_utf8(bytes).map_err(|_| "文本对比需要 UTF-8 输入".into())
        }
    };
    let (a, b) = (format(a)?, format(b)?);
    if a.lines().count() + b.lines().count() > 20_000 {
        return Err("MCP 对比两侧合计最多 20000 行，请分段比较".into());
    }
    let rows = mercury_store::dispatch("DiffPlain", &[a.into(), b.into()], ctx)?;
    let rows = rows.as_array().ok_or("对比结果无效")?;
    let changed = rows.iter().filter(|row| row["kind"] != "eq");
    let mut out = format!(
        "左：{left_desc}\n右：{right_desc}\n{} 行不同\n",
        changed.clone().count()
    );
    for row in changed {
        if let Some(n) = row["leftNo"].as_u64() {
            let _ = writeln!(out, "-{n} {}", row["left"].as_str().unwrap_or_default());
        }
        if let Some(n) = row["rightNo"].as_u64() {
            let _ = writeln!(out, "+{n} {}", row["right"].as_str().unwrap_or_default());
        }
        if out.len() > 60_000 {
            break;
        }
    }
    Ok(out)
}
