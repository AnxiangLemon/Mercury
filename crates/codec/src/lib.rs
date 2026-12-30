//! Byte-oriented tools shared by the desktop commands and analysis steps.
#![forbid(unsafe_code)]

mod compression;
mod data;
mod files;
mod hashes;
mod ops;
mod scan;

use base64::{
    Engine, alphabet,
    engine::general_purpose::{GeneralPurpose, NO_PAD, STANDARD_NO_PAD},
};
use mercury_core::Context;
use serde_json::Value;

pub use compression::{decompress, split_grpc_frames};
pub use ops::{list_ops, run_op, run_op_bytes};

pub const METHODS: &[&str] = &[
    "Compress",
    "TryDecompressHex",
    "FormatHex",
    "CalcChecksumsHex",
    "InterpretHex",
    "VarintDecode",
    "VarintEncode",
    "ComputeHashes",
    "ComputeHmac",
    "StartFileHash",
    "CancelFileHash",
    "StartRegexFileScan",
    "CancelRegexFileScan",
    "ExportRegexFileMatchesToPath",
    "ListCodecOps",
    "RunCodecOp",
];

pub fn dispatch(method: &str, args: &[Value], ctx: &Context) -> Result<Value, String> {
    let string = |i: usize| {
        args.get(i)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{method} 第 {} 个参数应为字符串", i + 1))
    };
    let bytes = || decode_hex(string(0)?);
    let job_id = |i: usize| match args.get(i) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) if !id.is_empty() && id.len() <= 128 => Ok(Some(id.as_str())),
        _ => Err("任务编号无效"),
    };
    match method {
        "Compress" => compression::compress(&bytes()?).map(Value::String),
        "TryDecompressHex" => compression::inspect(&bytes()?),
        "FormatHex" => Ok(Value::String(data::format_hex(&bytes()?))),
        "CalcChecksumsHex" => Ok(data::checksums(&bytes()?)),
        "InterpretHex" => Ok(data::interpret(&bytes()?)),
        "VarintDecode" => data::decode_varints(string(0)?, &bytes()?).map(Value::String),
        "VarintEncode" => data::encode_varints(string(0)?).map(Value::String),
        "ComputeHashes" => Ok(hashes::digest(&decode_input(string(0)?, string(1)?)?)),
        "ComputeHmac" => hashes::hmac(
            &decode_input(string(0)?, string(1)?)?,
            &decode_input(string(2)?, string(3)?)?,
        ),
        "StartFileHash" => files::start_hash(ctx, string(0)?, job_id(1)?),
        "CancelFileHash" => files::cancel_hash(job_id(0)?),
        "StartRegexFileScan" => {
            files::start_scan(ctx, string(0)?, string(1)?, string(2)?, job_id(3)?)
        }
        "CancelRegexFileScan" => files::cancel_scan(job_id(0)?),
        "ExportRegexFileMatchesToPath" => {
            files::export(ctx, string(0)?, string(1)?, string(2)?, string(3)?)
        }
        "ListCodecOps" => Ok(Value::Array(list_ops())),
        "RunCodecOp" => run_op(
            string(0)?,
            args.get(1).ok_or("缺少操作参数")?,
            string(2)?,
            string(3)?,
        ),
        _ => Err(format!("未知编解码命令：{method}")),
    }
}

fn decode_hex(input: &str) -> Result<Vec<u8>, String> {
    let compact;
    let raw = if input.as_bytes().iter().any(u8::is_ascii_whitespace) {
        compact = input
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .collect::<Vec<_>>();
        compact.as_slice()
    } else {
        input.as_bytes()
    };
    if raw.is_empty() {
        return Err("空十六进制字符串".into());
    }
    if !raw.len().is_multiple_of(2) {
        return Err("十六进制字符串长度必须为偶数".into());
    }
    hex::decode(raw).map_err(|e| format!("十六进制解码失败：{e}"))
}

fn decode_base64(input: &str, engine: &GeneralPurpose) -> Result<Vec<u8>, String> {
    let mut data: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| match b {
            b'-' => b'+',
            b'_' => b'/',
            _ => b,
        })
        .collect();
    while data.last() == Some(&b'=') {
        data.pop();
    }
    engine
        .decode(data)
        .map_err(|e| format!("Base64 解码失败：{e}"))
}

// Only compatibility-mode operators accept non-zero unused bits in the last symbol.
fn operator_input(input: &str, kind: &str) -> Result<Vec<u8>, String> {
    const LOOSE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        NO_PAD.with_decode_allow_trailing_bits(true),
    );
    if kind == "base64" {
        decode_base64(input, &LOOSE)
    } else {
        decode_input(input, kind)
    }
}

/// Codec inputs accept standard or URL-safe Base64 with optional padding.
pub fn decode_input(input: &str, kind: &str) -> Result<Vec<u8>, String> {
    match kind {
        "text" | "" => Ok(input.as_bytes().to_owned()),
        "hex" => decode_hex(input),
        "base64" => decode_base64(input, &STANDARD_NO_PAD),
        _ => Err(format!("未知输入格式：{kind}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mixed_key_and_data_encodings_match_independent_digest_vectors() {
        // Node's crypto.createHmac over UTF-8 "测", keyed with 00 ff 41.
        let ctx = Context::new(Default::default());
        let mac = dispatch(
            "ComputeHmac",
            &[json!("00 ff 41"), json!("hex"), json!("测"), json!("text")],
            &ctx,
        )
        .unwrap();
        assert_eq!(
            mac,
            json!({
                "md5":"196f3f7c3d3c84d7b40f3bd18df1b3a8",
                "sha1":"33cba66ca05a13e2532bb6425ea070c8cc8e58d2",
                "sha256":"2081a9127f635c3237ca82f48645bad2e815acd5110b0ee6a5a6b89fddce77a1",
                "sha384":"18a181ab947faa2a6bc833d034a6f5f4ffbe46752a6fab9b8b805222ed49e6848cc3f88b969e0efae575a801c8400a85",
                "sha512":"ece898b7f344b315f75afb5b58cf30065decc70863fe1ac248320c240129fd4f4373dc0e13fef35fb7e22a5b33eeff6667a8df6b6d47bb184d5fc2f4261b1fe1",
                "sm3":"c52d9f324b9e0be16d89528e65c60c7ea84ddf9bce0d062883f0963a9f6095ac"
            })
        );
    }

    #[test]
    fn command_types_and_bad_arguments() {
        let ctx = Context::new(Default::default());
        assert_eq!(
            dispatch("FormatHex", &[json!(" 01 \n fF ")], &ctx).unwrap(),
            "01 FF"
        );
        assert!(dispatch("InterpretHex", &[json!("")], &ctx).is_err());
        assert!(dispatch("Compress", &[json!("ab c")], &ctx).is_err());
        assert!(dispatch("ComputeHashes", &[json!("bad!"), json!("hex")], &ctx).is_err());
        assert!(dispatch("RunCodecOp", &[], &ctx).is_err());
        assert_eq!(
            dispatch(
                "RunCodecOp",
                &[json!("reverse"), json!({}), json!("AQI="), json!("base64")],
                &ctx
            )
            .unwrap()["hex"],
            "0201"
        );
        assert_eq!(decode_input("-_ 8\n", "base64").unwrap(), [251, 255]);
        assert_eq!(
            run_op("reverse", &Value::Null, "Zh==", "base64").unwrap()["hex"],
            "66"
        );
        assert!(decode_input("Zh==", "base64").is_err());
    }
}
