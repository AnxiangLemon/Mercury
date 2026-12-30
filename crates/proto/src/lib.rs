//! Offline Protobuf schema registry, editable wire fields and a tree viewer.
#![forbid(unsafe_code)]

mod fields;
mod schema;
mod tree;
mod wire;

use mercury_core::Context;
use serde::Deserialize;
use serde_json::{Value, json};

pub use schema::{decode_json, descriptor_pool, encode_json};

pub const METHODS: &[&str] = &[
    "UnPbByHex",
    "ConvertProtoField",
    "DecodeProto",
    "EncodeProto",
    "GetProtoSchemas",
    "ImportProtoSchemas",
    "RemoveProtoSchema",
];

const MAX_BYTES: usize = 64 << 20;

fn decode_hex(input: &str) -> Result<Vec<u8>, String> {
    if input.len() > MAX_BYTES * 2
        && input.bytes().filter(|b| !b.is_ascii_whitespace()).count() > MAX_BYTES * 2
    {
        return Err("Protobuf 输入超过 64 MiB 上限".into());
    }
    mercury_codec::decode_input(input, "hex")
}

// A valid field number cannot start with 0x00 or 0x01. Keep malformed frames
// distinguishable from unframed messages, including the empty-frame case.
fn frames(data: &[u8]) -> Result<Option<Vec<Vec<u8>>>, String> {
    if data.is_empty() {
        return Err("Protobuf 输入为空".into());
    }
    if data.len() > MAX_BYTES {
        return Err("Protobuf 输入超过 64 MiB 上限".into());
    }
    if data[0] > 1 {
        return Ok(None);
    }
    mercury_codec::split_grpc_frames(data).map(Some)
}

/// Return the viewer's JSON tree and plain text without touching the clipboard.
pub fn unpb(data: &[u8]) -> Result<(String, String), String> {
    let messages = frames(data)?;
    let nodes = tree::parse(data, messages.as_deref())?;
    let text = tree::as_text(&nodes)?;
    let output = serde_json::to_string(&nodes).map_err(|e| e.to_string())?;
    Ok((output, text))
}

/// Analysis schemes accept either raw protobuf or a sequence of gRPC frames.
pub fn decode_text(ctx: &Context, data: &[u8], message: &str) -> Result<String, String> {
    if data.is_empty() && !message.is_empty() {
        return Ok(decode_json(&descriptor_pool(ctx)?, message, data)?.0);
    }
    let messages = frames(data)?;
    if message.is_empty() {
        return tree::as_text(&tree::parse(data, messages.as_deref())?);
    }
    let pool = descriptor_pool(ctx)?;
    match messages {
        None => Ok(decode_json(&pool, message, data)?.0),
        Some(items) => {
            let mut result = String::new();
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    result.push('\n');
                }
                result.push_str(&decode_json(&pool, message, item)?.0);
                if result.len() > MAX_BYTES {
                    return Err("Protobuf 输出超过 64 MiB 上限".into());
                }
            }
            Ok(result)
        }
    }
}

fn decode(ctx: &Context, input: &str, message: &str, index: i64) -> Result<Value, String> {
    // The command palette starts a new typed message with an empty body. Let
    // the descriptor supply its actual JSON default (e.g. Timestamp or Value).
    // Whitespace or malformed user selections must still fail before editing.
    let data = if input.is_empty() && !message.is_empty() {
        Vec::new()
    } else {
        decode_hex(input)?
    };
    let messages = if data.is_empty() {
        None
    } else {
        frames(&data)?
    };
    let count = messages.as_ref().map_or(0, Vec::len);
    let payload = match &messages {
        Some(items) => items[index.clamp(0, count as i64 - 1) as usize].as_slice(),
        None => data.as_slice(),
    };

    let (text, unknown, fields) = if message.is_empty() {
        (String::new(), 0, fields::decode(payload)?)
    } else {
        let (text, unknown) = decode_json(&descriptor_pool(ctx)?, message, payload)?;
        (text, unknown, Vec::new())
    };
    Ok(json!({
        "message": message, "json": text, "fields": fields,
        "unknown": unknown, "frames": count,
    }))
}

#[derive(Deserialize)]
struct Document {
    #[serde(default)]
    message: String,
    #[serde(default)]
    json: String,
    #[serde(default)]
    fields: Option<Vec<fields::Field>>,
}

fn encode(ctx: &Context, doc: Document, framed: bool) -> Result<Value, String> {
    let payload = if doc.message.is_empty() {
        fields::encode(doc.fields.as_deref().unwrap_or_default())?
    } else {
        encode_json(&descriptor_pool(ctx)?, &doc.message, &doc.json)?
    };
    if payload.len() > MAX_BYTES {
        return Err("Protobuf 输出超过 64 MiB 上限".into());
    }
    let hex = if framed {
        format!("00{:08x}{}", payload.len(), hex::encode(payload))
    } else {
        hex::encode(payload)
    };
    Ok(Value::String(hex))
}

pub fn dispatch(method: &str, args: &[Value], ctx: &Context) -> Result<Value, String> {
    let string = |i: usize| {
        args.get(i)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{method} 第 {} 个参数需要文本", i + 1))
    };
    match method {
        "UnPbByHex" => {
            let (json, text) = unpb(&decode_hex(string(0)?)?)?;
            Ok(Value::Object(
                [
                    ("json".into(), Value::String(json)),
                    ("text".into(), Value::String(text)),
                ]
                .into_iter()
                .collect(),
            ))
        }
        "ConvertProtoField" => fields::convert(string(0)?, string(1)?),
        "DecodeProto" => decode(
            ctx,
            string(0)?,
            string(1)?,
            args.get(2).and_then(Value::as_i64).unwrap_or(0),
        ),
        "EncodeProto" => {
            let value = args.first().ok_or("缺少 Protobuf 文档")?;
            let doc =
                Document::deserialize(value).map_err(|e| format!("无效 Protobuf 文档: {e}"))?;
            encode(
                ctx,
                doc,
                args.get(1).and_then(Value::as_bool).unwrap_or(false),
            )
        }
        "GetProtoSchemas" => Ok(schema::info(ctx)),
        "RemoveProtoSchema" => schema::remove(ctx, string(0)?),
        "ImportProtoSchemas" => {
            schema::import(ctx, args.first().and_then(Value::as_bool).unwrap_or(false))
        }
        _ => Err(format!("未知 Protobuf 操作: {method}")),
    }
}

#[cfg(test)]
mod tests;
