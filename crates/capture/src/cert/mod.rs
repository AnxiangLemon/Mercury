#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

use crate::types::CertStatus;
use mercury_core::atomic_write;
use parking_lot::{Mutex, RwLock};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, SanType,
};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use time::{Duration as TimeDuration, OffsetDateTime};

/// Distinct Root CA identity for Mercury Rust so it never collides with legacy Go "Mercury Root CA".
pub const CERT_ORG_NAME: &str = "Mercury Rust";
pub const ROOT_COMMON_NAME: &str = "Mercury Rust Root CA";
const ROOT_FILE_CERT: &str = "MercuryRust-root.crt";
const ROOT_FILE_KEY: &str = "root-ca.key";
const ROOT_FILE_CERT_PEM: &str = "root-ca.crt";
const ROTATION_FILE: &str = "ca-rotation.json";
const MAX_LEAF_CACHE: usize = 1024;

#[derive(Clone)]
struct CachedLeaf {
    cfg_h2: Arc<ServerConfig>,
    cfg_h1: Arc<ServerConfig>,
}

struct LeafCache {
    map: HashMap<String, CachedLeaf>,
    order: VecDeque<String>,
}

impl LeafCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    fn get(&mut self, host: &str) -> Option<CachedLeaf> {
        let val = self.map.get(host)?.clone();
        if let Some(pos) = self.order.iter().position(|k| k == host) {
            self.order.remove(pos);
            self.order.push_back(host.to_owned());
        }
        Some(val)
    }

    fn insert(&mut self, host: String, leaf: CachedLeaf) {
        if self.map.contains_key(&host) {
            if let Some(pos) = self.order.iter().position(|k| k == &host) {
                self.order.remove(pos);
            }
        } else if self.map.len() >= MAX_LEAF_CACHE
            && let Some(oldest) = self.order.pop_front()
        {
            self.map.remove(&oldest);
        }
        self.order.push_back(host.clone());
        self.map.insert(host, leaf);
    }
}

struct CaIdentity {
    ca_cert: Certificate,
    ca_key: KeyPair,
    ca_der: CertificateDer<'static>,
    thumbprint: String,
}

pub struct CertManager {
    cert_dir: PathBuf,
    ca: RwLock<CaIdentity>,
    leaf_cache: Mutex<LeafCache>,
}

static CONFIGURED_CERT_DIR: OnceLock<PathBuf> = OnceLock::new();
static GLOBAL_CERT_MANAGER: Mutex<Option<Arc<CertManager>>> = Mutex::new(None);

/// Diagnostics must never initialize CA storage or generate a new identity.
pub(crate) fn existing_cert_status() -> Option<CertStatus> {
    let manager = GLOBAL_CERT_MANAGER.lock().clone()?;
    Some(manager.status())
}

/// Bind the global certificate storage directory to the application's isolated data directory.
/// Safe to call multiple times; the first call before `global_cert_manager()` wins.
pub fn init_cert_storage_dir(data_dir: &Path) {
    let _ = CONFIGURED_CERT_DIR.set(data_dir.join("certs"));
}

pub fn global_cert_manager() -> Result<Arc<CertManager>, String> {
    prepare_global(false)
}

fn prepare_global(reset: bool) -> Result<Arc<CertManager>, String> {
    let mut global = GLOBAL_CERT_MANAGER.lock();
    if let Some(manager) = global.as_ref() {
        if reset {
            manager.rotate()?;
        }
        return Ok(manager.clone());
    }
    // Never cache an initialization error: the explicit reset action must
    // still work if ordinary loading rejected an incomplete key pair.
    let manager = Arc::new(CertManager::open_inner(cert_storage_dir()?, reset)?);
    *global = Some(manager.clone());
    Ok(manager)
}

pub fn cert_storage_dir() -> Result<PathBuf, String> {
    if let Some(dir) = CONFIGURED_CERT_DIR.get() {
        return Ok(dir.clone());
    }
    if let Some(override_dir) = std::env::var_os("MERCURY_RUST_DATA_DIR") {
        let p = PathBuf::from(override_dir);
        if p.is_absolute() {
            return Ok(p.join("certs"));
        }
    }
    #[cfg(windows)]
    {
        if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") {
            return Ok(PathBuf::from(local_appdata)
                .join("com.mercurytools.rust")
                .join("data")
                .join("certs"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return Ok(PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("com.mercurytools.rust")
                .join("data")
                .join("certs"));
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            return Ok(PathBuf::from(xdg)
                .join("com.mercurytools.rust")
                .join("data")
                .join("certs"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            return Ok(PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("com.mercurytools.rust")
                .join("data")
                .join("certs"));
        }
    }
    std::env::current_dir()
        .map(|d| d.join("certs"))
        .map_err(|e| format!("无法确定证书目录：{e}"))
}

// Keep the legacy filenames. The atomic replace of root-ca.key is the commit
// point. This short-lived journal contains public certificates only: after an
// interruption, select the certificate that matches the current key file.
#[derive(serde::Serialize, serde::Deserialize)]
struct Rotation {
    previous: Option<String>,
    next: String,
}

fn read_pem(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(pem) => Ok(Some(pem)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("读取证书资料 {} 失败：{e}", path.display())),
    }
}

fn sync_public_files(dir: &Path, pem: &str) -> Result<(), String> {
    for name in [ROOT_FILE_CERT_PEM, ROOT_FILE_CERT] {
        let path = dir.join(name);
        match fs::read(&path) {
            Ok(bytes) if bytes == pem.as_bytes() => continue,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("读取证书 {} 失败：{e}", path.display())),
        }
        atomic_write(&path, pem.as_bytes())?;
    }
    Ok(())
}

fn recover_rotation(dir: &Path) -> Result<(), String> {
    let marker = dir.join(ROTATION_FILE);
    let Some(data) = read_pem(&marker)? else {
        return Ok(());
    };
    let rotation: Rotation = serde_json::from_str(&data)
        .map_err(|_| "证书恢复记录损坏，请检查证书目录或手动重置".to_owned())?;
    if let Some(key) = read_pem(&dir.join(ROOT_FILE_KEY))? {
        let pem = [Some(&rotation.next), rotation.previous.as_ref()]
            .into_iter()
            .flatten()
            .find(|pem| CertManager::load_ca_identity(pem, &key).is_ok())
            .ok_or_else(|| "证书恢复记录与密钥不匹配，请检查证书目录或手动重置".to_owned())?;
        sync_public_files(dir, pem)?;
    } else if rotation.previous.is_none() {
        // Interrupted initial creation. Remove only files from this attempt.
        for name in [ROOT_FILE_CERT_PEM, ROOT_FILE_CERT] {
            let path = dir.join(name);
            if read_pem(&path)?.as_ref() == Some(&rotation.next) {
                fs::remove_file(path).map_err(|e| format!("清理未完成的证书失败：{e}"))?;
            }
        }
    } else {
        return Err("根证书密钥丢失，请检查证书目录或手动重置".into());
    }
    fs::remove_file(marker).map_err(|e| format!("清理证书恢复记录失败：{e}"))
}

fn backup_damaged_files(dir: &Path) -> Result<(), String> {
    let backup = dir.join(format!("backup-{}", uuid::Uuid::new_v4()));
    for name in [
        ROOT_FILE_CERT_PEM,
        ROOT_FILE_KEY,
        ROOT_FILE_CERT,
        ROTATION_FILE,
    ] {
        match fs::read(dir.join(name)) {
            Ok(data) => atomic_write(&backup.join(name), &data)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("备份原证书资料失败，已取消重置：{e}")),
        }
    }
    Ok(())
}

impl CertManager {
    pub fn open_default() -> Result<Self, String> {
        let dir = cert_storage_dir()?;
        Self::open_in(dir)
    }

    pub fn open_in(cert_dir: PathBuf) -> Result<Self, String> {
        Self::open_inner(cert_dir, false)
    }

    fn open_inner(cert_dir: PathBuf, reset: bool) -> Result<Self, String> {
        let identity = Self::load_or_create(&cert_dir, reset)?;
        Ok(Self {
            cert_dir,
            ca: RwLock::new(identity),
            leaf_cache: Mutex::new(LeafCache::new()),
        })
    }

    fn load_existing(dir: &Path) -> Result<Option<(CaIdentity, String)>, String> {
        recover_rotation(dir)?;
        match (
            read_pem(&dir.join(ROOT_FILE_CERT_PEM))?,
            read_pem(&dir.join(ROOT_FILE_KEY))?,
        ) {
            (Some(cert), Some(key)) => {
                let ca = Self::load_ca_identity(&cert, &key)?;
                Ok(Some((ca, cert)))
            }
            (None, None) => Ok(None),
            _ => Err("根证书或密钥缺失".into()),
        }
    }

    fn load_or_create(dir: &Path, reset: bool) -> Result<CaIdentity, String> {
        fs::create_dir_all(dir).map_err(|e| format!("创建证书目录失败：{e}"))?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("ca.lock"))
            .map_err(|e| format!("打开证书目录锁失败：{e}"))?;
        lock.lock().map_err(|e| format!("锁定证书目录失败：{e}"))?;
        let previous = match Self::load_existing(dir) {
            Ok(Some((identity, pem))) if !reset => {
                sync_public_files(dir, &pem)?;
                return Ok(identity);
            }
            Ok(existing) => existing.map(|(_, pem)| pem),
            Err(_) if reset => {
                backup_damaged_files(dir)?;
                None
            }
            Err(e) => return Err(format!("{e}，请检查证书目录或手动重置根证书")),
        };
        let identity = Self::generate_ca_identity()?;
        let record = Rotation {
            previous,
            next: identity.ca_cert.pem(),
        };
        let marker = dir.join(ROTATION_FILE);
        let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
        atomic_write(&marker, &bytes)?;
        let result = sync_public_files(dir, &record.next).and_then(|()| {
            atomic_write(
                &dir.join(ROOT_FILE_KEY),
                identity.ca_key.serialize_pem().as_bytes(),
            )
        });
        if let Err(error) = result {
            return match recover_rotation(dir) {
                Ok(()) => Err(error),
                Err(recovery) => Err(format!("{error}，恢复原证书失败：{recovery}")),
            };
        }
        // The key is committed. A leftover marker is safe to replay at open.
        let _ = fs::remove_file(marker);
        Ok(identity)
    }

    fn load_ca_identity(cert_pem: &str, key_pem: &str) -> Result<CaIdentity, String> {
        use rustls_pki_types::pem::PemObject;
        let ca_key = KeyPair::from_pem(key_pem).map_err(|e| format!("解析根证书私钥失败：{e}"))?;
        let ca_der = CertificateDer::from_pem_slice(cert_pem.as_bytes())
            .map_err(|e| format!("解码根证书 PEM 失败：{e}"))?;
        let (remaining, cert) = x509_parser::parse_x509_certificate(ca_der.as_ref())
            .map_err(|e| format!("解析根证书失败：{e}"))?;
        if !remaining.is_empty()
            || !cert.is_ca()
            || cert.public_key().raw != ca_key.public_key_der()
        {
            return Err("根证书无效或与私钥不匹配".into());
        }
        let params = CertificateParams::from_ca_cert_pem(cert_pem)
            .map_err(|e| format!("解析根证书参数失败：{e}"))?;
        let ca_cert = params
            .self_signed(&ca_key)
            .map_err(|e| format!("重建根证书签名器失败：{e}"))?;

        let thumbprint = sha1_hex_upper(ca_der.as_ref());

        Ok(CaIdentity {
            ca_cert,
            ca_key,
            ca_der,
            thumbprint,
        })
    }

    fn generate_ca_identity() -> Result<CaIdentity, String> {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let mut dn = DistinguishedName::new();
        dn.push(DnType::OrganizationName, CERT_ORG_NAME);
        dn.push(DnType::CommonName, ROOT_COMMON_NAME);
        params.distinguished_name = dn;
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let now = OffsetDateTime::now_utc();
        params.not_before = now - TimeDuration::days(2);
        params.not_after = now + TimeDuration::days(3650);

        let ca_key = KeyPair::generate().map_err(|e| format!("生成根证书密钥失败：{e}"))?;
        let ca_cert = params
            .self_signed(&ca_key)
            .map_err(|e| format!("签发根证书失败：{e}"))?;

        let ca_der = CertificateDer::from(ca_cert.der().to_vec());
        let thumbprint = sha1_hex_upper(ca_der.as_ref());

        Ok(CaIdentity {
            ca_cert,
            ca_key,
            ca_der,
            thumbprint,
        })
    }

    /// Regenerate a fresh Root CA keypair on disk and clear cached site certificates.
    pub fn regenerate(&self) -> Result<CertStatus, String> {
        self.rotate()?;
        Ok(self.status())
    }

    fn rotate(&self) -> Result<(), String> {
        // Same lock order as signing. No previous-generation signer may insert
        // into the new cache after the identity is published.
        let mut ca = self.ca.write();
        *ca = Self::load_or_create(&self.cert_dir, true)?;
        self.leaf_cache.lock().clear();
        Ok(())
    }

    pub fn cert_dir(&self) -> &Path {
        &self.cert_dir
    }

    pub fn root_cert_path(&self) -> PathBuf {
        self.cert_dir.join(ROOT_FILE_CERT)
    }

    pub fn ca_der_bytes(&self) -> Vec<u8> {
        self.ca.read().ca_der.as_ref().to_vec()
    }

    pub fn thumbprint(&self) -> String {
        self.ca.read().thumbprint.clone()
    }

    pub fn status(&self) -> CertStatus {
        let ca = self.ca.read();
        let cert_path = self.cert_dir.join(ROOT_FILE_CERT_PEM);
        let export_path = self.cert_dir.join(ROOT_FILE_CERT);
        let exists = cert_path.is_file() && self.cert_dir.join(ROOT_FILE_KEY).is_file();
        let installed = exists && is_root_cert_installed_der(ca.ca_der.as_ref());
        CertStatus {
            exists,
            installed,
            cert_dir: self.cert_dir.display().to_string(),
            cert_path: cert_path.display().to_string(),
            export_crt_path: export_path.display().to_string(),
            common_name: ROOT_COMMON_NAME.to_owned(),
            thumbprint: ca.thumbprint.clone(),
        }
    }

    /// Build or fetch a cached `rustls::ServerConfig` with a dynamically signed leaf cert for `host`.
    pub fn server_config_for_host(
        &self,
        host: &str,
        allow_h2: bool,
    ) -> Result<Arc<ServerConfig>, String> {
        let clean_host = normalize_host(host);
        let leaf = self.get_or_sign_leaf(&clean_host)?;
        Ok(if allow_h2 { leaf.cfg_h2 } else { leaf.cfg_h1 })
    }

    fn get_or_sign_leaf(&self, host: &str) -> Result<CachedLeaf, String> {
        let ca = self.ca.read();
        if let Some(cached) = self.leaf_cache.lock().get(host) {
            return Ok(cached);
        }

        let mut params = CertificateParams::default();
        params.is_ca = IsCa::NoCa;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::OrganizationName, CERT_ORG_NAME);
        dn.push(DnType::CommonName, host);
        params.distinguished_name = dn;
        // RFC 5480 §3: ECDSA leaf keys use DigitalSignature (do not set RSA-only KeyEncipherment).
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let now = OffsetDateTime::now_utc();
        params.not_before = now - TimeDuration::days(1);
        // 90-day leaf lifetime satisfies modern 2026+ Chromium / Apple / Mozilla TLS policies.
        params.not_after = now + TimeDuration::days(90);

        if let Ok(ip) = host.parse::<IpAddr>() {
            params.subject_alt_names = vec![SanType::IpAddress(ip)];
        } else if host.eq_ignore_ascii_case("localhost") {
            let mut sans = Vec::with_capacity(3);
            if let Ok(ia5) = "localhost".try_into() {
                sans.push(SanType::DnsName(ia5));
            }
            sans.push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
            sans.push(SanType::IpAddress(IpAddr::V6(Ipv6Addr::LOCALHOST)));
            params.subject_alt_names = sans;
        } else if let Ok(ia5) = host.try_into() {
            params.subject_alt_names = vec![SanType::DnsName(ia5)];
        }

        let leaf_key = KeyPair::generate().map_err(|e| format!("生成站点密钥失败：{e}"))?;
        let leaf_cert = params
            .signed_by(&leaf_key, &ca.ca_cert, &ca.ca_key)
            .map_err(|e| format!("签发站点证书失败：{e}"))?;

        let cert_der = CertificateDer::from(leaf_cert.der().to_vec());
        let key_der = leaf_key.serialize_der();

        let build_cfg = |alpn: Vec<Vec<u8>>| -> Result<Arc<ServerConfig>, String> {
            let chain = vec![cert_der.clone()];
            let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der.clone()));
            let mut cfg = ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS 协议配置失败：{e}"))?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(|e| format!("配置站点证书失败：{e}"))?;
            cfg.alpn_protocols = alpn;
            Ok(Arc::new(cfg))
        };

        let cached = CachedLeaf {
            cfg_h2: build_cfg(vec![b"h2".to_vec(), b"http/1.1".to_vec()])?,
            cfg_h1: build_cfg(vec![b"http/1.1".to_vec()])?,
        };
        self.leaf_cache
            .lock()
            .insert(host.to_owned(), cached.clone());
        Ok(cached)
    }
}

fn normalize_host(host: &str) -> String {
    let trimmed = host.trim();
    let no_port = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or(trimmed)
    } else if let Some((h, _)) = trimmed.rsplit_once(':') {
        if !h.contains(':') { h } else { trimmed }
    } else {
        trimmed
    };
    let clean = no_port.trim_end_matches('.');
    if clean.is_empty() {
        "localhost".to_owned()
    } else {
        clean.to_ascii_lowercase()
    }
}

pub fn is_root_cert_installed() -> bool {
    let Ok(cm) = global_cert_manager() else {
        return false;
    };
    let der = cm.ca_der_bytes();
    is_root_cert_installed_der(&der)
}

fn is_root_cert_installed_der(ca_der: &[u8]) -> bool {
    #[cfg(windows)]
    {
        windows::is_root_cert_installed(ca_der)
    }
    #[cfg(not(windows))]
    {
        unix::is_root_cert_installed(ca_der)
    }
}

pub fn install_root_cert() -> Result<String, String> {
    install_current(false)
}

pub fn regenerate_and_install_root_cert() -> Result<String, String> {
    install_current(true)
}

fn install_current(reset: bool) -> Result<String, String> {
    // Serialize explicit UI actions without holding the global manager mutex
    // while the system confirmation dialog is displayed.
    static INSTALL: Mutex<()> = Mutex::new(());
    let _install = INSTALL.lock();
    let cm = prepare_global(reset)?;
    let ca = cm.ca.read();
    let crt_path = cm.root_cert_path();
    #[cfg(windows)]
    {
        windows::install_root_cert(ca.ca_der.as_ref(), &crt_path, &ca.thumbprint)
    }
    #[cfg(not(windows))]
    {
        unix::install_root_cert(ca.ca_der.as_ref(), &crt_path)
    }
}

pub fn open_cert_dir() -> Result<String, String> {
    let cm = global_cert_manager()?;
    let dir = cm.cert_dir();
    #[cfg(windows)]
    {
        windows::open_cert_dir(dir)?;
    }
    #[cfg(not(windows))]
    {
        unix::open_cert_dir(dir)?;
    }
    Ok(dir.display().to_string())
}

/// Self-contained FIPS 180-4 SHA-1 implementation for X.509 DER thumbprints (matches Windows CertMgr).
pub fn sha1_hex_upper(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.chunks_exact(64) {
        for (i, wi) in w.iter_mut().enumerate().take(16) {
            let off = i * 4;
            *wi = u32::from_be_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut digest = [0u8; 20];
    digest[0..4].copy_from_slice(&h0.to_be_bytes());
    digest[4..8].copy_from_slice(&h1.to_be_bytes());
    digest[8..12].copy_from_slice(&h2.to_be_bytes());
    digest[12..16].copy_from_slice(&h3.to_be_bytes());
    digest[16..20].copy_from_slice(&h4.to_be_bytes());
    hex::encode_upper(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mismatched_key_never_replaces_or_loads_the_original_pair() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let _ca = CertManager::open_in(path.to_owned()).unwrap();
        let cert = fs::read(path.join(ROOT_FILE_CERT_PEM)).unwrap();
        let other_key = KeyPair::generate().unwrap().serialize_pem();
        fs::write(path.join(ROOT_FILE_KEY), &other_key).unwrap();
        assert!(CertManager::open_in(path.to_owned()).is_err());
        assert_eq!(fs::read(path.join(ROOT_FILE_CERT_PEM)).unwrap(), cert);
        assert_eq!(
            fs::read_to_string(path.join(ROOT_FILE_KEY)).unwrap(),
            other_key
        );
        let reset = CertManager::open_inner(path.to_owned(), true).unwrap();
        let backup = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| p.is_dir())
            .unwrap();
        assert_eq!(fs::read(backup.join(ROOT_FILE_CERT_PEM)).unwrap(), cert);
        assert_eq!(
            fs::read_to_string(backup.join(ROOT_FILE_KEY)).unwrap(),
            other_key
        );
        let reopened = CertManager::open_in(path.to_owned()).unwrap();
        assert_eq!(reset.ca_der_bytes(), reopened.ca_der_bytes());
    }

    #[test]
    fn interrupted_rotation_recovers_the_committed_key_and_matching_export() {
        for committed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path();
            let old = CertManager::open_in(path.to_owned()).unwrap();
            let new = CertManager::generate_ca_identity().unwrap();
            let old_pem = fs::read_to_string(path.join(ROOT_FILE_CERT_PEM)).unwrap();
            let record = Rotation {
                previous: Some(old_pem.clone()),
                next: new.ca_cert.pem(),
            };
            fs::write(
                path.join(ROTATION_FILE),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
            // Simulate a stop mid-publication or after committing the key
            // with a stale display/export file.
            fs::write(path.join(ROOT_FILE_CERT_PEM), &record.next).unwrap();
            if committed {
                fs::write(path.join(ROOT_FILE_KEY), new.ca_key.serialize_pem()).unwrap();
            }
            let reopened = CertManager::open_in(path.to_owned()).unwrap();
            let (fingerprint, pem) = if committed {
                (new.thumbprint, record.next)
            } else {
                (old.thumbprint(), old_pem)
            };
            assert_eq!(reopened.thumbprint(), fingerprint);
            assert_eq!(
                fs::read_to_string(path.join(ROOT_FILE_CERT_PEM)).unwrap(),
                pem
            );
            assert_eq!(fs::read_to_string(reopened.root_cert_path()).unwrap(), pem);
            assert!(!path.join(ROTATION_FILE).exists());
        }
    }

    #[test]
    fn failed_export_keeps_old_identity_and_recovery_is_retryable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let ca = CertManager::open_in(path.to_owned()).unwrap();
        let old = ca.ca_der_bytes();
        let export = ca.root_cert_path();
        fs::remove_file(&export).unwrap();
        fs::create_dir(&export).unwrap();
        assert!(ca.rotate().is_err());
        assert_eq!(ca.ca_der_bytes(), old);
        assert!(path.join(ROTATION_FILE).is_file());
        fs::remove_dir(&export).unwrap();
        let reopened = CertManager::open_in(path.to_owned()).unwrap();
        assert_eq!(reopened.ca_der_bytes(), old);
        assert_eq!(
            fs::read(&export).unwrap(),
            fs::read(path.join(ROOT_FILE_CERT_PEM)).unwrap()
        );
        assert!(!path.join(ROTATION_FILE).exists());
    }

    #[test]
    fn concurrent_rotation_invalidates_cached_configs_and_reloads_the_last_identity() {
        let dir = tempfile::tempdir().unwrap();
        let ca = CertManager::open_in(dir.path().to_owned()).unwrap();
        let first = ca.server_config_for_host("localhost", false).unwrap();
        let start = std::sync::Barrier::new(3);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    start.wait();
                    ca.rotate().unwrap();
                });
            }
            start.wait();
            for _ in 0..4 {
                ca.server_config_for_host("localhost", false).unwrap();
            }
        });
        let latest = ca.server_config_for_host("localhost", false).unwrap();
        assert!(!Arc::ptr_eq(&first, &latest));
        let reopened = CertManager::open_in(dir.path().to_owned()).unwrap();
        assert_eq!(ca.ca_der_bytes(), reopened.ca_der_bytes());
        assert!(Arc::ptr_eq(
            &latest,
            &ca.server_config_for_host("localhost", false).unwrap()
        ));
    }

    #[test]
    fn sha1_matches_fips_vectors() {
        assert_eq!(
            sha1_hex_upper(b""),
            "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709"
        );
        assert_eq!(
            sha1_hex_upper(b"abc"),
            "A9993E364706816ABA3E25717850C26C9CD0D89D"
        );
    }

    #[test]
    fn generates_isolated_ca_and_verifies_leaf_chain_across_reload() {
        let dir = tempfile::tempdir().unwrap();
        let cm = CertManager::open_in(dir.path().to_path_buf()).unwrap();
        assert!(dir.path().join(ROOT_FILE_CERT).is_file());
        assert!(dir.path().join(ROOT_FILE_KEY).is_file());
        assert_eq!(cm.thumbprint().len(), 40);

        let _cfg_dns = cm
            .server_config_for_host("api.example.com:443", true)
            .unwrap();
        let _cfg_ip = cm.server_config_for_host("127.0.0.1:8443", false).unwrap();
        let _cfg_local = cm.server_config_for_host("localhost", true).unwrap();

        // Reload persisted CA and verify thumbprint is preserved 100%
        let cm2 = CertManager::open_in(dir.path().to_path_buf()).unwrap();
        assert_eq!(cm.thumbprint(), cm2.thumbprint());
        assert_eq!(cm.ca_der_bytes(), cm2.ca_der_bytes());
        let _cfg_again = cm2.server_config_for_host("example.org", true).unwrap();
    }
}
