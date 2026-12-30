use super::ROOT_COMMON_NAME;
use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::ptr;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// Windows Crypt32 constants
const CERT_STORE_PROV_SYSTEM_W: usize = 10;
const CERT_SYSTEM_STORE_CURRENT_USER: u32 = 0x0001_0000;
const CERT_SYSTEM_STORE_LOCAL_MACHINE: u32 = 0x0002_0000;
const CERT_STORE_READONLY_FLAG: u32 = 0x0000_8000;
const CERT_STORE_OPEN_EXISTING_FLAG: u32 = 0x0000_4000;
const X509_ASN_ENCODING: u32 = 0x0000_0001;
const PKCS_7_ASN_ENCODING: u32 = 0x0001_0000;
const CERT_STORE_ADD_REPLACE_EXISTING: u32 = 3;
const CERT_NAME_SIMPLE_DISPLAY_TYPE: u32 = 4;
const ERROR_CANCELLED: i32 = 1223;

#[repr(C)]
struct CertContext {
    cert_encoding_type: u32,
    cert_encoded: *mut u8,
    cert_encoded_len: u32,
    cert_info: *mut c_void,
    cert_store: *mut c_void,
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CertOpenStore(
        store_provider: *const c_void,
        encoding_type: u32,
        crypt_prov: usize,
        flags: u32,
        para: *const c_void,
    ) -> *mut c_void;
    fn CertCloseStore(cert_store: *mut c_void, flags: u32) -> i32;
    fn CertEnumCertificatesInStore(
        cert_store: *mut c_void,
        prev_cert_context: *const CertContext,
    ) -> *const CertContext;
    fn CertDuplicateCertificateContext(cert_context: *const CertContext) -> *const CertContext;
    fn CertFreeCertificateContext(cert_context: *const CertContext) -> i32;
    fn CertDeleteCertificateFromStore(cert_context: *const CertContext) -> i32;
    fn CertAddEncodedCertificateToStore(
        cert_store: *mut c_void,
        cert_encoding_type: u32,
        cert_encoded: *const u8,
        cert_encoded_len: u32,
        add_disposition: u32,
        cert_context: *mut *const CertContext,
    ) -> i32;
    fn CertGetNameStringW(
        cert_context: *const CertContext,
        kind: u32,
        flags: u32,
        type_para: *mut c_void,
        name_string: *mut u16,
        cch_name_string: u32,
    ) -> u32;
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

struct StoreGuard(*mut c_void);

impl Drop for StoreGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CertCloseStore(self.0, 0);
            }
        }
    }
}

fn open_root_store(location_flag: u32, readonly: bool) -> Option<StoreGuard> {
    let store_name = to_wide("ROOT");
    let mut flags = location_flag;
    if readonly {
        flags |= CERT_STORE_READONLY_FLAG | CERT_STORE_OPEN_EXISTING_FLAG;
    }
    let handle = unsafe {
        CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W as *const c_void,
            0,
            0,
            flags,
            store_name.as_ptr().cast(),
        )
    };
    if handle.is_null() {
        None
    } else {
        Some(StoreGuard(handle))
    }
}

fn store_contains_exact_der(store: *mut c_void, expected_der: &[u8]) -> bool {
    if expected_der.is_empty() {
        return false;
    }
    let mut ctx: *const CertContext = ptr::null();
    loop {
        ctx = unsafe { CertEnumCertificatesInStore(store, ctx) };
        if ctx.is_null() {
            return false;
        }
        let matches = unsafe {
            let c = &*ctx;
            !c.cert_encoded.is_null()
                && (c.cert_encoded_len as usize) == expected_der.len()
                && std::slice::from_raw_parts(c.cert_encoded, c.cert_encoded_len as usize)
                    == expected_der
        };
        if matches {
            unsafe {
                CertFreeCertificateContext(ctx);
            }
            return true;
        }
    }
}

unsafe fn cert_simple_name(ctx: *const CertContext) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe {
        CertGetNameStringW(
            ctx,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    };
    if n <= 1 {
        return String::new();
    }
    let len = (n as usize - 1).min(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Remove only stale "Mercury Rust Root CA" certificates whose DER differs from `expected_der`.
/// Never touches legacy Go's "Mercury Root CA" or any unrelated certificates.
fn remove_stale_mercury_rust_certs(store: *mut c_void, expected_der: &[u8]) {
    let mut stale: Vec<*const CertContext> = Vec::new();
    let mut ctx: *const CertContext = ptr::null();
    loop {
        ctx = unsafe { CertEnumCertificatesInStore(store, ctx) };
        if ctx.is_null() {
            break;
        }
        unsafe {
            let name = cert_simple_name(ctx);
            if name == ROOT_COMMON_NAME {
                let c = &*ctx;
                let same = !c.cert_encoded.is_null()
                    && (c.cert_encoded_len as usize) == expected_der.len()
                    && std::slice::from_raw_parts(c.cert_encoded, c.cert_encoded_len as usize)
                        == expected_der;
                if !same {
                    let dup = CertDuplicateCertificateContext(ctx);
                    if !dup.is_null() {
                        stale.push(dup);
                    }
                }
            }
        }
    }
    for dup in stale {
        // Note: CertDeleteCertificateFromStore frees the passed context regardless of success.
        unsafe {
            let _ = CertDeleteCertificateFromStore(dup);
        }
    }
}

/// Verify by exact X.509 DER bytes (cryptographic fingerprint identity) in CurrentUser\Root or LocalMachine\Root.
pub fn is_root_cert_installed(ca_der: &[u8]) -> bool {
    if ca_der.is_empty() {
        return false;
    }
    if let Some(user_store) = open_root_store(CERT_SYSTEM_STORE_CURRENT_USER, true)
        && store_contains_exact_der(user_store.0, ca_der)
    {
        return true;
    }
    if let Some(machine_store) = open_root_store(CERT_SYSTEM_STORE_LOCAL_MACHINE, true)
        && store_contains_exact_der(machine_store.0, ca_der)
    {
        return true;
    }
    false
}

pub fn install_root_cert(
    ca_der: &[u8],
    crt_path: &Path,
    thumbprint: &str,
) -> Result<String, String> {
    if ca_der.is_empty() || !crt_path.is_file() {
        return Err(format!("证书文件不存在: {}", crt_path.display()));
    }
    if is_root_cert_installed(ca_der) {
        return Ok(format!(
            "根证书「{ROOT_COMMON_NAME}」（指纹 {}…）已在受信任存储中",
            &thumbprint[..thumbprint.len().min(12)]
        ));
    }

    let store = open_root_store(CERT_SYSTEM_STORE_CURRENT_USER, false).ok_or_else(|| {
        format!(
            "打开 Windows 根证书存储失败: {}",
            std::io::Error::last_os_error()
        )
    })?;

    let ok = unsafe {
        CertAddEncodedCertificateToStore(
            store.0,
            X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
            ca_der.as_ptr(),
            ca_der.len() as u32,
            CERT_STORE_ADD_REPLACE_EXISTING,
            ptr::null_mut(),
        )
    };

    if ok == 0 {
        let os_err = std::io::Error::last_os_error();
        if os_err.raw_os_error() == Some(ERROR_CANCELLED) {
            return Err(
                "已取消安装：请在 Windows 弹出的根证书安全警告窗口中点击「是(Y)」以信任根证书"
                    .into(),
            );
        }
        return Err(format!(
            "写入受信任根证书存储失败: {os_err}\n\n可手动双击导入: {}",
            crt_path.display()
        ));
    }

    if !store_contains_exact_der(store.0, ca_der) {
        return Err(format!(
            "系统未确认写入「{ROOT_COMMON_NAME}」（指纹 {thumbprint}）。\n请双击 {} 手动安装到「当前用户 → 受信任的根证书颁发机构」",
            crt_path.display()
        ));
    }

    // User cancellation or failed verification must leave older roots in place.
    remove_stale_mercury_rust_certs(store.0, ca_der);
    Ok(format!(
        "OK 已安装并信任「{ROOT_COMMON_NAME}」（指纹 {}…）\n\n提示：如浏览器已打开目标网页，刷新或重开标签页即可生效；Firefox 如使用独立证书库可在设置中开启「信任系统根证书」",
        &thumbprint[..thumbprint.len().min(12)]
    ))
}

pub fn open_cert_dir(dir: &Path) -> Result<(), String> {
    let mut cmd = Command::new("explorer");
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.arg(dir)
        .spawn()
        .map_err(|e| format!("打开证书目录失败: {e}"))?;
    Ok(())
}
