use super::{Backend, Snapshot};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr;
use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_SZ, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const INTERNET_SETTINGS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const INTERNET_OPTION_SETTINGS_CHANGED: u32 = 39;
const INTERNET_OPTION_REFRESH: u32 = 37;

#[link(name = "wininet")]
unsafe extern "system" {
    fn InternetSetOptionW(
        h_internet: *mut core::ffi::c_void,
        dw_option: u32,
        lp_buffer: *mut core::ffi::c_void,
        dw_buffer_length: u32,
    ) -> i32;
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn open_internet_settings(access: u32) -> Result<RegKey, String> {
    let subkey = to_wide(INTERNET_SETTINGS_KEY);
    let mut hkey: HKEY = ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut hkey) };
    if status != 0 {
        return Err(format!("打开注册表失败 (code {status})"));
    }
    Ok(RegKey(hkey))
}

fn read_reg_dword(hkey: HKEY, name: &str) -> Result<Option<u32>, String> {
    let wide = to_wide(name);
    let mut data: u32 = 0;
    let mut len: u32 = 4;
    let mut kind: u32 = 0;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            wide.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            (&mut data as *mut u32).cast(),
            &mut len,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => Ok(None),
        0 if kind == REG_DWORD && len == 4 => Ok(Some(data)),
        0 => Err(format!("注册表 {name} 不是有效的 DWORD")),
        _ => Err(format!("读取注册表 {name} 失败 (code {status})")),
    }
}

fn read_reg_string(hkey: HKEY, name: &str) -> Result<Option<String>, String> {
    let wide = to_wide(name);
    let mut len: u32 = 0;
    let mut kind: u32 = 0;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            wide.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            ptr::null_mut(),
            &mut len,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => return Ok(None),
        0 if kind == REG_SZ && len.is_multiple_of(2) && len <= 1 << 20 => {}
        0 => return Err(format!("注册表 {name} 类型或长度异常")),
        _ => return Err(format!("查询注册表 {name} 长度失败 (code {status})")),
    }
    let mut buf = vec![0u16; (len as usize / 2).max(1)];
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            wide.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if status != 0 {
        return Err(format!("读取注册表 {name} 失败 (code {status})"));
    }
    if kind != REG_SZ || !len.is_multiple_of(2) || len as usize / 2 > buf.len() {
        return Err(format!("注册表 {name} 在读取期间已变更"));
    }
    buf.truncate(len as usize / 2);
    let value = buf.strip_suffix(&[0]).unwrap_or(&buf);
    if value.contains(&0) {
        return Err(format!("注册表 {name} 包含无效的空字符"));
    }
    String::from_utf16(value)
        .map(Some)
        .map_err(|_| format!("注册表 {name} 不是有效的 UTF-16 字符串"))
}

fn remove_value(hkey: HKEY, name: &str) -> Result<(), String> {
    let status = unsafe { RegDeleteValueW(hkey, to_wide(name).as_ptr()) };
    match status {
        0 | ERROR_FILE_NOT_FOUND => Ok(()),
        _ => Err(format!("删除注册表值 {name} 失败 (code {status})")),
    }
}

fn write_reg_dword(hkey: HKEY, name: &str, value: Option<u32>) -> Result<(), String> {
    let Some(value) = value else {
        return remove_value(hkey, name);
    };
    let wide = to_wide(name);
    let status = unsafe {
        RegSetValueExW(
            hkey,
            wide.as_ptr(),
            0,
            REG_DWORD,
            (&value as *const u32).cast(),
            4,
        )
    };
    if status != 0 {
        return Err(format!("写入注册表 {name} 失败 (code {status})"));
    }
    Ok(())
}

fn write_reg_string(hkey: HKEY, name: &str, value: Option<&str>) -> Result<(), String> {
    let Some(value) = value else {
        return remove_value(hkey, name);
    };
    if value.contains('\0') {
        return Err(format!("注册表 {name} 包含无效的空字符"));
    }
    let wide_name = to_wide(name);
    let wide_val = to_wide(value);
    let bytes_len = u32::try_from(size_of_val(wide_val.as_slice()))
        .map_err(|_| format!("注册表 {name} 内容过长"))?;
    let status = unsafe {
        RegSetValueExW(
            hkey,
            wide_name.as_ptr(),
            0,
            REG_SZ,
            wide_val.as_ptr().cast(),
            bytes_len,
        )
    };
    if status != 0 {
        return Err(format!("写入注册表 {name} 失败 (code {status})"));
    }
    Ok(())
}

fn read_snapshot(key: HKEY) -> Result<Snapshot, String> {
    Ok(Snapshot {
        enabled: read_reg_dword(key, "ProxyEnable")?,
        server: read_reg_string(key, "ProxyServer")?,
        bypass: read_reg_string(key, "ProxyOverride")?,
    })
}

pub(super) struct WinInet;

impl Backend for WinInet {
    fn needs_journal(&self) -> bool {
        true
    }

    fn read(&self) -> Result<Snapshot, String> {
        let key = open_internet_settings(KEY_READ)?;
        read_snapshot(key.0)
    }

    fn replace(&self, expected: &Snapshot, next: &Snapshot) -> Result<(), String> {
        let key = open_internet_settings(KEY_READ | KEY_SET_VALUE)?;
        let hkey = key.0;
        let mut staged = expected.clone();
        let check = |expected: &Snapshot| {
            if read_snapshot(hkey)? != *expected {
                return Err("系统代理已被其他程序修改".to_owned());
            }
            Ok(())
        };

        // Disable before removing the server. When enabling, write the
        // server and bypass list before the switch can take effect.
        if staged.enabled != next.enabled && next.enabled.unwrap_or(0) == 0 {
            check(&staged)?;
            write_reg_dword(hkey, "ProxyEnable", next.enabled)?;
            staged.enabled = next.enabled;
        }
        if staged.server != next.server {
            check(&staged)?;
            write_reg_string(hkey, "ProxyServer", next.server.as_deref())?;
            staged.server.clone_from(&next.server);
        }
        if staged.bypass != next.bypass {
            check(&staged)?;
            write_reg_string(hkey, "ProxyOverride", next.bypass.as_deref())?;
            staged.bypass.clone_from(&next.bypass);
        }
        if staged.enabled != next.enabled {
            check(&staged)?;
            write_reg_dword(hkey, "ProxyEnable", next.enabled)?;
        }
        for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
            if unsafe { InternetSetOptionW(ptr::null_mut(), option, ptr::null_mut(), 0) } == 0 {
                let error = std::io::Error::last_os_error();
                return Err(format!("通知 WinINet 失败 (option {option}): {error}"));
            }
        }
        Ok(())
    }

    fn winhttp(&self) -> Result<String, String> {
        let out = Command::new("netsh")
            .args(["winhttp", "show", "proxy"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("执行 netsh 失败: {e}"))?;
        if !out.status.success() {
            return Err(format!("读取 WinHTTP 状态失败 ({})", out.status));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn auto_config(&self) -> Result<bool, String> {
        let key = open_internet_settings(KEY_READ)?;
        Ok(read_reg_string(key.0, "AutoConfigURL")?.is_some_and(|s| !s.trim().is_empty()))
    }
}
