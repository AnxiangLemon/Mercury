//! Always operate on inline bytes. Saved plans are projected onto a restricted
//! subset of these steps before any input is processed.
pub(crate) mod schemes;

use std::fmt::Write;

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE},
};
use mercury_core::Context;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::super::capture_tools::McpCaptureCtx;
use super::{
    Encoding, Params, Source, ToolResult, from_base64, from_hex, looks_text, protobuf_text,
    shared_op,
};

pub(super) const MAX_STEP: usize = 32 << 20;
const TOTAL_OUTPUT: usize = 64 << 20;
const PREVIEW: usize = 32 << 10;

#[derive(Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    Auto,
    Text,
    Hex,
    Base64,
}

pub(super) fn preview_auto(bytes: &[u8]) -> String {
    preview(bytes, Format::Auto)
}

fn preview(bytes: &[u8], format: Format) -> String {
    let format = match format {
        Format::Auto if looks_text(bytes) => Format::Text,
        Format::Auto => Format::Hex,
        value => value,
    };
    let mut part = &bytes[..bytes.len().min(PREVIEW)];
    let (name, body) = match format {
        Format::Hex => (
            "hex",
            part.chunks(32)
                .map(hex::encode)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Format::Base64 => ("base64", STANDARD.encode(part)),
        _ => {
            if let Err(e) = std::str::from_utf8(part)
                && e.error_len().is_none()
                && part.len() < bytes.len()
            {
                part = &part[..e.valid_up_to()];
            }
            ("text", String::from_utf8_lossy(part).into_owned())
        }
    };
    let mut out = format!("[结果格式 {name}]\n{body}");
    if part.len() < bytes.len() {
        let _ = write!(
            out,
            "\n…（仅展示前 {} 字节，共 {} 字节）",
            part.len(),
            bytes.len()
        );
    }
    out
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Compressed {
    /// 输入数据；与 sessionId 二选一。
    #[serde(default)]
    data: String,
    /// 默认 hex。
    #[serde(default)]
    encoding: Encoding,
    /// 改用 Sniff 抓包会话正文作为输入。
    #[serde(default)]
    session_id: String,
    /// 指定 sessionId 时取哪部分：response（默认）| request。
    #[serde(default)]
    part: String,
    /// 解压结果的展示格式，默认自动选择 text 或 hex。
    #[serde(default)]
    format: Format,
}

pub(crate) fn decompress(_: &Context, cap: &McpCaptureCtx, input: Compressed) -> ToolResult {
    let (bytes, desc) = Source {
        data: input.data,
        encoding: input.encoding,
        session_id: input.session_id,
        part: input.part,
    }
    .resolve(cap)?;
    let (out, kind) = mercury_codec::decompress(&bytes)?;
    Ok(format!(
        "{desc}\n{kind} 解压后 {} 字节\n{}",
        out.len(),
        preview(&out, input.format)
    ))
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Step {
    /// 仅限 codec_ops 列出的 run_analysis 操作。
    op: String,
    /// 字符串参数，例如 Base64 步骤的 alphabet 可选 standard 或 url。
    #[serde(default)]
    params: Params,
    // Only the checked saved-plan adapter can populate this field.
    #[serde(skip)]
    saved_message: Option<String>,
}

fn provided<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Analysis {
    /// 本次待处理的数据；与 sessionId 二选一。
    #[serde(default)]
    data: String,
    /// 默认 hex。使用已保存方案时同样需要为文本输入指定 text。
    #[serde(default)]
    encoding: Encoding,
    /// 改用 Sniff 抓包会话正文作为输入（不经过大模型中转）。
    #[serde(default)]
    session_id: String,
    /// 指定 sessionId 时取哪部分：response（默认）| request。
    #[serde(default)]
    part: String,
    /// 顺序执行 1 到 20 步。与 scheme 二选一。
    #[serde(default, deserialize_with = "provided")]
    #[schemars(with = "Vec<Step>")]
    steps: Option<Vec<Step>>,
    /// analysis_list_schemes 返回的 id 或唯一名称。与 steps 二选一。
    #[serde(default, deserialize_with = "provided")]
    #[schemars(with = "String")]
    scheme: Option<String>,
}

impl Step {
    fn run(&self, ctx: &Context, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        let empty = self.params.is_empty();
        match self.op.as_str() {
            "base64_decode" | "base64_encode" => {
                let alphabet = self
                    .params
                    .get("alphabet")
                    .map(String::as_str)
                    .unwrap_or_default();
                if self.params.keys().any(|k| k != "alphabet")
                    || !matches!(alphabet, "" | "standard" | "url")
                {
                    return Err("只可指定 alphabet 为 standard 或 url".into());
                }
                if self.op == "base64_encode" {
                    if bytes.len().div_ceil(3) * 4 > MAX_STEP {
                        return Err("Base64 编码输出超过 32 MiB".into());
                    }
                    let engine = if alphabet == "url" {
                        URL_SAFE
                    } else {
                        STANDARD
                    };
                    return Ok(engine.encode(bytes).into_bytes());
                }
                from_base64(bytes, Some(alphabet == "url"))
            }
            "decompress" if empty => Ok(mercury_codec::decompress(&bytes)?.0),
            "protobuf" if empty => Ok(protobuf_text(
                ctx,
                &bytes,
                self.saved_message.as_deref().unwrap_or_default(),
            )?
            .into_bytes()),
            "utf8_decode" if empty => {
                std::str::from_utf8(&bytes).map_err(|_| "不是有效的 UTF-8 文本")?;
                Ok(bytes)
            }
            "hex_encode" if empty => {
                if bytes.len() > MAX_STEP / 2 {
                    return Err("Hex 编码输出超过 32 MiB".into());
                }
                Ok(hex::encode(bytes).into_bytes())
            }
            "hex_decode" if empty => {
                from_hex(std::str::from_utf8(&bytes).map_err(|_| "需要 Hex 文本")?)
            }
            op => shared_op(op, &self.params, &bytes),
        }
    }
}

fn account_step(size: usize, remaining: &mut usize) -> Result<(), String> {
    if size > MAX_STEP || size > *remaining {
        return Err("输出超限，每步最多 32 MiB，总计最多 64 MiB".into());
    }
    *remaining -= size;
    Ok(())
}

pub(crate) fn analyze(ctx: &Context, cap: &McpCaptureCtx, input: Analysis) -> ToolResult {
    if input.data.is_empty() && input.session_id.trim().is_empty() {
        return Err("请提供 data 或 sessionId".into());
    }
    let steps = match (input.steps, input.scheme) {
        (Some(steps), None) => steps,
        (None, Some(reference)) if !reference.trim().is_empty() => {
            schemes::resolve(ctx, &reference)?
        }
        _ => return Err("请提供 steps 或 scheme，二选一".into()),
    };
    if !(1..=20).contains(&steps.len()) {
        return Err("请提供 1 到 20 个步骤".into());
    }
    if serde_json::to_vec(&steps).map_err(|e| e.to_string())?.len() > 64 << 10 {
        return Err("分析步骤配置超过 64 KiB".into());
    }
    let (mut bytes, desc) = Source {
        data: input.data,
        encoding: input.encoding,
        session_id: input.session_id,
        part: input.part,
    }
    .resolve(cap)?;
    let mut result = format!("{desc}\n");
    let mut remaining = TOTAL_OUTPUT;
    for (i, step) in steps.iter().enumerate() {
        let n = bytes.len();
        let label = format!("{}. {}", i + 1, step.op);
        bytes = step
            .run(ctx, bytes)
            .map_err(|err| format!("{label} 失败：{err}"))?;
        account_step(bytes.len(), &mut remaining).map_err(|err| format!("{label} {err}"))?;
        let _ = writeln!(result, "{label}：{n} → {} 字节 ✓", bytes.len());
    }
    result.push_str("=== 结果 ===\n");
    result.push_str(&preview_auto(&bytes));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_step_does_not_reset_or_consume_the_remaining_budget() {
        let mut budget = TOTAL_OUTPUT;
        assert!(account_step(MAX_STEP + 1, &mut budget).is_err());
        assert_eq!(budget, TOTAL_OUTPUT);
        account_step(MAX_STEP, &mut budget).unwrap();
        account_step(MAX_STEP, &mut budget).unwrap();
        assert!(account_step(1, &mut budget).is_err());
        assert_eq!(budget, 0);
    }

    #[test]
    fn preview_respects_utf8_boundaries_and_marks_omissions() {
        let value = "界".repeat(PREVIEW / 3 + 1);
        let out = preview(value.as_bytes(), Format::Auto);
        assert!(!out.contains('\u{fffd}'));
        assert!(out.contains("仅展示前 32766 字节"));
    }
}
