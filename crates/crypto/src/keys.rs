use super::{Params, Result, decode};
use ed25519_dalek as ed;
use rsa::{
    pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey},
    pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, LineEnding},
    signature::{
        Signer, Verifier,
        hazmat::{PrehashSigner, PrehashVerifier},
    },
    traits::PublicKeyParts,
};
use sha2::{
    Digest,
    digest::{FixedOutputReset, const_oid::AssociatedOid},
};
use sm2::{
    dsa,
    elliptic_curve::{Generate, common::getrandom::SysRng, sec1::ToSec1Point},
    pke,
};
use zeroize::Zeroizing;

const BAD_SIG: &str = "验签失败，签名与数据或公钥不匹配";
const BAD_KEY: &str = "无法识别密钥，请检查 PEM 或 DER 格式";
const SIGN_ERROR: &str = "签名失败，请检查私钥和哈希参数";

pub(super) fn pem_blocks(data: &[u8]) -> Result<Vec<Vec<u8>>> {
    let blocks = pem::parse_many(data).map_err(|_| "PEM 格式无效")?;
    let blocks: Vec<_> = blocks
        .into_iter()
        .filter(|b| b.tag() != "EC PARAMETERS")
        .map(|b| b.into_contents())
        .collect();
    if blocks.is_empty() {
        return Err("没有可解析的 PEM 内容".into());
    }
    Ok(blocks)
}

fn decode_key(raw: &str) -> Result<Vec<u8>> {
    let raw = raw.trim();
    if raw.contains("-----BEGIN") {
        return pem_blocks(raw.as_bytes())?
            .into_iter()
            .next()
            .ok_or_else(|| BAD_KEY.into());
    }
    decode(raw, "hex")
        .or_else(|_| decode(raw, "base64"))
        .map_err(|_| BAD_KEY.to_owned())
}

pub(super) fn der_input(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if let Ok(raw) = std::str::from_utf8(data)
        && let Ok(der) = decode_key(raw)
        && !der.is_empty()
    {
        return der.into();
    }
    data.into()
}

enum Private {
    Rsa(Box<rsa::PrivateKey>),
    P256(p256::SecretKey),
    P384(p384::SecretKey),
    Ed(ed::SigningKey),
    Sm2(sm2::SecretKey),
}

pub(super) enum Public {
    Rsa(rsa::PublicKey),
    P256(p256::PublicKey),
    P384(p384::PublicKey),
    Ed(ed::VerifyingKey),
    Sm2(sm2::PublicKey),
}

impl Private {
    fn parse(der: &[u8]) -> Result<Self> {
        if let Ok(key) =
            rsa::PrivateKey::from_pkcs8_der(der).or_else(|_| rsa::PrivateKey::from_pkcs1_der(der))
        {
            Ok(Self::Rsa(Box::new(key)))
        } else if let Ok(key) = ed::SigningKey::from_pkcs8_der(der) {
            Ok(Self::Ed(key))
        } else if let Ok(key) =
            p256::SecretKey::from_pkcs8_der(der).or_else(|_| p256::SecretKey::from_sec1_der(der))
        {
            Ok(Self::P256(key))
        } else if let Ok(key) =
            p384::SecretKey::from_pkcs8_der(der).or_else(|_| p384::SecretKey::from_sec1_der(der))
        {
            Ok(Self::P384(key))
        } else if let Ok(key) =
            sm2::SecretKey::from_pkcs8_der(der).or_else(|_| sm2::SecretKey::from_sec1_der(der))
        {
            Ok(Self::Sm2(key))
        } else {
            Err("无法识别私钥，支持 PKCS#8、PKCS#1 和 SEC1".into())
        }
    }

    fn for_signing(der: &[u8]) -> Result<Self> {
        match der.len() {
            32 => Ok(Self::Ed(ed::SigningKey::from_bytes(
                der.try_into().map_err(|_| BAD_KEY)?,
            ))),
            64 => ed::SigningKey::from_keypair_bytes(der.try_into().map_err(|_| BAD_KEY)?)
                .map(Self::Ed)
                .map_err(|_| BAD_KEY.into()),
            _ => Self::parse(der),
        }
    }

    fn public(&self) -> Public {
        match self {
            Self::Rsa(k) => Public::Rsa(k.to_public_key()),
            Self::Ed(k) => Public::Ed(k.verifying_key()),
            Self::P256(k) => Public::P256(k.public_key()),
            Self::P384(k) => Public::P384(k.public_key()),
            Self::Sm2(k) => Public::Sm2(k.public_key()),
        }
    }

    fn generate(kind: &str) -> Result<Self> {
        let rng_err = "系统随机数生成失败";
        match kind {
            "RSA-2048" | "RSA-4096" => {
                let bits = if kind == "RSA-2048" { 2048 } else { 4096 };
                let key =
                    rsa::PrivateKey::new(&mut SysRng, bits).map_err(|_| "生成 RSA 密钥失败")?;
                Ok(Self::Rsa(Box::new(key)))
            }
            "ECDSA-P256" => Ok(Self::P256(
                p256::SecretKey::try_generate().map_err(|_| rng_err)?,
            )),
            "ECDSA-P384" => Ok(Self::P384(
                p384::SecretKey::try_generate().map_err(|_| rng_err)?,
            )),
            "Ed25519" => Ok(Self::Ed(
                ed::SigningKey::try_generate().map_err(|_| rng_err)?,
            )),
            "SM2" => Ok(Self::Sm2(
                sm2::SecretKey::try_generate().map_err(|_| rng_err)?,
            )),
            _ => Err("不支持的密钥类型".into()),
        }
    }

    fn export(&self) -> Result<Vec<u8>> {
        let private = match self {
            Self::Rsa(k) => k.to_pkcs8_pem(LineEnding::LF),
            Self::P256(k) => k.to_pkcs8_pem(LineEnding::LF),
            Self::P384(k) => k.to_pkcs8_pem(LineEnding::LF),
            Self::Ed(k) => k.to_pkcs8_pem(LineEnding::LF),
            Self::Sm2(k) => k.to_pkcs8_pem(LineEnding::LF),
        }
        .map_err(|_| "生成 PKCS#8 私钥失败")?;
        let public = match self.public() {
            Public::Rsa(k) => k.to_public_key_pem(LineEnding::LF),
            Public::P256(k) => k.to_public_key_pem(LineEnding::LF),
            Public::P384(k) => k.to_public_key_pem(LineEnding::LF),
            Public::Ed(k) => k.to_public_key_pem(LineEnding::LF),
            Public::Sm2(k) => k.to_public_key_pem(LineEnding::LF),
        }
        .map_err(|_| "生成公钥失败")?;
        let mut out = private.to_string();
        out.push_str(&public);
        match self {
            Self::Sm2(k) => out.push_str(&format!(
                "\n私钥 Hex: {}\n公钥 Hex: {}\n",
                hex::encode(k.to_bytes()),
                hex::encode(k.public_key().to_sec1_point(false).as_bytes())
            )),
            Self::Ed(k) => out.push_str(&format!(
                "\n私钥种子 Hex: {}\n公钥 Hex: {}\n",
                hex::encode(k.as_bytes()),
                hex::encode(k.verifying_key().as_bytes())
            )),
            _ => {}
        }
        Ok(out.into_bytes())
    }
}

impl Public {
    pub(super) fn parse(der: &[u8]) -> Result<Self> {
        let raw = if let Ok(([], cert)) = x509_parser::parse_x509_certificate(der) {
            cert.tbs_certificate.subject_pki.raw
        } else {
            der
        };
        if let Ok(key) = rsa::PublicKey::from_public_key_der(raw)
            .or_else(|_| rsa::PublicKey::from_pkcs1_der(raw))
        {
            Ok(Self::Rsa(key))
        } else if let Ok(key) = ed::VerifyingKey::from_public_key_der(raw) {
            Ok(Self::Ed(key))
        } else if let Ok(key) = p256::PublicKey::from_public_key_der(raw) {
            Ok(Self::P256(key))
        } else if let Ok(key) = p384::PublicKey::from_public_key_der(raw) {
            Ok(Self::P384(key))
        } else if let Ok(key) = sm2::PublicKey::from_public_key_der(raw) {
            Ok(Self::Sm2(key))
        } else {
            Err("无法识别公钥，支持 PKIX、PKCS#1 和 X.509 证书".into())
        }
    }

    fn for_verifying(der: &[u8]) -> Result<Self> {
        if let Ok(raw) = <&[u8; 32]>::try_from(der) {
            return ed::VerifyingKey::from_bytes(raw)
                .map(Self::Ed)
                .map_err(|_| BAD_KEY.into());
        }
        Self::parse(der)
    }

    pub(super) fn describe(&self) -> String {
        fn ec(name: &str, point: &[u8]) -> String {
            let (x, y) = point[1..].split_at(point.len() / 2);
            format!(
                "EC {name}，X={} Y={}",
                hex::encode_upper(x),
                hex::encode_upper(y)
            )
        }
        match self {
            Self::Rsa(k) => format!(
                "RSA {} 位，指数 {}，模数 {}",
                k.size() * 8,
                k.e().to_string_radix_vartime(10),
                hex::encode_upper(k.n_bytes())
            ),
            Self::Ed(k) => format!("Ed25519 {}", hex::encode_upper(k.as_bytes())),
            Self::P256(k) => ec("P-256", k.to_sec1_point(false).as_bytes()),
            Self::P384(k) => ec("P-384", k.to_sec1_point(false).as_bytes()),
            Self::Sm2(k) => ec("SM2", k.to_sec1_point(false).as_bytes()),
        }
    }
}

pub(super) fn describe_key(der: &[u8]) -> Result<String> {
    if let Ok(key) = Public::parse(der) {
        Ok(format!("公钥: {}", key.describe()))
    } else if let Ok(key) = Private::parse(der) {
        Ok(format!("私钥，对应公钥: {}", key.public().describe()))
    } else {
        Err("无法识别证书、CSR、私钥或公钥".into())
    }
}

pub(super) fn run(id: &str, p: &Params, data: &[u8]) -> Result<Vec<u8>> {
    if id == "keypair" {
        return Private::generate(p.get("type"))?.export();
    }
    let key = Zeroizing::new(decode_key(p.get("key"))?);
    if id.starts_with("sm2_") {
        return sm2_op(id, p, &key, data);
    }
    match p.get("hash") {
        "sha256" => standard::<sha2::Sha256>(id, p, &key, data),
        "sha384" => standard::<sha2::Sha384>(id, p, &key, data),
        "sha512" => standard::<sha2::Sha512>(id, p, &key, data),
        "sha1" => standard::<sha1::Sha1>(id, p, &key, data),
        "md5" => standard::<md5::Md5>(id, p, &key, data),
        _ => Err("不支持的哈希算法".into()),
    }
}

fn standard<D: Digest + FixedOutputReset + AssociatedOid>(
    id: &str,
    p: &Params,
    key: &[u8],
    data: &[u8],
) -> Result<Vec<u8>> {
    let padding = p.get("padding");
    match id {
        "rsa_encrypt" => {
            let Public::Rsa(public) = Public::parse(key)? else {
                return Err("需要 RSA 公钥".into());
            };
            if padding == "oaep" {
                public.oaep_encrypt::<D>(data)
            } else {
                public.pkcs1v15_encrypt(data)
            }
            .map_err(|_| "RSA 加密失败，请检查消息长度及填充方式".into())
        }
        "rsa_decrypt" => {
            let Private::Rsa(private) = Private::parse(key)? else {
                return Err("需要 RSA 私钥".into());
            };
            if data.is_empty() || !data.len().is_multiple_of(private.size()) {
                return Err(format!("密文长度必须为 {} 字节的整数倍", private.size()));
            }
            let mut out = Vec::new();
            for chunk in data.chunks_exact(private.size()) {
                let block = if padding == "oaep" {
                    private.oaep_decrypt::<D>(chunk)
                } else {
                    private.pkcs1v15_decrypt(chunk)
                };
                out.extend(block.map_err(|_| "RSA 解密失败")?);
            }
            Ok(out)
        }
        "sign" => match Private::for_signing(key)? {
            Private::Rsa(k) => if padding == "pss" {
                k.pss_sign::<D>(data)
            } else {
                k.pkcs1v15_sign::<D>(data)
            }
            .map_err(|_| SIGN_ERROR.into()),
            Private::P256(k) => {
                let sig: p256::ecdsa::Signature = p256::ecdsa::SigningKey::from(k)
                    .sign_prehash(&D::digest(data))
                    .map_err(|_| SIGN_ERROR)?;
                Ok(sig.to_der().as_bytes().to_vec())
            }
            Private::P384(k) => {
                let sig: p384::ecdsa::Signature = p384::ecdsa::SigningKey::from(k)
                    .sign_prehash(&D::digest(data))
                    .map_err(|_| SIGN_ERROR)?;
                Ok(sig.to_der().as_bytes().to_vec())
            }
            Private::Ed(k) => Ok(k
                .try_sign(data)
                .map_err(|_| SIGN_ERROR)?
                .to_bytes()
                .to_vec()),
            Private::Sm2(_) => Err("请使用 SM2 签名".into()),
        },
        "verify" => {
            let sig = p.bytes("signature")?;
            match Public::for_verifying(key)? {
                Public::Rsa(k) if padding == "pss" => {
                    // Accept both digest-sized and maximum-length PSS salt.
                    let signature =
                        rsa::pss::Signature::try_from(sig.as_slice()).map_err(|_| BAD_SIG)?;
                    rsa::pss::VerifyingKey::<D>::new_with_auto_salt_len(k)
                        .verify(data, &signature)
                        .map_err(|_| BAD_SIG)?;
                }
                Public::Rsa(k) => k.pkcs1v15_verify::<D>(data, &sig).map_err(|_| BAD_SIG)?,
                Public::P256(k) => {
                    let sig = p256::ecdsa::Signature::from_der(&sig).map_err(|_| BAD_SIG)?;
                    p256::ecdsa::VerifyingKey::from(k)
                        .verify_prehash(&D::digest(data), &sig)
                        .map_err(|_| BAD_SIG)?;
                }
                Public::P384(k) => {
                    let sig = p384::ecdsa::Signature::from_der(&sig).map_err(|_| BAD_SIG)?;
                    p384::ecdsa::VerifyingKey::from(k)
                        .verify_prehash(&D::digest(data), &sig)
                        .map_err(|_| BAD_SIG)?;
                }
                Public::Ed(k) => k
                    .verify_strict(data, &ed::Signature::from_slice(&sig).map_err(|_| BAD_SIG)?)
                    .map_err(|_| BAD_SIG)?,
                Public::Sm2(_) => return Err("请使用 SM2 验签".into()),
            }
            Ok("验签通过".as_bytes().to_vec())
        }
        _ => Err("不支持的公钥操作".into()),
    }
}

fn sm2_private(der: &[u8]) -> Result<sm2::SecretKey> {
    if der.len() == 32 {
        return sm2::SecretKey::from_slice(der).map_err(|_| "无效的 SM2 私钥".into());
    }
    let Private::Sm2(key) = Private::parse(der)? else {
        return Err("需要 SM2 私钥".into());
    };
    Ok(key)
}

fn sm2_public(der: &[u8]) -> Result<sm2::PublicKey> {
    if matches!(der.len(), 64 | 65 | 33) {
        let encoded = if der.len() == 64 {
            [&[4], der].concat()
        } else {
            der.to_vec()
        };
        return sm2::PublicKey::from_sec1_bytes(&encoded).map_err(|_| "无效的 SM2 公钥".into());
    }
    let Public::Sm2(key) = Public::parse(der)? else {
        return Err("需要 SM2 公钥".into());
    };
    Ok(key)
}

fn sm2_op(id: &str, p: &Params, key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let uid = p.get("uid");
    let raw = p.get("format") == "raw";
    let der = p.get("order") == "ASN1";
    let mode = if p.get("order") == "C1C2C3" {
        pke::Mode::C1C2C3
    } else {
        pke::Mode::C1C3C2
    };
    match id {
        "sm2_encrypt" => {
            let public = pke::EncryptingKey::new_with_mode(sm2_public(key)?, mode);
            if der {
                public.encrypt_der(&mut SysRng, data)
            } else {
                public.encrypt(&mut SysRng, data)
            }
            .map_err(|_| "SM2 加密失败".into())
        }
        "sm2_decrypt" => {
            let private =
                pke::DecryptingKey::new_with_mode(sm2_private(key)?.to_nonzero_scalar(), mode);
            if der {
                private.decrypt_der(data)
            } else {
                // Some application formats omit the uncompressed point prefix.
                private
                    .decrypt(data)
                    .or_else(|_| private.decrypt(&[&[4], data].concat()))
            }
            .map_err(|_| "SM2 解密失败，请确认密钥和密文格式".into())
        }
        "sm2_sign" => {
            let private = dsa::SigningKey::new(uid, &sm2_private(key)?).map_err(|_| SIGN_ERROR)?;
            let sig: dsa::Signature = private.try_sign(data).map_err(|_| SIGN_ERROR)?;
            Ok(if raw {
                sig.to_vec()
            } else {
                sig.to_der().as_bytes().to_vec()
            })
        }
        "sm2_verify" => {
            let sig = p.bytes("signature")?;
            let sig = if raw {
                dsa::Signature::from_slice(&sig)
            } else {
                dsa::Signature::from_der(&sig)
            }
            .map_err(|_| BAD_SIG)?;
            let public = dsa::VerifyingKey::new(uid, sm2_public(key)?).map_err(|_| BAD_KEY)?;
            public.verify(data, &sig).map_err(|_| BAD_SIG)?;
            Ok("验签通过".as_bytes().to_vec())
        }
        _ => Err("不支持的 SM2 操作".into()),
    }
}
