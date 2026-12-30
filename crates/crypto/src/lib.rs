//! Local cryptography for the Crypto pane and the data processing pipeline.
//! Legacy algorithms are here for file compatibility. No keys are persisted.
#![forbid(unsafe_code)]

mod catalog;
mod digests;
mod inspect;
mod keys;
mod symmetric;

use base64::{
    Engine as _, alphabet,
    engine::general_purpose::{GeneralPurpose, NO_PAD, STANDARD_NO_PAD},
};
use catalog::{OPS, Params};
use mercury_core::Context;
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;
const LIMIT: usize = 64 << 20;

pub const METHODS: &[&str] = &["SymmetricEncrypt", "SymmetricDecrypt"];

pub fn dispatch(method: &str, args: &[Value], _ctx: &Context) -> Result<Value> {
    let encrypt = match method {
        "SymmetricEncrypt" => true,
        "SymmetricDecrypt" => false,
        _ => return Err(format!("未知加密命令 {method}")),
    };
    let raw = args.first().ok_or("缺少对称加密参数")?;
    let params: symmetric::Form = match raw {
        Value::String(s) => serde_json::from_str(s),
        _ => serde_json::from_value(raw.clone()),
    }
    .map_err(|_| "对称加密参数格式错误")?;
    params.run(encrypt)
}

pub fn list_ops() -> Vec<Value> {
    OPS.iter().map(|op| json!(op)).collect()
}

pub fn run_op(id: &str, params: &Value, input: &str, kind: &str) -> Result<Value> {
    let input = decode_operator(input, kind)?;
    let (out, output) = run_bytes(id, params, &input)?;
    Ok(json!({
        "kind": output,
        "hex": hex::encode(&out),
        "text": String::from_utf8_lossy(&out),
        "size": out.len()
    }))
}

/// Avoid a Hex and UTF-8 round trip when the next pipeline stage needs bytes.
pub fn run_bytes(id: &str, params: &Value, input: &[u8]) -> Result<(Vec<u8>, &'static str)> {
    let op = OPS
        .iter()
        .find(|op| op.id == id)
        .ok_or_else(|| format!("未知操作 {id}"))?;
    let p = Params::resolve(op, params)?;
    if input.len() > LIMIT {
        return Err("输入超过 64 MiB 上限".into());
    }
    let out = match id {
        "symmetric_decrypt" | "symmetric_encrypt" => {
            symmetric::transform(id == "symmetric_encrypt", &p, input)
        }
        "rc4" | "chacha20" | "chacha20poly1305_encrypt" | "chacha20poly1305_decrypt" => {
            symmetric::stream(id, &p, input)
        }
        "hash" | "hmac" | "pbkdf2" | "hkdf" => digests::run(id, &p, input),
        "asn1_decode" => inspect::asn1(input).map(String::into_bytes),
        "x509_parse" => inspect::describe(input).map(String::into_bytes),
        _ => keys::run(id, &p, input),
    }?;
    if out.len() > LIMIT {
        return Err("输出超过 64 MiB 上限".into());
    }
    Ok((out, op.output))
}

fn clean_base64(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            x => x,
        })
        .collect()
}

fn decode_operator(raw: &str, kind: &str) -> Result<Vec<u8>> {
    // Match the Codec pipeline for legacy recipes, without changing key-file parsing.
    const LOOSE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        NO_PAD.with_decode_allow_trailing_bits(true),
    );
    if kind == "base64" {
        LOOSE
            .decode(clean_base64(raw).trim_end_matches('='))
            .map_err(|_| "Base64 编码无效".into())
    } else {
        decode(raw, kind)
    }
}

fn decode(raw: &str, kind: &str) -> Result<Vec<u8>> {
    match kind {
        "text" | "utf8" | "" => Ok(raw.as_bytes().to_vec()),
        "hex" => {
            let clean: String = raw
                .chars()
                .filter(|c| !c.is_ascii_whitespace() && *c != ':')
                .collect();
            let digits = clean
                .strip_prefix("0x")
                .or_else(|| clean.strip_prefix("0X"))
                .unwrap_or(&clean);
            hex::decode(digits).map_err(|_| "Hex 必须由成对的十六进制数字组成".into())
        }
        "base64" => STANDARD_NO_PAD
            .decode(clean_base64(raw).trim_end_matches('='))
            .map_err(|_| "Base64 编码无效".into()),
        _ => Err(format!("未知输入编码 {kind}")),
    }
}
