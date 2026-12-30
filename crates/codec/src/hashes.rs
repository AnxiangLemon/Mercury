use hmac::{Hmac, Mac};
use md5::{Digest, Md5, digest::DynDigest};
use rayon::{ThreadPool, ThreadPoolBuilder, prelude::*};
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};
use sm3::Sm3;
use std::{sync::LazyLock, thread};

// Reuse a small private pool. Keep the GUI responsive and do not alter
// the global pool used by other components in the desktop process.
static POOL: LazyLock<Option<ThreadPool>> = LazyLock::new(|| {
    let workers = thread::available_parallelism()
        .ok()?
        .get()
        .saturating_sub(1)
        .min(4);
    if workers < 2 {
        return None;
    }
    ThreadPoolBuilder::new()
        .num_threads(workers)
        .thread_name(|id| format!("digest-{id}"))
        .build()
        .ok()
});

pub struct Digests([(&'static str, Box<dyn DynDigest + Send>); 6]);

impl Digests {
    pub fn new() -> Self {
        Self([
            ("md5", Box::new(Md5::new())),
            ("sha1", Box::new(Sha1::new())),
            ("sha256", Box::new(Sha256::new())),
            ("sha384", Box::new(Sha384::new())),
            ("sha512", Box::new(Sha512::new())),
            ("sm3", Box::new(Sm3::new())),
        ])
    }

    pub fn update(&mut self, data: &[u8]) {
        if data.len() >= 256 * 1024
            && let Some(pool) = &*POOL
        {
            pool.install(|| {
                self.0
                    .par_iter_mut()
                    .for_each(|(_, digest)| digest.update(data))
            });
            return;
        }
        for (_, digest) in &mut self.0 {
            digest.update(data);
        }
    }

    pub fn finish(self) -> Value {
        Value::Object(
            self.0
                .into_iter()
                .map(|(name, digest)| (name.into(), hex::encode(digest.finalize()).into()))
                .collect(),
        )
    }
}

pub fn digest(data: &[u8]) -> Value {
    let mut digests = Digests::new();
    digests.update(data);
    digests.finish()
}

pub fn hmac(key: &[u8], data: &[u8]) -> Result<Value, String> {
    macro_rules! tag {
        ($alg:ty) => {{
            let mut mac = Hmac::<$alg>::new_from_slice(key).map_err(|e| e.to_string())?;
            mac.update(data);
            hex::encode(mac.finalize().into_bytes())
        }};
    }
    Ok(json!({
        "md5":tag!(Md5), "sha1":tag!(Sha1), "sha256":tag!(Sha256),
        "sha384":tag!(Sha384), "sha512":tag!(Sha512), "sm3":tag!(Sm3),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunked_and_parallel_digests_are_identical() {
        let data = vec![b'M'; 256 * 1024 + 13];
        let mut streamed = Digests::new();
        for chunk in data.chunks(4096) {
            streamed.update(chunk);
        }
        assert_eq!(digest(&data), streamed.finish());
    }

    #[test]
    fn known_vectors() {
        let value = digest(b"abc");
        assert_eq!(value["md5"], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            value["sha256"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            value["sm3"],
            "66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0"
        );
        let mac = hmac(&[0x0b; 20], b"Hi There").unwrap();
        assert_eq!(
            mac["sha256"],
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(mac["sha1"], "b617318655057264e28bc0b6fb378c8ef146be00");
    }
}
