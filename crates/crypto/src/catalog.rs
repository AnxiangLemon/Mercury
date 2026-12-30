//! Operation metadata used both by the forms and by the parameter validator.
use crate::{Result, decode_operator};
use serde::Serialize;
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock};

type Label = &'static str;
pub(super) static OPS: LazyLock<Vec<Op>> = LazyLock::new(catalog);

#[derive(Serialize)]
pub(super) struct Op {
    pub id: Label,
    label: Label,
    group: Label,
    pub output: Label,
    params: Vec<Param>,
}

#[derive(Clone, Serialize, Default)]
struct Param {
    key: Label,
    label: Label,
    #[serde(rename = "type")]
    kind: Label,
    default: Label,
    required: bool,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    options: &'static [Label],
    #[serde(skip_serializing_if = "str::is_empty")]
    hint: Label,
}

fn text(key: Label, label: Label, default: Label) -> Param {
    Param {
        key,
        label,
        default,
        kind: "text",
        ..Default::default()
    }
}

fn select(key: Label, label: Label, default: Label, options: &'static [Label]) -> Param {
    Param {
        kind: "select",
        options,
        ..text(key, label, default)
    }
}

fn key(label: Label) -> Param {
    Param {
        kind: "multiline",
        required: true,
        hint: "PEM 或 DER 的 Hex / Base64，SM2、Ed25519 也支持原始 Hex",
        ..text("key", label, "")
    }
}

fn add_bytes(params: &mut Vec<Param>, key: Label, label: Label, required: bool, default: Label) {
    let (key_kind, kind_label) = match key {
        "key" => ("keyKind", "密钥 编码"),
        "nonce" => ("nonceKind", "Nonce 编码"),
        "aad" => ("aadKind", "AAD 编码"),
        "iv" => ("ivKind", "IV 编码"),
        "salt" => ("saltKind", "盐 编码"),
        "info" => ("infoKind", "Info 编码"),
        _ => unreachable!(),
    };
    params.push(Param {
        required,
        ..text(key, label, "")
    });
    params.push(select(
        key_kind,
        kind_label,
        default,
        &["hex", "text", "base64"],
    ));
}

fn catalog() -> Vec<Op> {
    let mut ops = Vec::new();
    let mut add = |group, id, label, output, params| {
        ops.push(Op {
            id,
            label,
            group,
            output,
            params,
        });
    };

    let mut symmetric = vec![
        select(
            "algorithm",
            "算法",
            "AES-128",
            &["AES-128", "AES-192", "AES-256", "SM4", "DES", "3DES"],
        ),
        select(
            "mode",
            "模式",
            "CBC",
            &["ECB", "CBC", "CFB", "OFB", "CTR", "GCM"],
        ),
        select("padding", "填充", "pkcs7", &["pkcs7", "zero", "none"]),
    ];
    add_bytes(&mut symmetric, "key", "密钥", true, "hex");
    add_bytes(&mut symmetric, "iv", "IV", false, "hex");
    add_bytes(&mut symmetric, "aad", "AAD", false, "hex");
    add(
        "加解密",
        "symmetric_decrypt",
        "对称解密 AES/SM4/DES",
        "bytes",
        symmetric.clone(),
    );
    add(
        "加解密",
        "symmetric_encrypt",
        "对称加密 AES/SM4/DES",
        "bytes",
        symmetric,
    );
    let mut stream = vec![];
    add_bytes(&mut stream, "key", "密钥", true, "hex");
    let mut rc4 = stream.clone();
    rc4.push(Param {
        hint: "RC4-drop[n]",
        ..text("drop", "丢弃字节", "0")
    });
    add("加解密", "rc4", "RC4", "bytes", rc4);
    add_bytes(&mut stream, "nonce", "Nonce", true, "hex");
    let mut chacha = stream.clone();
    chacha.push(text("counter", "计数器", "0"));
    add("加解密", "chacha20", "ChaCha20", "bytes", chacha);
    add_bytes(&mut stream, "aad", "AAD", false, "hex");
    add(
        "加解密",
        "chacha20poly1305_decrypt",
        "ChaCha20-Poly1305 解密",
        "bytes",
        stream.clone(),
    );
    add(
        "加解密",
        "chacha20poly1305_encrypt",
        "ChaCha20-Poly1305 加密",
        "bytes",
        stream,
    );

    let hash = |default| {
        select(
            "hash",
            "哈希",
            default,
            &["md5", "sha1", "sha256", "sha384", "sha512", "sm3"],
        )
    };
    let mut mac = vec![];
    add_bytes(&mut mac, "key", "密钥", true, "text");
    mac.push(hash("sha256"));
    let mut pbkdf = vec![];
    add_bytes(&mut pbkdf, "salt", "盐", true, "hex");
    pbkdf.extend([
        hash("sha256"),
        text("iterations", "迭代次数", "10000"),
        text("length", "输出字节", "32"),
    ]);
    let mut hkdf = vec![];
    add_bytes(&mut hkdf, "salt", "盐", false, "hex");
    add_bytes(&mut hkdf, "info", "Info", false, "text");
    hkdf.extend([hash("sha256"), text("length", "输出字节", "32")]);
    add(
        "摘要与派生",
        "hash",
        "哈希（含 SM3）",
        "bytes",
        vec![hash("sm3")],
    );
    add("摘要与派生", "hmac", "HMAC（含 SM3）", "bytes", mac);
    add(
        "摘要与派生",
        "pbkdf2",
        "PBKDF2（输入为口令）",
        "bytes",
        pbkdf,
    );
    add("摘要与派生", "hkdf", "HKDF（输入为 IKM）", "bytes", hkdf);

    let types = select(
        "type",
        "类型",
        "SM2",
        &[
            "SM2",
            "RSA-2048",
            "RSA-4096",
            "ECDSA-P256",
            "ECDSA-P384",
            "Ed25519",
        ],
    );
    add(
        "公钥算法",
        "keypair",
        "生成密钥对（忽略输入）",
        "text",
        vec![types],
    );
    let order = select("order", "密文格式", "C1C3C2", &["C1C3C2", "C1C2C3", "ASN1"]);
    let uid = text("uid", "用户 ID", "1234567812345678");
    let format = select("format", "签名格式", "asn1", &["asn1", "raw"]);
    let signature = |mut fields: Vec<Param>| {
        fields.push(Param {
            required: true,
            ..text("signature", "签名", "")
        });
        fields.push(select(
            "signatureKind",
            "签名 编码",
            "hex",
            &["hex", "base64"],
        ));
        fields
    };
    add(
        "公钥算法",
        "sm2_encrypt",
        "SM2 公钥加密",
        "bytes",
        vec![key("公钥"), order.clone()],
    );
    add(
        "公钥算法",
        "sm2_decrypt",
        "SM2 私钥解密",
        "bytes",
        vec![key("私钥"), order],
    );
    add(
        "公钥算法",
        "sm2_sign",
        "SM2 签名",
        "bytes",
        vec![key("私钥"), uid.clone(), format.clone()],
    );
    add(
        "公钥算法",
        "sm2_verify",
        "SM2 验签",
        "text",
        signature(vec![key("公钥"), uid, format]),
    );
    let std_hash = select(
        "hash",
        "哈希",
        "sha256",
        &["md5", "sha1", "sha256", "sha384", "sha512"],
    );
    let crypt_padding = select("padding", "填充", "pkcs1v15", &["pkcs1v15", "oaep"]);
    let sign_padding = select("padding", "RSA 填充", "pkcs1v15", &["pkcs1v15", "pss"]);
    add(
        "公钥算法",
        "rsa_encrypt",
        "RSA 公钥加密",
        "bytes",
        vec![key("公钥"), crypt_padding.clone(), std_hash.clone()],
    );
    add(
        "公钥算法",
        "rsa_decrypt",
        "RSA 私钥解密",
        "bytes",
        vec![key("私钥"), crypt_padding, std_hash.clone()],
    );
    add(
        "公钥算法",
        "sign",
        "签名 RSA/ECDSA/Ed25519",
        "bytes",
        vec![key("私钥"), sign_padding.clone(), std_hash.clone()],
    );
    add(
        "公钥算法",
        "verify",
        "验签 RSA/ECDSA/Ed25519",
        "text",
        signature(vec![key("公钥或证书"), sign_padding, std_hash]),
    );
    add("序列化", "asn1_decode", "ASN.1 DER 结构", "text", vec![]);
    add("序列化", "x509_parse", "证书 / 密钥解析", "text", vec![]);
    ops
}

pub(super) struct Params<'a>(HashMap<Label, &'a str>);

impl<'a> Params<'a> {
    pub fn resolve(spec: &Op, supplied: &'a Value) -> Result<Self> {
        let obj = match supplied {
            Value::Null => None,
            Value::Object(map) => Some(map),
            _ => return Err("操作参数应为对象".into()),
        };
        if let Some(obj) = obj {
            for (key, value) in obj {
                if !spec.params.iter().any(|p| p.key == key) {
                    return Err(format!("{} 不支持参数 {key}", spec.label));
                }
                if !value.is_string() {
                    return Err(format!("参数 {key} 应为字符串"));
                }
            }
        }
        let mut result = HashMap::new();
        for p in &spec.params {
            let value = obj
                .and_then(|o| o.get(p.key))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(p.default);
            if p.required && value.is_empty() {
                return Err(format!("{} 缺少参数 {}", spec.label, p.label));
            }
            if !p.options.is_empty() && !p.options.contains(&value) {
                return Err(format!(
                    "{} 的 {} 只能是 {}",
                    spec.label,
                    p.label,
                    p.options.join(" / ")
                ));
            }
            result.insert(p.key, value);
        }
        Ok(Self(result))
    }

    pub fn get(&self, key: &str) -> &str {
        self.0.get(key).copied().unwrap_or_default()
    }

    pub fn bytes(&self, key: &str) -> Result<Vec<u8>> {
        let raw = self.get(key);
        let bytes = decode_operator(raw, self.get(&format!("{key}Kind")))
            .map_err(|e| format!("参数 {key} 编码无效，{e}"))?;
        if !raw.is_empty() && bytes.is_empty() {
            return Err(format!("参数 {key} 解码后为空"));
        }
        Ok(bytes)
    }

    pub fn number(&self, key: &str, min: u32, max: u32) -> Result<u32> {
        let raw = self.get(key).trim();
        let raw = raw.strip_prefix('+').unwrap_or(raw);
        // Older recipes use automatic radix detection, including leading-zero octal.
        let (radix, digits) = match raw.as_bytes() {
            [b'0', b'x' | b'X', ..] => (16, &raw[2..]),
            [b'0', b'b' | b'B', ..] => (2, &raw[2..]),
            [b'0', b'o' | b'O', ..] => (8, &raw[2..]),
            [b'0', _, ..] => (8, raw),
            _ => (10, raw),
        };
        let invalid = || format!("参数 {key} 必须是非负整数");
        if raw.starts_with('_')
            || digits.ends_with('_')
            || digits.contains("__")
            || digits.contains(['+', '-'])
        {
            return Err(invalid());
        }
        let n = u32::from_str_radix(&digits.replace('_', ""), radix).map_err(|_| invalid())?;
        if !(min..=max).contains(&n) {
            return Err(format!("参数 {key} 需在 {min}–{max} 之间"));
        }
        Ok(n)
    }
}
