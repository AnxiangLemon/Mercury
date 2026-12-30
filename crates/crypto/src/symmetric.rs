use super::{LIMIT, Params, Result, clean_base64, decode};
use aes::{Aes128, Aes192, Aes256};
use aes_gcm::{
    AesGcm,
    aead::{Aead, Nonce, Payload},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cipher::{
    BlockCipherDecrypt, BlockCipherEncrypt, BlockModeDecrypt, BlockModeEncrypt, KeyInit, KeyIvInit,
    StreamCipher, StreamCipherSeek,
    block_padding::{NoPadding, Pkcs7},
    consts::U12,
};
use des::{Des, TdesEde3};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sm4::Sm4;
use zeroize::Zeroizing;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Form {
    algorithm: String,
    mode: String,
    padding: String,
    key: String,
    key_kind: String,
    iv: String,
    iv_kind: String,
    aad: String,
    aad_kind: String,
    tag: String,
    tag_kind: String,
    data: String,
    data_kind: String,
    output: String,
}

fn key_size(algorithm: &str) -> Result<usize> {
    match algorithm {
        "AES-128" | "SM4" => Ok(16),
        "AES-192" | "3DES" => Ok(24),
        "AES-256" => Ok(32),
        "DES" => Ok(8),
        _ => Err(format!("不支持的算法 {algorithm}")),
    }
}

fn format_output(data: &[u8], kind: &str) -> Result<String> {
    match kind {
        "" | "hex" => Ok(hex::encode(data)),
        "base64" => Ok(STANDARD.encode(data)),
        "utf8" => String::from_utf8(data.to_vec())
            .map_err(|_| "结果不是合法 UTF-8 文本，请改用 Hex 或 Base64 输出".into()),
        _ => Err("未知输出格式".into()),
    }
}

fn decode_field(label: &str, raw: &str, kind: &str) -> Result<Vec<u8>> {
    // Padding is optional, but when supplied on the form it must be complete.
    let value = if kind == "base64" && raw.contains('=') {
        STANDARD
            .decode(clean_base64(raw))
            .map_err(|_| "Base64 编码无效".to_string())
    } else {
        decode(raw, kind)
    };
    value.map_err(|e| format!("{label} 编码无效，{e}"))
}

impl Form {
    pub fn run(self, encrypt: bool) -> Result<Value> {
        let algorithm = self.algorithm.trim().to_ascii_uppercase();
        let mode = self.mode.trim().to_ascii_uppercase();
        let padding = self.padding.trim().to_ascii_lowercase();
        let output = self.output.to_ascii_lowercase();
        let key_len = key_size(&algorithm)?;
        let key_kind = self.key_kind.to_ascii_lowercase();
        let mut key = Zeroizing::new(decode_field("密钥", self.key.trim(), &key_kind)?);
        if key.is_empty() {
            return Err("密钥不能为空".into());
        }
        // Historical form semantics: short/long text passphrases use SHA-256,
        // while byte-oriented operations below always require exact key lengths.
        if matches!(key_kind.as_str(), "" | "text") && key.len() != key_len {
            key = Zeroizing::new(Sha256::digest(&key)[..key_len].to_vec());
        }

        let mut iv = vec![];
        if mode != "ECB" {
            let iv_kind = self.iv_kind.to_ascii_lowercase();
            let label = if mode == "GCM" { "Nonce" } else { "IV" };
            iv = decode_field(label, self.iv.trim(), &iv_kind)?;
            if iv.is_empty() {
                return Err(format!("{mode} 模式需要提供 {label}"));
            }
            if matches!(iv_kind.as_str(), "" | "text") {
                iv.resize(iv_size(&algorithm, &mode), 0);
            }
        }
        let mut aad = vec![];
        if mode == "GCM" && !self.aad.trim().is_empty() {
            aad = decode_field("AAD", &self.aad, &self.aad_kind.to_ascii_lowercase())?;
        }
        if self.data.trim().is_empty() {
            return Err("待处理数据不能为空".into());
        }
        let mut data = decode_field("输入", &self.data, &self.data_kind.to_ascii_lowercase())?;
        if data.is_empty() {
            return Err("待处理数据不能为空".into());
        }
        if mode == "GCM" && !encrypt && !self.tag.trim().is_empty() {
            let kind = self.tag_kind.to_ascii_lowercase();
            let tag = decode_field(
                "Tag",
                &self.tag,
                if kind.is_empty() { "hex" } else { &kind },
            )?;
            if tag.len() != 16 {
                return Err("Tag 长度必须为 16 字节".into());
            }
            data.extend(tag);
        }

        let params = BlockParams {
            algorithm: &algorithm,
            mode: &mode,
            padding: &padding,
            key: &key,
            iv: &iv,
            aad: &aad,
        };
        let bytes = params.apply(encrypt, &data)?;
        if mode == "GCM" && encrypt {
            let (ct, tag) = bytes.split_at(bytes.len() - 16);
            let tag_kind = if output == "base64" { "base64" } else { "hex" };
            Ok(json!({"output":format_output(ct,&output)?,"tag":format_output(tag,tag_kind)?}))
        } else {
            Ok(json!({"output":format_output(&bytes,&output)?}))
        }
    }
}

fn iv_size(algorithm: &str, mode: &str) -> usize {
    if mode == "GCM" {
        12
    } else if matches!(algorithm, "DES" | "3DES") {
        8
    } else {
        16
    }
}

pub(super) fn transform(encrypt: bool, p: &Params, input: &[u8]) -> Result<Vec<u8>> {
    let key = Zeroizing::new(p.bytes("key")?);
    BlockParams {
        algorithm: p.get("algorithm"),
        mode: p.get("mode"),
        padding: p.get("padding"),
        key: &key,
        iv: &p.bytes("iv")?,
        aad: &p.bytes("aad")?,
    }
    .apply(encrypt, input)
}

struct BlockParams<'a> {
    algorithm: &'a str,
    mode: &'a str,
    padding: &'a str,
    key: &'a [u8],
    iv: &'a [u8],
    aad: &'a [u8],
}

impl BlockParams<'_> {
    fn apply(&self, encrypt: bool, input: &[u8]) -> Result<Vec<u8>> {
        if input.is_empty() || input.len() > LIMIT {
            return Err("待处理数据应在 1 字节至 64 MiB 之间".into());
        }
        if !matches!(self.padding, "" | "pkcs7" | "none" | "zero") {
            return Err("不支持的填充方式".into());
        }
        let expected = key_size(self.algorithm)?;
        let two_key = self.algorithm == "3DES" && self.key.len() == 16;
        if self.key.len() != expected && !two_key {
            return Err(format!(
                "{} 密钥长度必须为 {expected} 字节（当前 {} 字节）",
                self.algorithm,
                self.key.len()
            ));
        }
        let iv_len = iv_size(self.algorithm, self.mode);
        if self.mode != "ECB" && self.iv.len() != iv_len {
            return Err(format!(
                "IV 长度必须为 {iv_len} 字节（当前 {} 字节）",
                self.iv.len()
            ));
        }
        if self.mode == "GCM" {
            return match self.algorithm {
                "AES-128" => {
                    aead::<AesGcm<Aes128, U12>>(encrypt, self.key, self.iv, self.aad, input)
                }
                "AES-192" => {
                    aead::<AesGcm<Aes192, U12>>(encrypt, self.key, self.iv, self.aad, input)
                }
                "AES-256" => {
                    aead::<AesGcm<Aes256, U12>>(encrypt, self.key, self.iv, self.aad, input)
                }
                "SM4" => aead::<AesGcm<Sm4, U12>>(encrypt, self.key, self.iv, self.aad, input),
                _ => Err("GCM 仅支持 AES / SM4".into()),
            };
        }
        match self.algorithm {
            "AES-128" => self.block::<Aes128, ctr::Ctr128BE<Aes128>>(encrypt, input),
            "AES-192" => self.block::<Aes192, ctr::Ctr128BE<Aes192>>(encrypt, input),
            "AES-256" => self.block::<Aes256, ctr::Ctr128BE<Aes256>>(encrypt, input),
            "SM4" => self.block::<Sm4, ctr::Ctr128BE<Sm4>>(encrypt, input),
            "DES" => self.block::<Des, ctr::Ctr64BE<Des>>(encrypt, input),
            "3DES" if two_key => {
                self.block::<des::TdesEde2, ctr::Ctr64BE<des::TdesEde2>>(encrypt, input)
            }
            "3DES" => self.block::<TdesEde3, ctr::Ctr64BE<TdesEde3>>(encrypt, input),
            _ => Err("不支持的分组算法".into()),
        }
    }

    fn block<C, Counter>(&self, encrypt: bool, input: &[u8]) -> Result<Vec<u8>>
    where
        C: BlockCipherEncrypt + BlockCipherDecrypt + KeyInit,
        C::BlockSize: block_buffer::BlockSizes,
        Counter: StreamCipher + KeyIvInit,
    {
        let key = self.key;
        let iv = self.iv;
        let invalid = "密钥或 IV 长度错误";
        let mut out = input.to_vec();
        match self.mode {
            "ECB" | "CBC" => {
                let block_size = C::block_size();
                let needs_padding = matches!(self.padding, "" | "pkcs7");
                if encrypt && self.padding == "zero" {
                    // Include one complete zero block for already aligned input.
                    out.resize(out.len() + block_size - out.len() % block_size, 0);
                }
                if (!encrypt || !needs_padding) && !out.len().is_multiple_of(block_size) {
                    return Err(format!("数据长度不是块大小 {block_size} 的整数倍"));
                }
                if encrypt {
                    if self.mode == "ECB" {
                        encrypt_block(
                            ecb::Encryptor::<C>::new_from_slice(key).map_err(|_| invalid)?,
                            &mut out,
                            needs_padding,
                        )?;
                    } else {
                        encrypt_block(
                            cbc::Encryptor::<C>::new_from_slices(key, iv).map_err(|_| invalid)?,
                            &mut out,
                            needs_padding,
                        )?;
                    }
                } else {
                    if self.mode == "ECB" {
                        decrypt_block(
                            ecb::Decryptor::<C>::new_from_slice(key).map_err(|_| invalid)?,
                            &mut out,
                            needs_padding,
                        )?;
                    } else {
                        decrypt_block(
                            cbc::Decryptor::<C>::new_from_slices(key, iv).map_err(|_| invalid)?,
                            &mut out,
                            needs_padding,
                        )?;
                    }
                    if self.padding == "zero" {
                        out.truncate(out.iter().rposition(|b| *b != 0).map_or(0, |n| n + 1));
                    }
                }
            }
            "CFB" if encrypt => cfb_mode::Encryptor::<C>::new_from_slices(key, iv)
                .map_err(|_| invalid)?
                .encrypt(&mut out),
            "CFB" => cfb_mode::Decryptor::<C>::new_from_slices(key, iv)
                .map_err(|_| invalid)?
                .decrypt(&mut out),
            "OFB" => ofb::Ofb::<C>::new_from_slices(key, iv)
                .map_err(|_| invalid)?
                .try_apply_keystream(&mut out)
                .map_err(|_| "数据过长")?,
            "CTR" => Counter::new_from_slices(key, iv)
                .map_err(|_| invalid)?
                .try_apply_keystream(&mut out)
                .map_err(|_| "计数器超出范围")?,
            _ => return Err(format!("不支持的模式 {}", self.mode)),
        }
        Ok(out)
    }
}

fn encrypt_block<M: BlockModeEncrypt>(mode: M, data: &mut Vec<u8>, pkcs7: bool) -> Result<()> {
    let n = data.len();
    let out = if pkcs7 {
        data.resize(n + M::block_size(), 0);
        mode.encrypt_padded::<Pkcs7>(data, n)
    } else {
        mode.encrypt_padded::<NoPadding>(data, n)
    }
    .map_err(|_| "分组填充失败")?
    .len();
    data.truncate(out);
    Ok(())
}

fn decrypt_block<M: BlockModeDecrypt>(mode: M, data: &mut Vec<u8>, pkcs7: bool) -> Result<()> {
    let out = if pkcs7 {
        mode.decrypt_padded::<Pkcs7>(data)
    } else {
        mode.decrypt_padded::<NoPadding>(data)
    }
    .map_err(|_| "解密失败，请检查密钥、IV、密文和填充方式")?
    .len();
    data.truncate(out);
    Ok(())
}

fn aead<A: Aead + KeyInit>(
    encrypt: bool,
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    data: &[u8],
) -> Result<Vec<u8>> {
    let cipher = A::new_from_slice(key).map_err(|_| "密钥长度无效")?;
    let nonce = Nonce::<A>::try_from(nonce).map_err(|_| "Nonce 长度无效")?;
    let payload = Payload { msg: data, aad };
    if encrypt {
        cipher
            .encrypt(&nonce, payload)
            .map_err(|_| "加密失败".into())
    } else {
        cipher
            .decrypt(&nonce, payload)
            .map_err(|_| "解密或认证失败，请检查密钥、Nonce、AAD 和认证标签".into())
    }
}

pub(super) fn stream(id: &str, p: &Params, input: &[u8]) -> Result<Vec<u8>> {
    let key = Zeroizing::new(p.bytes("key")?);
    if id == "rc4" {
        let mut c = rc4::Rc4::new_from_slice(&key).map_err(|_| "RC4 密钥需为 1–256 字节")?;
        let drop = p.number("drop", 0, 1 << 20)?;
        c.try_apply_keystream(&mut vec![0; drop as usize])
            .map_err(|_| "丢弃字节数过大")?;
        let mut out = input.to_vec();
        c.try_apply_keystream(&mut out).map_err(|_| "输入过长")?;
        return Ok(out);
    }
    let nonce = p.bytes("nonce")?;
    if key.len() != 32 {
        return Err("ChaCha20 密钥必须为 32 字节".into());
    }
    let encrypt = id == "chacha20poly1305_encrypt";
    match (id, nonce.len()) {
        ("chacha20", 12) => chacha::<chacha20::ChaCha20>(p, &key, &nonce, input),
        ("chacha20", 24) => chacha::<chacha20::XChaCha20>(p, &key, &nonce, input),
        (_, 12) => aead::<chacha20poly1305::ChaCha20Poly1305>(
            encrypt,
            &key,
            &nonce,
            &p.bytes("aad")?,
            input,
        ),
        (_, 24) => aead::<chacha20poly1305::XChaCha20Poly1305>(
            encrypt,
            &key,
            &nonce,
            &p.bytes("aad")?,
            input,
        ),
        _ => Err("Nonce 必须为 12 或 24 字节".into()),
    }
}

fn chacha<C: KeyIvInit + StreamCipher + StreamCipherSeek>(
    p: &Params,
    key: &[u8],
    nonce: &[u8],
    input: &[u8],
) -> Result<Vec<u8>> {
    let counter = u64::from(p.number("counter", 0, u32::MAX)?);
    let mut c = C::new_from_slices(key, nonce).map_err(|_| "密钥或 Nonce 无效")?;
    c.try_seek(counter * 64).map_err(|_| "计数器超出范围")?;
    let mut out = input.to_vec();
    c.try_apply_keystream(&mut out)
        .map_err(|_| "计数器超出范围")?;
    Ok(out)
}
