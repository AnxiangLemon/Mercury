use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::sync::{Mutex, OnceLock};

use mercury_core::{Context, atomic_write};
use serde::Deserialize;
use serde_json::Value;

use super::{Object, StoreResult, lock, strip_json_bom};

const FILE: &str = "analysis_schemes.json";
const MAX_DOCUMENT: usize = 64 << 20;
const MAX_DATA: usize = 32 << 20;
const MAX_NOTES: usize = 64 << 10;
static EDIT: Mutex<()> = Mutex::new(());
static OPS: OnceLock<Vec<Value>> = OnceLock::new();

/// Register the same operation descriptions used by the analysis editor.
/// Kept at the app boundary so loading a workspace needs no crypto runtime.
pub fn set_codec_ops(ops: Vec<Value>) {
    let _ = OPS.set(ops);
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    schemes: Vec<Object<Scheme>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scheme {
    id: String,
    name: String,
    input_kind: String,
    steps: Vec<Object<Step>>,
    #[serde(default, deserialize_with = "super::nullable")]
    notes: String,
    #[serde(default, rename = "updatedAt", deserialize_with = "super::nullable")]
    _updated_at: u64,
    baseline: Option<Object<Baseline>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    op: String,
    #[serde(default, deserialize_with = "super::nullable")]
    params: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Baseline {
    text: String,
    kind: String,
    size: usize,
    #[serde(default, rename = "createdAt", deserialize_with = "super::nullable")]
    _created_at: u64,
    #[serde(default, deserialize_with = "super::nullable")]
    signature: String,
}

impl Baseline {
    fn validate(&self) -> StoreResult<()> {
        if self.signature.len() > MAX_NOTES || self.size > MAX_DATA {
            return Err("基准签名超过 64 KiB 或数据超过 32 MiB".into());
        }
        match self.kind.as_str() {
            "bytes"
                if self.text.len() == self.size * 2
                    && self.text.bytes().all(|c| c.is_ascii_hexdigit()) =>
            {
                Ok(())
            }
            "text" if self.text.len() == self.size => Ok(()),
            _ => Err("基准格式或字节数无效".into()),
        }
    }
}

impl Step {
    fn validate(&self) -> StoreResult<()> {
        let params = &self.params;
        let filled = |key: &str| params.get(key).is_some_and(|v| !v.is_empty());
        let valid = match self.op.as_str() {
            "base64_decode" | "base64_encode" => params
                .iter()
                .all(|(k, v)| k == "alphabet" && matches!(v.as_str(), "" | "standard" | "url")),
            "protobuf" | "protobuf_encode" => {
                params.keys().all(|k| k == "message")
                    && (self.op != "protobuf_encode" || filled("message"))
            }
            "extension" => filled("extension") && filled("action"),
            "decompress" | "utf8_decode" | "hex_encode" | "hex_decode" => params.is_empty(),
            _ => return self.validate_codec(),
        };
        if !valid {
            return Err(format!("{} 参数无效", self.op));
        }
        Ok(())
    }

    fn validate_codec(&self) -> StoreResult<()> {
        let op = self.op.as_str();
        let spec = OPS
            .get()
            .and_then(|ops| ops.iter().find(|spec| spec["id"] == op));
        let Some(spec) = spec else {
            // Preserve older workspaces even in a build without a particular codec.
            return match op {
                "slice"
                | "reverse"
                | "xor"
                | "url_encode"
                | "url_decode"
                | "json_get"
                | "msgpack_decode"
                | "msgpack_encode"
                | "cbor_decode"
                | "cbor_encode"
                | "asn1_decode"
                | "x509_parse"
                | "grpc_unframe"
                | "grpc_frame"
                | "symmetric_decrypt"
                | "symmetric_encrypt"
                | "rc4"
                | "chacha20"
                | "chacha20poly1305_decrypt"
                | "chacha20poly1305_encrypt"
                | "hash"
                | "hmac"
                | "pbkdf2"
                | "hkdf"
                | "keypair"
                | "sm2_encrypt"
                | "sm2_decrypt"
                | "sm2_sign"
                | "sm2_verify"
                | "rsa_encrypt"
                | "rsa_decrypt"
                | "sign"
                | "verify" => Ok(()),
                _ => Err(format!("未知操作：{op}")),
            };
        };
        let defs = spec["params"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for def in defs {
            let key = def["key"].as_str().ok_or("算子参数定义缺少 key")?;
            if def["required"] == true && self.params.get(key).is_none_or(String::is_empty) {
                return Err(format!("{op} 缺少参数 {key}"));
            }
        }
        for (key, value) in &self.params {
            let def = defs
                .iter()
                .find(|d| d["key"] == key.as_str())
                .ok_or_else(|| format!("{op} 不支持参数 {key}"))?;
            if def["type"] == "select"
                && !value.is_empty()
                && !def["options"]
                    .as_array()
                    .is_some_and(|options| options.iter().any(|v| v == value.as_str()))
            {
                return Err(format!("{op} 的参数 {key} 无效"));
            }
        }
        Ok(())
    }
}

fn validate(raw: &str) -> StoreResult<()> {
    if raw.len() > MAX_DOCUMENT {
        return Err("分析方案文件超过 64 MiB 上限".into());
    }
    // Include the BOM in the size check, including the one-byte overflow
    // probe from read(). Never accept the truncated prefix of a larger file.
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    if !raw.trim_start().starts_with('{') {
        return Err("分析方案文件必须是 JSON 对象".into());
    }
    let doc: Document = serde_json::from_str(raw).map_err(|e| format!("分析方案文件无效：{e}"))?;
    if doc.version != 1 {
        return Err(format!("不支持的分析方案版本：{}", doc.version));
    }
    if doc.schemes.len() > 100 {
        return Err("最多保存 100 个方案".into());
    }
    let mut ids = HashSet::new();
    for (i, scheme) in doc.schemes.iter().enumerate() {
        let index = i + 1;
        if scheme.id.trim().is_empty() || scheme.id.len() > 128 || !ids.insert(&scheme.id) {
            return Err(format!("第 {index} 个方案 ID 为空、重复或过长"));
        }
        if scheme.name.trim().is_empty() || scheme.name.chars().count() > 200 {
            return Err(format!("第 {index} 个方案名称不能为空且最多 200 字符"));
        }
        if !matches!(scheme.input_kind.as_str(), "hex" | "text") {
            return Err(format!("第 {index} 个方案的输入格式必须是 hex 或 text"));
        }
        if scheme.notes.len() > MAX_NOTES {
            return Err(format!("第 {index} 个方案的笔记超过 64 KiB 上限"));
        }
        if !(1..=20).contains(&scheme.steps.len()) {
            return Err(format!("第 {index} 个方案需要 1–20 个步骤"));
        }
        for (j, step) in scheme.steps.iter().enumerate() {
            step.validate()
                .map_err(|e| format!("第 {index} 个方案，第 {} 步：{e}", j + 1))?;
        }
        if let Some(baseline) = &scheme.baseline {
            baseline
                .validate()
                .map_err(|e| format!("第 {index} 个方案：{e}"))?;
        }
    }
    Ok(())
}

fn read(ctx: &Context) -> StoreResult<String> {
    let path = ctx.data_dir.join(FILE);
    if path.is_symlink() {
        return Err("分析方案文件不能是符号链接".into());
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(r#"{"version":1,"schemes":[]}"#.into());
        }
        Err(e) => return Err(format!("读取分析方案失败：{e}")),
    };
    let mut raw = String::new();
    file.take(MAX_DOCUMENT as u64 + 1)
        .read_to_string(&mut raw)
        .map_err(|e| format!("读取分析方案失败：{e}"))?;
    validate(&raw)?;
    strip_json_bom(&mut raw);
    Ok(raw)
}

pub(super) fn load(ctx: &Context) -> StoreResult<String> {
    let _guard = lock(&EDIT);
    read(ctx)
}

pub(super) fn save(ctx: &Context, payload: &str) -> StoreResult<()> {
    validate(payload)?;
    let _guard = lock(&EDIT);
    read(ctx).map_err(|e| format!("既有分析方案无法读取，已保留原文件：{e}"))?;
    // Write exactly the bytes we validated to avoid serialization size changes.
    atomic_write(&ctx.data_dir.join(FILE), payload.as_bytes())
}
