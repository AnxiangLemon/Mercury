use crate::wire::{self, Atom, Budget, Raw, unzigzag};
use prost::encoding::decode_varint;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Serialize)]
pub(super) struct Node {
    id: String,
    label: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<Self>,
}

impl Node {
    fn leaf(label: String) -> Self {
        Self {
            id: format!("N{}", NEXT_ID.fetch_add(1, Ordering::Relaxed)),
            label,
            children: Vec::new(),
        }
    }
}

fn float_hint(value: f64) -> String {
    if value == 0.0 || (1e-10..=1e15).contains(&value.abs()) {
        format!(", float={value:.6}")
    } else {
        String::new()
    }
}

fn packed(data: &[u8], depth: usize, budget: &mut Budget) -> Result<Option<Vec<Node>>, String> {
    // Only count confirmed packed elements against the shared expansion
    // budget. Opaque data can have a very long prefix of valid varints.
    let mut rest = data;
    let mut small = 0;
    let mut count = 0;
    while !rest.is_empty() {
        let Ok(value) = decode_varint(&mut rest) else {
            return Ok(None);
        };
        let value = value as i64;
        if value > 1_000_000 {
            return Ok(None);
        }
        small += usize::from(value < 128);
        count += 1;
    }
    if count < 2 || small > count / 3 {
        return Ok(None);
    }
    let mut nodes = Vec::new();
    rest = data;
    while !rest.is_empty() {
        budget.charge(depth)?;
        let before = rest;
        let value = decode_varint(&mut rest).map_err(|e| e.to_string())? as i64;
        let raw = &before[..before.len() - rest.len()];
        nodes.push(Node::leaf(format!(
            "{} {{val={value}}}",
            hex::encode_upper(raw)
        )));
    }
    Ok(Some(nodes))
}

fn payload(data: &[u8], depth: usize, budget: &mut Budget) -> Result<Vec<Node>, String> {
    let len = data.len();
    let length_node = || Node::leaf(format!("{{len={len}}}"));
    if wire::is_message(data, false) {
        let mut children = vec![length_node()];
        children.extend(parse_level(data, depth + 1, budget)?);
        return Ok(children);
    }
    let text = if !data.is_empty()
        && let Ok(utf8) = std::str::from_utf8(data)
    {
        // JSON string escaping keeps embedded NULs safe on the Windows clipboard.
        // Charge the escaped size before allocating a potentially large label.
        let escaped: usize = utf8
            .bytes()
            .map(|byte| match byte {
                b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
                0..=31 => 6,
                _ => 1,
            })
            .sum();
        budget.reserve_display(escaped + 2)?;
        format!(
            ", str={}",
            serde_json::to_string(utf8).map_err(|e| e.to_string())?
        )
    } else if let Some(items) = packed(data, depth, budget)? {
        let mut children = vec![length_node()];
        children.extend(items);
        return Ok(children);
    } else {
        String::new()
    };
    budget.reserve_display(len * 2)?;
    Ok(vec![Node::leaf(format!(
        "{{len={len}, data={}{text}}}",
        hex::encode_upper(data)
    ))])
}

fn make_node(raw: Raw<'_>, depth: usize, budget: &mut Budget) -> Result<Node, String> {
    let prefix = format!("{} ({})", hex::encode_upper(raw.tag), raw.number);
    Ok(match raw.value {
        Atom::Varint(v, bytes) => {
            let signed = v as i64;
            let zigzag = if signed > 1 {
                format!(", zigzag={}", unzigzag(v))
            } else {
                String::new()
            };
            Node::leaf(format!(
                "{prefix} [Varint] {{hex={}, val={signed}{zigzag}}}",
                hex::encode_upper(bytes)
            ))
        }
        Atom::Fixed32(bytes) => {
            let v = u32::from_le_bytes(*bytes);
            let hint = float_hint(f32::from_bits(v) as f64);
            Node::leaf(format!(
                "{prefix} [32-bit] {{hex={}, val={v}{hint}}}",
                hex::encode_upper(bytes)
            ))
        }
        Atom::Fixed64(bytes) => {
            let v = u64::from_le_bytes(*bytes);
            let hint = float_hint(f64::from_bits(v));
            Node::leaf(format!(
                "{prefix} [64-bit] {{hex={}, val={v}{hint}}}",
                hex::encode_upper(bytes)
            ))
        }
        Atom::Bytes(data) => {
            let mut node = Node::leaf(format!("{prefix} [Length-delimited]"));
            node.children = payload(data, depth, budget)?;
            node
        }
    })
}

fn parse_level(data: &[u8], depth: usize, budget: &mut Budget) -> Result<Vec<Node>, String> {
    let mut rest = data;
    let mut nodes = Vec::new();
    while !rest.is_empty() {
        budget.charge(depth)?;
        let offset = data.len() - rest.len();
        let raw = wire::next(&mut rest, offset)?;
        nodes.push(make_node(raw, depth, budget)?);
    }
    Ok(nodes)
}

pub(super) fn parse(data: &[u8], frames: Option<&[Vec<u8>]>) -> Result<Vec<Node>, String> {
    let mut budget = Budget::default();
    let Some(messages) = frames else {
        return parse_level(data, 0, &mut budget);
    };
    let mut nodes = Vec::new();
    for (i, frame) in messages.iter().enumerate() {
        budget.charge(0)?;
        let mut node = Node::leaf(format!("gRPC 消息 {} {{len={}}}", i + 1, frame.len()));
        node.children = parse_level(frame, 0, &mut budget)?;
        nodes.push(node);
    }
    Ok(nodes)
}

pub(super) fn as_text(nodes: &[Node]) -> Result<String, String> {
    fn append(nodes: &[Node], depth: usize, out: &mut String) -> Result<(), String> {
        for node in nodes {
            if out.len() + 4 * depth + node.label.len() + 1 > crate::MAX_BYTES {
                return Err("Protobuf 文本超过 64 MiB 上限".into());
            }
            if !out.is_empty() {
                out.push('\n');
            }
            for _ in 0..depth {
                out.push_str("    ");
            }
            out.push_str(&node.label);
            append(&node.children, depth + 1, out)?;
        }
        Ok(())
    }
    let mut out = String::new();
    append(nodes, 0, &mut out)?;
    Ok(out)
}
