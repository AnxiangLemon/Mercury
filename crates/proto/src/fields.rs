use crate::wire::{self, Atom, Budget, Raw, unzigzag};
use prost::encoding::{MAX_TAG, WireType, encode_key, encode_varint};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;

#[derive(Copy, Clone, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Varint,
    Sint,
    Fixed32,
    Fixed64,
    Float,
    Double,
    String,
    Bytes,
    Message,
}

impl Kind {
    fn wire_type(self) -> WireType {
        match self {
            Self::Varint | Self::Sint => WireType::Varint,
            Self::Fixed32 | Self::Float => WireType::ThirtyTwoBit,
            Self::Fixed64 | Self::Double => WireType::SixtyFourBit,
            Self::String | Self::Bytes | Self::Message => WireType::LengthDelimited,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(super) struct Field {
    number: u32,
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    value: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fields: Vec<Self>,
}

impl Field {
    fn new(number: u32, kind: Kind, value: impl Into<String>) -> Self {
        Self {
            number,
            kind,
            value: value.into(),
            fields: Vec::new(),
        }
    }

    fn interpret(
        raw: Raw<'_>,
        target: Option<Kind>,
        depth: usize,
        budget: &mut Budget,
    ) -> Result<Self, String> {
        let n = raw.number;
        Ok(match (raw.value, target) {
            (Atom::Varint(v, _), Some(Kind::Sint)) => {
                Self::new(n, Kind::Sint, unzigzag(v).to_string())
            }
            (Atom::Varint(v, _), _) => Self::new(n, Kind::Varint, (v as i64).to_string()),
            (Atom::Fixed32(b), Some(Kind::Float)) => {
                Self::new(n, Kind::Float, f32::from_le_bytes(*b).to_string())
            }
            (Atom::Fixed32(b), _) => {
                Self::new(n, Kind::Fixed32, u32::from_le_bytes(*b).to_string())
            }
            (Atom::Fixed64(b), Some(Kind::Double)) => {
                Self::new(n, Kind::Double, f64::from_le_bytes(*b).to_string())
            }
            (Atom::Fixed64(b), _) => {
                Self::new(n, Kind::Fixed64, u64::from_le_bytes(*b).to_string())
            }
            (Atom::Bytes(b), Some(Kind::Bytes)) => Self::new(n, Kind::Bytes, hex::encode(b)),
            (Atom::Bytes(b), Some(Kind::String)) => Self::new(
                n,
                Kind::String,
                std::str::from_utf8(b).map_err(|_| "内容不是有效 UTF-8")?,
            ),
            (Atom::Bytes(b), wanted) => {
                if matches!(wanted, Some(Kind::Message)) || wire::is_message(b, true) {
                    Self {
                        number: n,
                        kind: Kind::Message,
                        fields: decode_level(b, depth + 1, budget)?,
                        value: String::new(),
                    }
                } else if let Ok(text) = std::str::from_utf8(b) {
                    Self::new(n, Kind::String, text)
                } else {
                    Self::new(n, Kind::Bytes, hex::encode(b))
                }
            }
        })
    }

    fn append(&self, out: &mut Vec<u8>, depth: usize, budget: &mut Budget) -> Result<(), String> {
        budget.charge(depth)?;
        if !(1..=MAX_TAG).contains(&self.number) {
            return Err(format!("字段编号无效: {}", self.number));
        }
        encode_key(self.number, self.kind.wire_type(), out);
        let text = self.value.trim();
        match self.kind {
            Kind::Varint => encode_varint(integer(text, 64, false)?, out),
            Kind::Sint => {
                let value = integer(text, 64, true)? as i64;
                encode_varint(((value << 1) ^ (value >> 63)) as u64, out);
            }
            Kind::Fixed32 => {
                out.extend_from_slice(&(integer(text, 32, false)? as u32).to_le_bytes())
            }
            Kind::Fixed64 => out.extend_from_slice(&integer(text, 64, false)?.to_le_bytes()),
            Kind::Float => out.extend_from_slice(&(float(text, true)? as f32).to_le_bytes()),
            Kind::Double => out.extend_from_slice(&float(text, false)?.to_le_bytes()),
            Kind::String | Kind::Bytes | Kind::Message => {
                let payload: Cow<'_, [u8]> = match self.kind {
                    Kind::Message => Cow::Owned(encode_level(&self.fields, depth + 1, budget)?),
                    Kind::Bytes => {
                        let compact = text.split_whitespace().collect::<String>();
                        Cow::Owned(hex::decode(compact).map_err(|e| format!("Hex 无效: {e}"))?)
                    }
                    _ => Cow::Borrowed(self.value.as_bytes()),
                };
                encode_varint(payload.len() as u64, out);
                out.extend_from_slice(&payload);
            }
        }
        Ok(())
    }
}

fn digits_without_separators(text: &str, radix: u32) -> Result<Cow<'_, str>, String> {
    if !text.contains('_') {
        return Ok(Cow::Borrowed(text));
    }
    let bytes = text.as_bytes();
    let digit = |b: &u8| (*b as char).is_digit(radix);
    for (i, byte) in bytes.iter().enumerate() {
        if *byte == b'_'
            && (i == 0 || !digit(&bytes[i - 1]) || !bytes.get(i + 1).is_some_and(digit))
        {
            return Err("数字分隔符应位于数字之间".into());
        }
    }
    Ok(Cow::Owned(text.replace('_', "")))
}

fn float(text: &str, single: bool) -> Result<f64, String> {
    let literal = digits_without_separators(text, 10)?;
    let value = if single {
        f64::from(literal.parse::<f32>().map_err(|e| e.to_string())?)
    } else {
        literal.parse::<f64>().map_err(|e| e.to_string())?
    };
    let abs = text.strip_prefix(['-', '+']).unwrap_or(text);
    if value.is_infinite()
        && !abs.eq_ignore_ascii_case("inf")
        && !abs.eq_ignore_ascii_case("infinity")
    {
        return Err("超出浮点数范围".into());
    }
    Ok(value)
}

fn integer(text: &str, bits: u32, signed_only: bool) -> Result<u64, String> {
    let negative = text.starts_with('-');
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    // A leading zero denotes octal in existing field editor expressions.
    let (radix, prefix) = match unsigned.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, true),
        [b'0', b'o' | b'O', ..] => (8, true),
        [b'0', b'b' | b'B', ..] => (2, true),
        [b'0', ..] => (8, false),
        _ => (10, false),
    };
    let digits = if prefix {
        unsigned[2..].strip_prefix('_').unwrap_or(&unsigned[2..])
    } else {
        unsigned
    };
    if digits.starts_with(['-', '+']) {
        return Err("整数符号无效".into());
    }
    let digits = digits_without_separators(digits, radix)?;
    let value = u64::from_str_radix(&digits, radix).map_err(|e| format!("整数无效: {e}"))?;
    let sign_bit = 1u64 << (bits - 1);
    if negative {
        if value > sign_bit {
            return Err(format!("超出 {bits} 位有符号整数范围"));
        }
        return Ok(value.wrapping_neg());
    }
    if (signed_only && value >= sign_bit) || (bits < 64 && value >= (1u64 << bits)) {
        return Err(format!("超出 {bits} 位整数范围"));
    }
    Ok(value)
}

fn decode_level(data: &[u8], depth: usize, budget: &mut Budget) -> Result<Vec<Field>, String> {
    let mut rest = data;
    let mut result = Vec::new();
    while !rest.is_empty() {
        budget.charge(depth)?;
        let offset = data.len() - rest.len();
        let raw = wire::next(&mut rest, offset)?;
        result.push(Field::interpret(raw, None, depth, budget)?);
    }
    Ok(result)
}

pub(super) fn decode(data: &[u8]) -> Result<Vec<Field>, String> {
    decode_level(data, 0, &mut Budget::default())
}

fn encode_level(fields: &[Field], depth: usize, budget: &mut Budget) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for field in fields {
        field
            .append(&mut out, depth, budget)
            .map_err(|e| format!("字段 {}: {e}", field.number))?;
        if out.len() > crate::MAX_BYTES {
            return Err("Protobuf 编码超过 64 MiB 上限".into());
        }
    }
    Ok(out)
}

pub(super) fn encode(fields: &[Field]) -> Result<Vec<u8>, String> {
    encode_level(fields, 0, &mut Budget::default())
}

pub(super) fn convert(input: &str, to: &str) -> Result<Value, String> {
    let field: Field = serde_json::from_str(input).map_err(|e| format!("字段无效: {e}"))?;
    let target: Kind = serde_json::from_value(Value::String(to.to_owned()))
        .map_err(|_| format!("未知类型: {to}"))?;
    let bytes = encode(std::slice::from_ref(&field))?;
    let result = if target.wire_type() == field.kind.wire_type() {
        let raw = wire::next(&mut bytes.as_slice(), 0)?;
        Field::interpret(raw, Some(target), 0, &mut Budget::default())?
    } else {
        let default = if target.wire_type() == WireType::LengthDelimited {
            ""
        } else {
            "0"
        };
        Field::new(field.number, target, default)
    };
    serde_json::to_value(result).map_err(|e| e.to_string())
}
