//! Data workspace: the editor and the pipeline share one Rust operation catalogue.
use crate::{Reply, arg, extensions};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use mercury_core::Context;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::LazyLock};

const MAX: usize = 32 << 20;
const TRACE: usize = 64 << 20;
pub const METHODS: &[&str] = &["RunAnalysis", "ListCodecOps", "RunCodecOp"];
static CODEC: LazyLock<Vec<Value>> = LazyLock::new(mercury_codec::list_ops);
static CRYPTO: LazyLock<Vec<Value>> = LazyLock::new(mercury_crypto::list_ops);
pub fn catalogue() -> Vec<Value> {
    CODEC.iter().chain(CRYPTO.iter()).cloned().collect()
}

pub fn dispatch(method: &str, args: &[Value], ctx: &Context) -> Reply {
    match method {
        "ListCodecOps" => Ok(Value::Array(catalogue())),
        "RunCodecOp" => {
            let op = arg(args, 0)?;
            let p = args.get(1).ok_or("缺少操作参数")?;
            let input = arg(args, 2)?;
            let kind = arg(args, 3)?;
            if CODEC.iter().any(|s| s["id"] == op) {
                mercury_codec::run_op(op, p, input, kind)
            } else {
                mercury_crypto::run_op(op, p, input, kind)
            }
        }
        "RunAnalysis" => run(ctx, arg(args, 0)?, arg(args, 1)?, arg(args, 2)?),
        _ => Err("未知分析操作".into()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    op: String,
    #[serde(default)]
    params: BTreeMap<String, String>,
}

impl Step {
    fn param(&self, k: &str) -> &str {
        self.params.get(k).map(String::as_str).unwrap_or_default()
    }
    fn validate(&self) -> Result<(), String> {
        let only = |key: &str| self.params.keys().all(|k| k == key);
        let ok = match self.op.as_str() {
            "base64_decode" | "base64_encode" => {
                only("alphabet") && matches!(self.param("alphabet"), "" | "url" | "standard")
            }
            "utf8_decode" | "hex_encode" | "hex_decode" | "decompress" => self.params.is_empty(),
            "protobuf" | "protobuf_encode" => {
                only("message") && (self.op == "protobuf" || !self.param("message").is_empty())
            }
            "extension" => !self.param("extension").is_empty() && !self.param("action").is_empty(),
            op => {
                let desc = CODEC
                    .iter()
                    .chain(CRYPTO.iter())
                    .find(|d| d["id"] == op)
                    .ok_or_else(|| format!("未知操作：{op}"))?;
                self.params.keys().all(|k| {
                    desc["params"]
                        .as_array()
                        .iter()
                        .flat_map(|v| v.iter())
                        .any(|p| p["key"] == k.as_str())
                })
            }
        };
        if ok {
            Ok(())
        } else {
            Err(format!("{} 参数无效", self.op))
        }
    }
}

fn decode_hex(s: &str) -> Result<Vec<u8>, String> {
    let text: String = s.split_whitespace().collect();
    if text.len() > MAX * 2 {
        return Err("Hex 数据超过 32 MiB 上限".into());
    }
    hex::decode(text).map_err(|e| format!("无效 Hex：{e}"))
}

struct Data {
    bytes: Vec<u8>,
    text: bool,
}
impl Data {
    fn new(bytes: Vec<u8>, text: bool) -> Result<Self, String> {
        if bytes.len() > MAX {
            return Err("数据超过 32 MiB 上限".into());
        }
        if text && std::str::from_utf8(&bytes).is_err() {
            return Err("数据不是有效 UTF-8，原始字节已保留".into());
        }
        Ok(Self { bytes, text })
    }
    fn as_utf8(&self) -> Result<&str, String> {
        std::str::from_utf8(&self.bytes).map_err(|_| "数据不是有效 UTF-8，原始字节已保留".into())
    }
    fn display(&self) -> String {
        if self.text {
            String::from_utf8_lossy(&self.bytes).into_owned()
        } else {
            hex::encode(&self.bytes)
        }
    }
    fn view(&self) -> Value {
        json!({"kind":if self.text{"text"}else{"bytes"},"size":self.bytes.len(),"text":self.display()})
    }
    // Conservative bound on the exact encoded size, including JSON escaping.
    fn weight(&self) -> usize {
        if !self.text {
            return 64 + self.bytes.len() * 2;
        }
        64 + self
            .bytes
            .iter()
            .map(|&b| match b {
                0..=31 => 6,
                b'"' | b'\\' => 2,
                _ => 1,
            })
            .sum::<usize>()
    }

    fn transform(&self, ctx: &Context, step: &Step) -> Result<(Self, String), String> {
        let bytes = &self.bytes;
        let mut label = String::new();
        let alphabet = step.param("alphabet") == "url";
        let (out, kind) = match step.op.as_str() {
            "base64_encode" => {
                if bytes.len().div_ceil(3) * 4 > MAX {
                    return Err("Base64 输出超过 32 MiB".into());
                }
                (
                    (if alphabet { URL_SAFE } else { STANDARD })
                        .encode(bytes)
                        .into_bytes(),
                    "text",
                )
            }
            "base64_decode" => {
                let raw: Vec<u8> = bytes
                    .iter()
                    .copied()
                    .filter(|b| !b.is_ascii_whitespace())
                    .collect();
                let engine = match (alphabet, raw.contains(&b'=')) {
                    (false, true) => STANDARD,
                    (false, false) => STANDARD_NO_PAD,
                    (true, true) => URL_SAFE,
                    (true, false) => URL_SAFE_NO_PAD,
                };
                (
                    engine
                        .decode(raw)
                        .map_err(|e| format!("Base64 解码失败：{e}"))?,
                    "bytes",
                )
            }
            "decompress" => {
                let (out, detected) = mercury_codec::decompress(bytes)?;
                label = format!("{detected} · ");
                (out, "bytes")
            }
            "protobuf" => (
                mercury_proto::decode_text(ctx, bytes, step.param("message"))?.into_bytes(),
                "text",
            ),
            "protobuf_encode" => {
                let pool = mercury_proto::descriptor_pool(ctx)?;
                (
                    mercury_proto::encode_json(&pool, step.param("message"), self.as_utf8()?)?,
                    "bytes",
                )
            }
            "utf8_decode" => (bytes.clone(), "text"),
            "hex_encode" => {
                if bytes.len() > MAX / 2 {
                    return Err("Hex 文本输出超过 32 MiB".into());
                }
                (hex::encode(bytes).into_bytes(), "text")
            }
            "hex_decode" => (decode_hex(self.as_utf8()?)?, "bytes"),
            "extension" => {
                let mut options = step.params.clone();
                let id = options.remove("extension").ok_or("未选择扩展")?;
                let action = options.remove("action").ok_or("未选择扩展操作")?;
                (
                    extensions::run(ctx, &id, &action, &self.display(), &json!(options))?
                        .into_bytes(),
                    "text",
                )
            }
            op if CODEC.iter().any(|s| s["id"] == op) => {
                mercury_codec::run_op_bytes(op, &json!(&step.params), bytes)?
            }
            op => mercury_crypto::run_bytes(op, &json!(&step.params), bytes)?,
        };
        let summary = format!("{label}{} → {} 字节", bytes.len(), out.len());
        Ok((Self::new(out, kind == "text")?, summary))
    }
}

fn run(ctx: &Context, input: &str, kind: &str, raw: &str) -> Reply {
    if raw.len() > 64 << 10 {
        return Err("步骤配置超过 64 KiB 上限".into());
    }
    let steps: Vec<Step> = serde_json::from_str(raw).map_err(|e| format!("步骤配置无效：{e}"))?;
    if !(1..=20).contains(&steps.len()) {
        return Err("分析方案需要 1–20 个步骤".into());
    }
    for (i, s) in steps.iter().enumerate() {
        s.validate().map_err(|e| format!("第 {} 步：{e}", i + 1))?;
    }
    if input.len() > MAX * 3 {
        return Err("输入过大".into());
    }
    let mut current = match kind {
        "hex" => Data::new(decode_hex(input)?, false)?,
        "text" => Data::new(input.as_bytes().to_vec(), true)?,
        _ => return Err("输入格式必须是 hex 或 text".into()),
    };
    if current.bytes.is_empty() {
        return Err("请输入待分析数据".into());
    }
    let mut log = Vec::new();
    let mut remaining = TRACE - 4096;
    for (index, step) in steps.into_iter().enumerate() {
        let n = index + 1;
        let input_size = current.weight() + 512;
        if input_size > remaining {
            return Ok(
                json!({"success":false,"steps":log,"error":format!("第 {n} 步未执行：运行记录超过 64 MiB 上限")}),
            );
        }
        remaining -= input_size;
        let result = current.transform(ctx, &step).and_then(|(data, summary)| {
            let size = data.weight();
            if size * 2 > remaining {
                return Err("运行记录超过 64 MiB 上限，请减少步骤或缩小输入".into());
            }
            remaining -= size;
            Ok((data, summary))
        });
        match result {
            Ok((next, summary)) => {
                log.push(json!({"op":step.op,"input":current.view(),"output":next.view(),"summary":summary}));
                current = next;
            }
            Err(reason) => {
                let reason: String = reason.chars().take(256).collect();
                log.push(json!({"op":step.op,"input":current.view(),"summary":"处理失败","error":reason}));
                return Ok(
                    json!({"success":false,"steps":log,"error":format!("第 {n} 步失败：{reason}")}),
                );
            }
        }
    }
    let mut response = json!({"success":true,"output":current.view()});
    response["steps"] = Value::Array(log);
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ctx() -> Context {
        Context::new(std::env::temp_dir())
    }
    #[test]
    fn builtin_workspace_example() {
        let out = run(
            &ctx(),
            "H4sIAAAAAAAACuOYxijEmpGak5MPAGdextUKAAAA",
            "text",
            r#"[{"op":"base64_decode"},{"op":"decompress"},{"op":"protobuf"}]"#,
        )
        .unwrap();
        assert_eq!(out["success"], true, "{out}");
        assert_eq!(out["steps"][1]["output"]["text"], "089601120568656c6c6f");
        assert!(out["output"]["text"].as_str().unwrap().contains("hello"));
    }
    #[test]
    fn failed_utf8_preserves_steps_and_bytes() {
        let out = run(
            &ctx(),
            "/w",
            "text",
            r#"[{"op":"base64_decode"},{"op":"utf8_decode"},{"op":"hex_encode"}]"#,
        )
        .unwrap();
        assert_eq!(out["success"], false);
        assert_eq!(out["steps"].as_array().unwrap().len(), 2);
        assert_eq!(out["steps"][1]["input"]["text"], "ff");
        assert!(out.get("output").is_none());
    }
    #[test]
    fn validates_steps_and_both_catalogues() {
        let list = catalogue();
        let ids = list
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(list.len(), ids.len());
        assert!(ids.contains("hash") && ids.contains("reverse"));
        assert!(run(&ctx(), "0a", "hex", "[]").is_err());
        assert!(run(&ctx(), "00", "hex", r#"[{"op":"unknown"}]"#).is_err());
        assert!(
            run(
                &ctx(),
                "00",
                "hex",
                r#"[{"op":"reverse","params":{"invalid":"1"}}]"#
            )
            .is_err()
        );
        let out = run(
            &ctx(),
            "6869",
            "hex",
            r#"[{"op":"reverse"},{"op":"utf8_decode"},{"op":"base64_encode"}]"#,
        )
        .unwrap();
        assert_eq!(out["output"]["text"], "aWg=");
    }
}
