use super::{Params, Result};
use hmac::{EagerHash, Hmac, KeyInit, Mac};
use sha2::Digest;

pub fn run(id: &str, p: &Params, input: &[u8]) -> Result<Vec<u8>> {
    match p.get("hash") {
        "sm3" => apply::<sm3::Sm3>(id, p, input),
        "md5" => apply::<md5::Md5>(id, p, input),
        "sha1" => apply::<sha1::Sha1>(id, p, input),
        "sha256" => apply::<sha2::Sha256>(id, p, input),
        "sha384" => apply::<sha2::Sha384>(id, p, input),
        "sha512" => apply::<sha2::Sha512>(id, p, input),
        _ => Err("不支持的哈希算法".into()),
    }
}

fn apply<D: EagerHash + Digest>(id: &str, p: &Params, input: &[u8]) -> Result<Vec<u8>> {
    match id {
        "hash" => Ok(D::digest(input).to_vec()),
        "hmac" => {
            let key = zeroize::Zeroizing::new(p.bytes("key")?);
            let mut mac = Hmac::<D>::new_from_slice(&key).map_err(|_| "HMAC 密钥无效")?;
            mac.update(input);
            Ok(mac.finalize().into_bytes().to_vec())
        }
        "pbkdf2" => {
            let salt = p.bytes("salt")?;
            let rounds = p.number("iterations", 1, 10_000_000)?;
            let mut out = vec![0; p.number("length", 1, 1024)? as usize];
            pbkdf2::pbkdf2_hmac::<D>(input, &salt, rounds, &mut out);
            Ok(out)
        }
        "hkdf" => {
            let salt = p.bytes("salt")?;
            let info = p.bytes("info")?;
            let mut out = vec![0; p.number("length", 1, 4080)? as usize];
            hkdf::Hkdf::<D>::new(Some(&salt), input)
                .expand(&info, &mut out)
                .map_err(|_| "HKDF 输出长度超出范围")?;
            Ok(out)
        }
        _ => Err("不支持的摘要或派生操作".into()),
    }
}
