use super::{
    Result,
    keys::{self, Public},
};
use asn1_rs::{Any, Class, FromDer, Tag};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    fmt::Write,
    net::{Ipv4Addr, Ipv6Addr},
};
use x509_parser::prelude::{
    GeneralName, ParsedExtension, SubjectAlternativeName, SubjectPublicKeyInfo,
    X509CertificationRequest, oid_registry, oid2sn, parse_x509_certificate,
};

const MAX_DUMP: usize = 16 << 20;

pub fn asn1(input: &[u8]) -> Result<String> {
    if input.is_empty() {
        return Err("ASN.1 数据为空".into());
    }
    let der = keys::der_input(input);
    let mut out = String::new();
    dump(&mut out, &der, 0, 0)?;
    Ok(out)
}

fn dump(out: &mut String, mut data: &[u8], depth: usize, mut offset: usize) -> Result<()> {
    if depth > 32 {
        return Err("ASN.1 嵌套超过 32 层".into());
    }
    while !data.is_empty() {
        let (rest, any) =
            Any::from_der(data).map_err(|_| format!("偏移 {offset} 处 ASN.1 无效"))?;
        let size = data.len() - rest.len();
        let value = any.data;
        let start = offset + size - value.len();
        let tag = any.tag();
        let name = tag_name(any.class(), tag);
        write!(
            out,
            "{offset:6}: {}{name} ({})",
            "  ".repeat(depth),
            value.len()
        )
        .map_err(|_| "ASN.1 输出失败")?;
        if any.header.constructed() {
            out.push('\n');
            dump(out, value, depth + 1, start)?;
        } else {
            if value.len() > MAX_DUMP.saturating_sub(out.len()) / 2 {
                return Err("ASN.1 结构过大".into());
            }
            writeln!(out, " {}", primitive(&any)).map_err(|_| "ASN.1 输出失败")?;
            // Some OCTET STRING and BIT STRING values encapsulate another DER sequence.
            if any.class() == Class::Universal && matches!(tag, Tag::BitString | Tag::OctetString) {
                let skip = usize::from(tag == Tag::BitString);
                if let Some(inner @ [0x30, _, _, ..]) = value.get(skip..) {
                    let pos = out.len();
                    if dump(out, inner, depth + 1, start + skip).is_err() {
                        out.truncate(pos);
                    }
                }
            }
        }
        if out.len() > MAX_DUMP {
            return Err("ASN.1 结构过大".into());
        }
        data = rest;
        offset += size;
    }
    Ok(())
}

fn tag_name(class: Class, tag: Tag) -> String {
    match class {
        Class::ContextSpecific => format!("[{}]", tag.0),
        Class::Application => format!("[APPLICATION {}]", tag.0),
        Class::Private => format!("[PRIVATE {}]", tag.0),
        Class::Universal => match tag {
            Tag::Boolean => "BOOLEAN",
            Tag::Integer => "INTEGER",
            Tag::BitString => "BIT STRING",
            Tag::OctetString => "OCTET STRING",
            Tag::Null => "NULL",
            Tag::Oid => "OID",
            Tag::Enumerated => "ENUMERATED",
            Tag::Utf8String => "UTF8String",
            Tag::Sequence => "SEQUENCE",
            Tag::Set => "SET",
            Tag::NumericString => "NumericString",
            Tag::PrintableString => "PrintableString",
            Tag::TeletexString => "T61String",
            Tag::Ia5String => "IA5String",
            Tag::UtcTime => "UTCTime",
            Tag::GeneralizedTime => "GeneralizedTime",
            Tag::VisibleString => "VisibleString",
            Tag::BmpString => "BMPString",
            _ => return format!("TAG {}", tag.0),
        }
        .into(),
    }
}

fn primitive(any: &Any) -> String {
    if any.class() == Class::Universal {
        match any.tag() {
            Tag::Integer if any.data.len() <= 16 => {
                if let Ok(n) = any.as_i128() {
                    return n.to_string();
                }
            }
            Tag::Oid => {
                if let Ok(oid) = any.as_oid() {
                    return oid.to_id_string();
                }
            }
            Tag::Utf8String
            | Tag::PrintableString
            | Tag::Ia5String
            | Tag::UtcTime
            | Tag::GeneralizedTime
            | Tag::NumericString => {
                if let Ok(s) = std::str::from_utf8(any.data) {
                    return format!("{s:?}");
                }
            }
            _ => {}
        }
    }
    hex::encode_upper(any.data)
}

pub fn describe(input: &[u8]) -> Result<String> {
    if input.windows(10).any(|w| w == b"-----BEGIN") {
        let blocks = keys::pem_blocks(input)?;
        let mut out = String::new();
        for der in blocks {
            let description = describe_der(&der)?;
            if !out.is_empty() {
                out.push_str("\n\n")
            }
            out.push_str(&description);
            if out.len() > MAX_DUMP {
                return Err("证书内容过大".into());
            }
        }
        Ok(out)
    } else {
        describe_der(&keys::der_input(input))
    }
}

fn describe_der(data: &[u8]) -> Result<String> {
    if let Ok(([], cert)) = parse_x509_certificate(data) {
        let spki = cert.public_key();
        let pin = STANDARD.encode(Sha256::digest(spki.raw));
        let alg = &cert.signature_algorithm.algorithm;
        let algorithm = oid2sn(alg, oid_registry())
            .map(str::to_owned)
            .unwrap_or_else(|_| alg.to_id_string());
        let names = cert
            .subject_alternative_name()
            .map_err(|_| "备用名称扩展无效")?
            .map(|ext| alt_names(ext.value))
            .unwrap_or_default();
        return Ok(format!(
            "X.509 证书\n主题: {}\n颁发者: {}\n序列号: {}\n有效期: {} 至 {}\n签名算法: {algorithm}\n公钥: {}\nCA: {}\n备用名称: {names}\nSHA-1 指纹: {}\nSHA-256 指纹: {}\nSPKI Pin: sha256/{pin}",
            cert.subject(),
            cert.issuer(),
            hex::encode_upper(cert.raw_serial()),
            cert.validity().not_before,
            cert.validity().not_after,
            describe_public(spki),
            cert.is_ca(),
            hex::encode_upper(Sha1::digest(data)),
            hex::encode_upper(Sha256::digest(data))
        ));
    }
    if let Ok(([], csr)) = X509CertificationRequest::from_der(data) {
        let info = &csr.certification_request_info;
        let names = csr
            .requested_extensions()
            .and_then(|mut exts| {
                exts.find_map(|e| {
                    if let ParsedExtension::SubjectAlternativeName(names) = e {
                        Some(alt_names(names))
                    } else {
                        None
                    }
                })
            })
            .unwrap_or_default();
        return Ok(format!(
            "证书签名请求\n主题: {}\n公钥: {}\n备用名称: {names}",
            info.subject,
            describe_public(&info.subject_pki)
        ));
    }
    keys::describe_key(data)
}

fn describe_public(spki: &SubjectPublicKeyInfo) -> String {
    Public::parse(spki.raw)
        .map(|key| key.describe())
        .unwrap_or_else(|_| spki.algorithm.algorithm.to_id_string())
}

fn alt_names(names: &SubjectAlternativeName) -> String {
    names
        .general_names
        .iter()
        .filter_map(|name| match name {
            GeneralName::DNSName(host) => Some((*host).to_owned()),
            GeneralName::IPAddress(ip) if ip.len() == 4 => <[u8; 4]>::try_from(*ip)
                .ok()
                .map(|bytes| Ipv4Addr::from(bytes).to_string()),
            GeneralName::IPAddress(ip) => <[u8; 16]>::try_from(*ip)
                .ok()
                .map(|bytes| Ipv6Addr::from(bytes).to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(", ")
}
