use super::ROOT_COMMON_NAME;
use std::path::Path;
use std::process::Command;

pub fn is_root_cert_installed(ca_der: &[u8]) -> bool {
    let _ = ca_der;
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("security")
            .args(["find-certificate", "-c", ROOT_COMMON_NAME])
            .output()
        {
            return out.status.success();
        }
        return false;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = ROOT_COMMON_NAME;
        Path::new("/usr/local/share/ca-certificates/mercury-rust-root.crt").exists()
    }
}

pub fn install_root_cert(ca_der: &[u8], crt_path: &Path) -> Result<String, String> {
    let _ = ca_der;
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("security")
            .args([
                "add-trusted-cert",
                "-r",
                "trustRoot",
                "-k",
                &format!(
                    "{}/Library/Keychains/login.keychain-db",
                    std::env::var("HOME").unwrap_or_default()
                ),
            ])
            .arg(crt_path)
            .output()
            .map_err(|e| format!("调用 security 失败: {e}"))?;
        if out.status.success() {
            return Ok(format!("OK 根证书「{ROOT_COMMON_NAME}」已添加到登录钥匙串"));
        }
        return Err(format!(
            "安装根证书失败: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(format!(
            "请手动将根证书复制到系统信任目录并执行 update-ca-certificates: {}",
            crt_path.display()
        ))
    }
}

pub fn open_cert_dir(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let prog = "open";
    #[cfg(not(target_os = "macos"))]
    let prog = "xdg-open";

    Command::new(prog)
        .arg(dir)
        .spawn()
        .map_err(|e| format!("打开证书目录失败: {e}"))?;
    Ok(())
}
