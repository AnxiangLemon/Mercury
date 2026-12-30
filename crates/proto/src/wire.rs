//! Borrow raw slices while walking a message, preserving the actual wire bytes.
use prost::encoding::{WireType, decode_key, decode_varint, encoded_len_varint, key_len};

pub(super) const MAX_DEPTH: usize = 64;
const MAX_FIELDS: usize = 100_000;

#[derive(Default)]
pub(super) struct Budget {
    fields: usize,
    display_bytes: usize,
}

impl Budget {
    pub fn charge(&mut self, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("Protobuf 展开超过 64 层上限".into());
        }
        self.fields += 1;
        if self.fields > MAX_FIELDS {
            return Err("Protobuf 展开超过 100000 个字段上限".into());
        }
        Ok(())
    }

    pub fn reserve_display(&mut self, bytes: usize) -> Result<(), String> {
        self.display_bytes += bytes;
        if self.display_bytes > crate::MAX_BYTES {
            return Err("Protobuf 展开后的文本超过 64 MiB 上限".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Atom<'a> {
    Varint(u64, &'a [u8]),
    Fixed32(&'a [u8; 4]),
    Fixed64(&'a [u8; 8]),
    Bytes(&'a [u8]),
}

#[derive(Clone, Copy)]
pub(super) struct Raw<'a> {
    pub number: u32,
    pub tag: &'a [u8],
    pub value: Atom<'a>,
}

pub(super) fn next<'a>(rest: &mut &'a [u8], offset: usize) -> Result<Raw<'a>, String> {
    let start = *rest;
    let (number, wire) =
        decode_key(rest).map_err(|e| format!("偏移 {offset}: 无效字段标记 ({e})"))?;
    let tag = &start[..start.len() - rest.len()];
    let truncated = || format!("偏移 {offset}: 字段 {number} 截断或无效");
    let value = match wire {
        WireType::Varint => {
            let bytes = *rest;
            let value = decode_varint(rest).map_err(|_| truncated())?;
            Atom::Varint(value, &bytes[..bytes.len() - rest.len()])
        }
        WireType::ThirtyTwoBit => {
            let (value, tail) = rest.split_first_chunk().ok_or_else(truncated)?;
            *rest = tail;
            Atom::Fixed32(value)
        }
        WireType::SixtyFourBit => {
            let (value, tail) = rest.split_first_chunk().ok_or_else(truncated)?;
            *rest = tail;
            Atom::Fixed64(value)
        }
        WireType::LengthDelimited => {
            let len = decode_varint(rest).map_err(|_| truncated())?;
            let len = usize::try_from(len).map_err(|_| truncated())?;
            Atom::Bytes(rest.split_off(..len).ok_or_else(truncated)?)
        }
        _ => return Err(format!("偏移 {offset}: 不支持的 wire type {}", wire as u8)),
    };
    Ok(Raw { number, tag, value })
}

/// Never guess a partially valid byte field to be a nested message. When the
/// editor will re-encode it, require canonical keys, lengths and varints too.
pub(super) fn is_message(mut rest: &[u8], canonical: bool) -> bool {
    if rest.len() < 2 {
        return false;
    }
    let mut count = 0;
    while !rest.is_empty() {
        count += 1;
        if count > MAX_FIELDS {
            // The normal decoder will stop at the shared budget.
            return true;
        }
        let before = rest.len();
        let Ok(raw) = next(&mut rest, 0) else {
            return false;
        };
        if canonical {
            let value_len = match raw.value {
                Atom::Varint(value, _) => encoded_len_varint(value),
                Atom::Fixed32(_) => 4,
                Atom::Fixed64(_) => 8,
                Atom::Bytes(bytes) => encoded_len_varint(bytes.len() as u64) + bytes.len(),
            };
            if key_len(raw.number) + value_len != before - rest.len() {
                return false;
            }
        }
    }
    true
}

pub(super) fn unzigzag(raw: u64) -> i64 {
    ((raw >> 1) as i64) ^ -((raw & 1) as i64)
}
