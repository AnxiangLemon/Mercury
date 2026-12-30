use crc::{CRC_16_IBM_3740, CRC_16_MODBUS, CRC_32_ISO_HDLC, Crc};
use serde_json::{Value, json};
use std::fmt::{Display, LowerExp, Write};
use std::net::Ipv4Addr;

pub fn format_hex(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(data.len() * 3);
    for (i, byte) in data.iter().enumerate() {
        if i != 0 {
            out.push(if i % 16 == 0 { '\n' } else { ' ' });
        }
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 15)] as char);
    }
    out
}

fn row(name: &str, value: impl Display, raw: u64, width: usize) -> Value {
    json!({"name":name,"value":value.to_string(),"hex":format!("0x{raw:0width$X}")})
}

pub fn checksums(data: &[u8]) -> Value {
    let mut rows = Vec::with_capacity(7);
    let mut add = |name, v, width| rows.push(row(name, v, v, width));
    let (xor, sum) = data
        .iter()
        .fold((0u8, 0u16), |(x, s), &b| (x ^ b, s.wrapping_add(b.into())));
    add(
        "CRC32",
        Crc::<u32>::new(&CRC_32_ISO_HDLC).checksum(data).into(),
        8,
    );
    add(
        "CRC16/MODBUS",
        Crc::<u16>::new(&CRC_16_MODBUS).checksum(data).into(),
        4,
    );
    add(
        "CRC16/CCITT-FALSE",
        Crc::<u16>::new(&CRC_16_IBM_3740).checksum(data).into(),
        4,
    );
    add("Adler32", adler2::adler32_slice(data).into(), 8);
    add("XOR8", xor.into(), 2);
    add("SUM8", (sum as u8).into(), 2);
    add("SUM16", sum.into(), 4);
    json!({"rows":rows})
}

fn float(value: impl Display + LowerExp) -> String {
    let exp = format!("{value:e}");
    match exp.as_str() {
        "inf" => "+Inf".into(),
        "-inf" => "-Inf".into(),
        _ => {
            if let Some((mantissa, exponent)) = exp.split_once('e')
                && let Ok(power) = exponent.parse::<i32>()
                && !(-4..6).contains(&power)
            {
                return format!("{mantissa}e{power:+03}");
            }
            value.to_string()
        }
    }
}

fn numeric_rows(rows: &mut Vec<Value>, data: &[u8], width: usize) {
    let mut be = [0u8; 8];
    let mut le = [0u8; 8];
    be[8 - data.len()..].copy_from_slice(data);
    le[..data.len()].copy_from_slice(data);
    let bits = width * 8;
    let values = [
        ("BE", u64::from_be_bytes(be)),
        ("LE", u64::from_le_bytes(le)),
    ];
    for (endian, v) in values {
        rows.push(row(&format!("UInt{bits} {endian}"), v, v, width * 2));
    }
    for (endian, v) in values {
        let signed = ((v << (64 - bits)) as i64) >> (64 - bits);
        rows.push(row(&format!("Int{bits} {endian}"), signed, v, width * 2));
    }
    if data.len() == width && width >= 4 {
        for (endian, v) in values {
            let val = if width == 4 {
                float(f32::from_bits(v as u32))
            } else {
                float(f64::from_bits(v))
            };
            rows.push(row(&format!("Float{bits} {endian}"), val, v, width * 2));
        }
    }
}

pub fn interpret(data: &[u8]) -> Value {
    let n = data.len();
    let mut preview = format_hex(&data[..n.min(16)]);
    if n > 16 {
        preview.push_str(" …");
    } else if matches!(n, 3 | 5..=7) {
        write!(
            &mut preview,
            "（补零至 {} 字节，原 {n}）",
            n.next_power_of_two()
        )
        .unwrap();
    }
    let mut rows = Vec::new();
    match data {
        [] => (),
        [b] => {
            rows.push(row("UInt8", b, (*b).into(), 2));
            rows.push(row("Int8", *b as i8, (*b).into(), 2));
        }
        [_, _] => numeric_rows(&mut rows, data, 2),
        _ => {
            numeric_rows(&mut rows, &data[..n.min(4)], 4);
            if let Ok(ip) = <[u8; 4]>::try_from(data) {
                rows.push(row(
                    "IPv4",
                    Ipv4Addr::from(ip),
                    u32::from_be_bytes(ip).into(),
                    8,
                ));
            } else if n > 4 {
                numeric_rows(&mut rows, &data[..n.min(8)], 8);
            }
        }
    }
    json!({"hexPreview":preview,"rows":rows})
}

pub fn encode_varints(text: &str) -> Result<String, String> {
    let mut out = Vec::new();
    for num in text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
    {
        let mut value: u64 = num
            .parse()
            .map_err(|_| format!("无效的无符号整数：{num}"))?;
        while value >= 0x80 {
            out.push((value as u8) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }
    if out.is_empty() {
        return Err("没有待编码的整数".into());
    }
    Ok(hex::encode_upper(out))
}

pub fn decode_varints(text: &str, data: &[u8]) -> Result<String, String> {
    let encoded = if text.bytes().any(|c| matches!(c, b'A'..=b'F')) {
        hex::encode_upper(data)
    } else {
        hex::encode(data)
    };
    let mut out = String::new();
    let mut start = 0;
    let mut value = 0u64;
    for (i, &byte) in data.iter().enumerate() {
        if i - start == 9 && byte > 1 {
            return Err(format!("偏移 {start} 处的 Varint 超出 64 位整数范围"));
        }
        value |= ((byte & 0x7f) as u64) << (7 * (i - start));
        if byte < 128 {
            if start != 0 {
                out.push('\n');
            }
            write!(
                &mut out,
                "{} {{val={}}}",
                &encoded[start * 2..(i + 1) * 2],
                value as i64
            )
            .unwrap();
            value = 0;
            start = i + 1;
        }
    }
    if start == 0 {
        return Err("没有完整的 Varint".into());
    }
    if start < data.len() {
        write!(&mut out, "\n{} {{incomplete}}", &encoded[start * 2..]).unwrap();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_varints_and_hex_case() {
        assert_eq!(
            encode_varints("150, 12805, 503520192").unwrap(),
            "96018564C0B78CF001"
        );
        let decode = |s: &str| decode_varints(s, &hex::decode(s).unwrap());
        assert_eq!(
            decode("ca247267").unwrap(),
            "ca24 {val=4682}\n72 {val=114}\n67 {val=103}"
        );
        assert_eq!(
            decode("CA2480").unwrap(),
            "CA24 {val=4682}\n80 {incomplete}"
        );
        assert!(decode("FFFFFFFFFFFFFFFFFF02").is_err());
        assert!(decode("80").is_err());
        assert!(
            decode("FFFFFFFFFFFFFFFFFF01")
                .unwrap()
                .ends_with("{val=-1}")
        );
    }

    #[test]
    fn endianness_padding_and_preview() {
        let r = interpret(&[1, 0, 0, 19]);
        assert_eq!(
            r["rows"][0],
            json!({"name":"UInt32 BE","value":"16777235","hex":"0x01000013"})
        );
        assert_eq!(r["rows"][1]["value"], "318767105");
        assert_eq!(r["rows"][6]["value"], "1.0.0.19");
        assert_eq!(
            interpret(&[0x12, 0x34, 0x56])["hexPreview"],
            "12 34 56（补零至 4 字节，原 3）"
        );
        assert_eq!(interpret(&[255; 2])["rows"][2]["value"], "-1");
        assert_eq!(
            interpret(&[0x3f, 0x80, 0, 0])["rows"][5]["value"],
            "4.6006e-41"
        );
        assert_eq!(
            interpret(&[0, 0, 0, 0, 0, 0, 240, 63])["rows"][11]["value"],
            "1"
        );
        assert_eq!(
            format_hex(&[0xab; 17]),
            format!("{}AB\nAB", "AB ".repeat(15))
        );
    }

    #[test]
    fn crc_standard_check_values() {
        let r = checksums(b"123456789");
        for (i, val) in [
            "0xCBF43926",
            "0x4B37",
            "0x29B1",
            "0x091E01DE",
            "0x31",
            "0xDD",
            "0x01DD",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(r["rows"][i]["hex"], *val);
        }
    }
}
