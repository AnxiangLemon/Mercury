use crate::{compression::MAX_OUTPUT, decode_input, operator_input, split_grpc_frames};
use ciborium::Value as Binary;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode, percent_encode};
use serde::{Deserialize, Serialize, Serializer, ser::Error};
use serde_json::{Value, json, value::RawValue};
use std::{collections::BTreeMap, io::Cursor, sync::LazyLock};

static OPS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    vec![
        json!({"id":"slice","label":"切片","group":"字节","output":"bytes","params":[
            {"key":"offset","label":"起始","type":"text","default":"0","hint":"负数从末尾算起，支持 0x / 0b / 0o，前导零按八进制"},
            {"key":"length","label":"长度","type":"text","hint":"留空到末尾；负数去掉末尾若干字节"}
        ]}),
        json!({"id":"reverse","label":"字节反转","group":"字节","output":"bytes"}),
        json!({"id":"xor","label":"XOR","group":"字节","output":"bytes","params":[
            {"key":"key","label":"密钥","type":"text","required":true},
            {"key":"keyKind","label":"密钥 编码","type":"select","default":"hex","options":["hex","text","base64"]}
        ]}),
        json!({"id":"url_encode","label":"URL 编码","group":"文本","output":"text"}),
        json!({"id":"url_decode","label":"URL 解码","group":"文本","output":"bytes","params":[
            {"key":"plus","label":"加号","type":"select","default":"space","options":["space","keep"]}
        ]}),
        json!({"id":"json_get","label":"JSON 取字段","group":"文本","output":"text","params":[
            {"key":"path","label":"路径","type":"text","required":true,"hint":"如 data.items[0].payload"}
        ]}),
        json!({"id":"msgpack_decode","label":"MessagePack → JSON","group":"序列化","output":"text"}),
        json!({"id":"msgpack_encode","label":"JSON → MessagePack","group":"序列化","output":"bytes"}),
        json!({"id":"cbor_decode","label":"CBOR → JSON","group":"序列化","output":"text"}),
        json!({"id":"cbor_encode","label":"JSON → CBOR","group":"序列化","output":"bytes"}),
        json!({"id":"grpc_unframe","label":"去 gRPC 帧头","group":"序列化","output":"bytes"}),
        json!({"id":"grpc_frame","label":"加 gRPC 帧头","group":"序列化","output":"bytes"}),
    ]
});

pub fn list_ops() -> Vec<Value> {
    OPS.clone()
}

fn validate(id: &str, p: &Value) -> Result<&'static str, String> {
    let op = OPS
        .iter()
        .find(|v| v["id"] == id)
        .ok_or_else(|| format!("未知操作：{id}"))?;
    let params = op["params"].as_array().map_or(&[][..], Vec::as_slice);
    if let Some(map) = p.as_object() {
        for (key, value) in map {
            let spec = params
                .iter()
                .find(|v| v["key"] == *key)
                .ok_or_else(|| format!("{id} 不支持参数 {key}"))?;
            if !value.is_string()
                || (value != ""
                    && spec["options"]
                        .as_array()
                        .is_some_and(|opts| !opts.contains(value)))
            {
                return Err(format!("参数 {key} 的值无效"));
            }
        }
    } else if !p.is_null() {
        return Err("操作参数必须是对象".into());
    }
    for spec in params {
        let key = spec["key"].as_str().unwrap();
        if spec["required"] == true && p[key].as_str().unwrap_or_default().is_empty() {
            return Err(format!("{id} 缺少参数：{key}"));
        }
    }
    Ok(if op["output"] == "text" {
        "text"
    } else {
        "bytes"
    })
}

pub fn run_op(id: &str, params: &Value, input: &str, kind: &str) -> Result<Value, String> {
    let decoded;
    let bytes = if input.is_empty() || kind == "text" {
        input.as_bytes()
    } else {
        decoded = operator_input(input, kind)?;
        decoded.as_slice()
    };
    let (out, kind) = run_op_bytes(id, params, bytes)?;
    // Move the two potentially large representations directly into the
    // result instead of serializing temporary copies through json!().
    let mut result = json!({"kind":kind,"size":out.len()});
    result["hex"] = hex::encode(&out).into();
    result["text"] = display_text(out).into();
    Ok(result)
}

fn display_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|error| {
        // A contiguous run of invalid bytes is shown as one replacement mark.
        let mut out = String::new();
        let mut previous_invalid = false;
        for chunk in error.as_bytes().utf8_chunks() {
            out.push_str(chunk.valid());
            let invalid = !chunk.invalid().is_empty();
            if invalid && (!previous_invalid || !chunk.valid().is_empty()) {
                out.push('�');
            }
            previous_invalid = invalid;
        }
        out
    })
}

pub fn run_op_bytes(id: &str, p: &Value, data: &[u8]) -> Result<(Vec<u8>, &'static str), String> {
    const URL_ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    let kind = validate(id, p)?;
    let param = |key: &str| p[key].as_str().unwrap_or_default();
    let out = match id {
        "slice" => slice(data, param("offset"), param("length"))?,
        "reverse" => data.iter().rev().copied().collect(),
        "xor" => {
            let key = match param("keyKind") {
                "" | "hex" => {
                    let raw: String = param("key")
                        .chars()
                        .filter(|c| !c.is_whitespace() && *c != ':')
                        .collect();
                    let raw = raw
                        .strip_prefix("0x")
                        .or_else(|| raw.strip_prefix("0X"))
                        .unwrap_or(&raw);
                    decode_input(raw, "hex")?
                }
                kind => operator_input(param("key"), kind)?,
            };
            if key.is_empty() {
                return Err("XOR 密钥不能为空".into());
            }
            data.iter()
                .zip(key.iter().cycle())
                .map(|(a, b)| a ^ b)
                .collect()
        }
        "url_encode" => percent_encode(data, URL_ESCAPE).to_string().into_bytes(),
        "url_decode" => {
            for (i, b) in data.iter().enumerate() {
                if *b == b'%'
                    && !data
                        .get(i + 1..i + 3)
                        .is_some_and(|v| v.iter().all(u8::is_ascii_hexdigit))
                {
                    return Err(format!("URL 转义无效，偏移 {i}"));
                }
            }
            let mut raw = data.to_vec();
            if param("plus") != "keep" {
                for b in &mut raw {
                    if *b == b'+' {
                        *b = b' ';
                    }
                }
            }
            percent_decode(&raw).collect()
        }
        "json_get" => json_get(data, param("path"))?,
        "msgpack_encode" | "cbor_encode" => encode_binary(data, id == "cbor_encode")?,
        "msgpack_decode" | "cbor_decode" => decode_binary(data, id == "cbor_decode")?,
        "grpc_frame" => {
            let len = u32::try_from(data.len()).map_err(|_| "gRPC 消息过长")?;
            [&[0u8][..], &len.to_be_bytes(), data].concat()
        }
        "grpc_unframe" => split_grpc_frames(data)?.concat(),
        _ => return Err(format!("未知操作：{id}")),
    };
    if out.len() > MAX_OUTPUT {
        return Err("输出超过 64 MiB 上限".into());
    }
    Ok((out, kind))
}

fn slice(data: &[u8], offset: &str, length: &str) -> Result<Vec<u8>, String> {
    fn integer(s: &str) -> Result<i64, String> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(0);
        }
        let sign = if s.starts_with('-') { -1 } else { 1 };
        let raw = s.strip_prefix(['-', '+']).unwrap_or(s);
        let (radix, digits) = match raw.as_bytes() {
            [b'0', b'x' | b'X', ..] => (16, &raw[2..]),
            [b'0', b'b' | b'B', ..] => (2, &raw[2..]),
            [b'0', b'o' | b'O', ..] => (8, &raw[2..]),
            [b'0', _, ..] => (8, raw),
            _ => (10, raw),
        };
        let invalid = || format!("无效整数：{s}");
        if raw.starts_with('_')
            || digits.ends_with('_')
            || digits.contains("__")
            || digits.contains(['+', '-'])
        {
            return Err(invalid());
        }
        let value = u32::from_str_radix(&digits.replace('_', ""), radix).map_err(|_| invalid())?;
        i32::try_from(sign * i64::from(value))
            .map(i64::from)
            .map_err(|_| invalid())
    }
    let n = data.len() as i64;
    let mut start = integer(offset)?;
    if start < 0 {
        start += n;
    }
    let size = integer(length)?;
    let end = if length.trim().is_empty() {
        n
    } else if size < 0 {
        n + size
    } else {
        start + size
    };
    data.get(start as usize..end as usize)
        .map(<[u8]>::to_vec)
        .ok_or_else(|| format!("切片范围 [{start}, {end}) 超出数据长度 {n}"))
}

// Preserve decimal digits and exponent notation in both the selected value
// and nested fields. Decoding through f64 would round large identifiers.
struct ExactJson<'a>(&'a RawValue, usize);

impl Serialize for ExactJson<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.1 > 128 {
            return Err(S::Error::custom("JSON 嵌套超过 128 层"));
        }
        let raw = self.0.get();
        let child = |v| ExactJson(v, self.1 + 1);
        match raw.as_bytes().first() {
            Some(b'{') => {
                let obj: BTreeMap<String, &RawValue> =
                    serde_json::from_str(raw).map_err(S::Error::custom)?;
                serializer.collect_map(obj.into_iter().map(|(k, v)| (k, child(v))))
            }
            Some(b'[') => {
                let arr: Vec<&RawValue> = serde_json::from_str(raw).map_err(S::Error::custom)?;
                serializer.collect_seq(arr.into_iter().map(child))
            }
            Some(b'"') => serde_json::from_str::<String>(raw)
                .map_err(S::Error::custom)?
                .serialize(serializer),
            _ => self.0.serialize(serializer),
        }
    }
}

fn json_get(data: &[u8], path: &str) -> Result<Vec<u8>, String> {
    let invalid = |e| format!("JSON 无效：{e}");
    let mut node: &RawValue = serde_json::from_slice(data).map_err(invalid)?;
    let path = path.trim().strip_prefix('$').unwrap_or(path.trim());
    for (depth, field) in path
        .split(['.', '[', ']'])
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        if depth >= 128 {
            return Err("JSON 路径超过 128 层".into());
        }
        let raw = node.get();
        node = match raw.as_bytes().first() {
            Some(b'[') => {
                let array: Vec<&RawValue> = serde_json::from_str(raw).map_err(invalid)?;
                let i = field
                    .parse::<isize>()
                    .map_err(|_| format!("数组下标无效：{field}"))?;
                let idx = if i < 0 { i + array.len() as isize } else { i };
                array.get(idx as usize).copied()
            }
            Some(b'{') => {
                let obj: BTreeMap<String, &RawValue> =
                    serde_json::from_str(raw).map_err(invalid)?;
                obj.get(field).copied()
            }
            _ => None,
        }
        .ok_or_else(|| format!("JSON 路径不存在：{field}"))?;
    }
    if node.get().starts_with('"') {
        return serde_json::from_str::<String>(node.get())
            .map(String::into_bytes)
            .map_err(invalid);
    }
    serde_json::to_vec_pretty(&ExactJson(node, 0)).map_err(|e| e.to_string())
}

// Both wire formats support byte strings, unsigned integers and non-string keys.
// A shared intermediate model avoids coercing these to floating point or arrays.
fn to_binary(v: Value, cbor: bool) -> Binary {
    match v {
        Value::String(s) => match s
            .strip_prefix("hex:")
            .and_then(|rest| hex::decode(rest).ok())
        {
            Some(bytes) => Binary::Bytes(bytes),
            None => Binary::Text(s),
        },
        Value::Array(values) => {
            Binary::Array(values.into_iter().map(|x| to_binary(x, cbor)).collect())
        }
        Value::Object(values) => {
            let mut entries: Vec<_> = values.into_iter().collect();
            entries.sort_unstable_by(|(a, _), (b, _)| {
                if cbor {
                    (a.len(), a).cmp(&(b.len(), b))
                } else {
                    a.cmp(b)
                }
            });
            Binary::Map(
                entries
                    .into_iter()
                    .map(|(k, v)| (Binary::Text(k), to_binary(v, cbor)))
                    .collect(),
            )
        }
        Value::Bool(v) => Binary::Bool(v),
        Value::Null => Binary::Null,
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.into()
            } else if let Some(u) = n.as_u64() {
                u.into()
            } else {
                Binary::Float(n.as_f64().unwrap_or_default())
            }
        }
    }
}

fn to_json(v: Binary) -> Result<Value, String> {
    Ok(match v {
        Binary::Null => Value::Null,
        Binary::Bool(b) => b.into(),
        Binary::Integer(n) => {
            let i = i128::from(n);
            if let Ok(s) = i64::try_from(i) {
                s.into()
            } else if let Ok(u) = u64::try_from(i) {
                u.into()
            } else {
                i.to_string().into()
            }
        }
        Binary::Text(s) => s.into(),
        Binary::Float(f) if f.is_finite() => f.into(),
        Binary::Float(f) => f.to_string().into(),
        Binary::Bytes(bytes) => format!("hex:{}", hex::encode(bytes)).into(),
        Binary::Tag(tag, v) => json!({"tag":tag,"value":to_json(*v)?}),
        Binary::Array(items) => {
            Value::Array(items.into_iter().map(to_json).collect::<Result<_, _>>()?)
        }
        Binary::Map(entries) => {
            let mut obj = serde_json::Map::new();
            for (key, val) in entries {
                let key = match to_json(key)? {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                if obj.insert(key, to_json(val)?).is_some() {
                    return Err("转换为 JSON 时键名重复".into());
                }
            }
            Value::Object(obj)
        }
        _ => return Err("不支持的序列化类型".into()),
    })
}

fn encode_binary(data: &[u8], cbor: bool) -> Result<Vec<u8>, String> {
    let value = to_binary(
        serde_json::from_slice(data).map_err(|e| format!("JSON 无效：{e}"))?,
        cbor,
    );
    if cbor {
        let mut out = Vec::new();
        ciborium::into_writer(&value, &mut out).map_err(|e| e.to_string())?;
        Ok(out)
    } else {
        rmp_serde::to_vec(&value).map_err(|e| e.to_string())
    }
}

fn decode_binary(data: &[u8], cbor: bool) -> Result<Vec<u8>, String> {
    let mut reader = Cursor::new(data);
    let v = if cbor {
        ciborium::de::from_reader_with_recursion_limit(&mut reader, 64)
            .map_err(|e| format!("CBOR 解析失败：{e}"))?
    } else {
        let mut decoder = rmp_serde::Deserializer::new(&mut reader);
        decoder.set_max_depth(64);
        Binary::deserialize(&mut decoder).map_err(|e| format!("MessagePack 解析失败：{e}"))?
    };
    if reader.position() != data.len() as u64 {
        return Err("消息后还有多余数据".into());
    }
    serde_json::to_vec_pretty(&to_json(v)?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_accepts_prefixed_offsets_and_rejects_bad_separators() {
        let bytes = b"0123456789abcdef";
        for offset in ["010", "0o10", "0B1000", "0x_8", "+8", "-0b1_000"] {
            assert_eq!(slice(bytes, offset, "0b11").unwrap(), b"89a");
        }
        for bad in ["08", "-+1", "0x_", "__1", "2_", "3__0", "0b2"] {
            assert!(slice(bytes, bad, "1").is_err(), "{bad}");
        }
    }

    #[test]
    fn json_get_preserves_numeric_lexemes_in_scalars_and_subtrees() {
        let input =
            br#"{"list":[{"x":18446744073709551616012,"d":[0.12345678901234567890,1e+22]}]}"#;
        assert_eq!(
            json_get(input, "$.list[-1].x").unwrap(),
            b"18446744073709551616012"
        );
        assert_eq!(
            json_get(input, "list.0.d").unwrap(),
            b"[\n  0.12345678901234567890,\n  1e+22\n]"
        );
    }

    #[test]
    fn byte_and_text_vectors() {
        let binary = run_op("reverse", &Value::Null, "ff004180ff", "hex").unwrap();
        assert_eq!(binary["text"], "�A\0�");
        assert_eq!(binary["hex"], "ff804100ff");
        for (id, params, hex, expected) in [
            (
                "slice",
                json!({"offset":"0x2","length":"-1"}),
                "0011223344",
                "2233",
            ),
            ("slice", json!({"offset":"-2"}), "0011223344", "3344"),
            ("xor", json!({"key":"0xff:00"}), "0f0f0f", "f00ff0"),
            (
                "grpc_unframe",
                json!({}),
                "0000000002080100000000020802",
                "08010802",
            ),
            ("url_decode", json!({}), "612b62", "612062"),
            ("url_decode", json!({"plus":"keep"}), "612b62", "612b62"),
            ("url_decode", json!({}), "253030254646", "00ff"),
        ] {
            let out = run_op(id, &params, hex, "hex").unwrap();
            assert_eq!(out["kind"], "bytes");
            assert_eq!(out["hex"], expected);
            assert_eq!(out["size"], expected.len() / 2);
        }
        assert_eq!(
            run_op("url_encode", &json!({}), "a b/中", "text").unwrap()["text"],
            "a%20b%2F%E4%B8%AD"
        );
        let doc = r#"{"data":{"items":[0,{"id":9007199254740993}]}}"#;
        let out = run_op(
            "json_get",
            &json!({"path":"$.data.items[-1].id"}),
            doc,
            "text",
        )
        .unwrap();
        assert_eq!(out["text"], "9007199254740993");
        assert_eq!(out["kind"], "text");
    }

    #[test]
    fn binary_formats_preserve_bytes_and_exact_integers() {
        let value = json!({"b":"hex:00ff","n":[1,-2,1.5,u64::MAX,null,true]});
        for codec in ["msgpack", "cbor"] {
            let bytes = run_op_bytes(
                &format!("{codec}_encode"),
                &Value::Null,
                value.to_string().as_bytes(),
            )
            .unwrap()
            .0;
            let decoded = run_op_bytes(&format!("{codec}_decode"), &Value::Null, &bytes)
                .unwrap()
                .0;
            assert_eq!(serde_json::from_slice::<Value>(&decoded).unwrap(), value);
        }
        let msg = "82a161cd01c8a162c403000102";
        assert_eq!(
            run_op("msgpack_decode", &Value::Null, msg, "hex").unwrap()["text"],
            "{\n  \"a\": 456,\n  \"b\": \"hex:000102\"\n}"
        );
        let source = r#"{"a":456,"b":"hex:000102"}"#;
        assert_eq!(
            run_op("msgpack_encode", &Value::Null, source, "text").unwrap()["hex"],
            msg
        );
        assert_eq!(
            run_op("cbor_encode", &Value::Null, source, "text").unwrap()["hex"],
            "a261611901c8616243000102"
        );
    }

    #[test]
    fn reject_invalid_params_or_ambiguous_input() {
        for (id, params, input) in [
            ("nope", json!({}), ""),
            ("reverse", json!({"bad":"1"}), ""),
            ("slice", json!({"offset":"-9"}), "ab"),
            ("slice", json!({"offset":"1","length":"-3"}), "abc"),
            ("xor", json!({"keyKind":"text"}), ""),
            ("xor", json!({"key":"zz"}), ""),
            ("url_decode", json!({}), "%Q0"),
            ("url_decode", json!({"plus":"other"}), ""),
            ("json_get", json!({"path":"[-2]"}), "[1]"),
            ("json_get", json!({"path":"id"}), r#"{"id":1}{}"#),
            ("cbor_encode", json!({}), "{}{}"),
        ] {
            assert!(run_op(id, &params, input, "text").is_err(), "{id}");
        }
        for (id, hex) in [
            ("cbor_decode", "a0a0"),
            ("msgpack_decode", "81"),
            ("cbor_decode", "a2616101616102"),
        ] {
            assert!(run_op(id, &json!({}), hex, "hex").is_err(), "{id}");
        }
    }

    #[test]
    fn all_registered_ids_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for op in OPS.iter() {
            assert!(seen.insert(op["id"].as_str().unwrap()));
            assert!(op["output"] == "text" || op["output"] == "bytes");
        }
    }
}
