#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const CAPTURE_BYPASS: &str = "127.0.0.1;localhost;<-loopback>;<local>;*.local";
const JOURNAL: &str = "capture-proxy-v1.json";

#[derive(Debug, Clone, Default)]
pub struct ProxyConfig {
    pub enabled: bool,
    pub server: String,
    pub bypass: String,
}

// An absent registry value must be removed on rollback, not replaced by an
// empty string or zero. Keep this distinction out of the public status DTO.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    enabled: Option<u32>,
    server: Option<String>,
    bypass: Option<String>,
}

impl Snapshot {
    fn new(enabled: bool, server: &str, bypass: &str) -> Self {
        Self {
            enabled: Some(u32::from(enabled)),
            server: Some(server.to_owned()),
            bypass: Some(bypass.to_owned()),
        }
    }
}

impl From<Snapshot> for ProxyConfig {
    fn from(value: Snapshot) -> Self {
        Self {
            enabled: value.enabled.unwrap_or(0) != 0,
            server: value.server.unwrap_or_default(),
            bypass: value.bypass.unwrap_or_default(),
        }
    }
}

trait Backend: Send + Sync {
    fn needs_journal(&self) -> bool {
        false
    }
    fn read(&self) -> Result<Snapshot, String>;
    fn replace(&self, expected: &Snapshot, next: &Snapshot) -> Result<(), String>;
    fn winhttp(&self) -> Result<String, String> {
        Ok(String::new())
    }
}

#[derive(Default)]
struct Memory(Mutex<Snapshot>);

impl Backend for Memory {
    fn read(&self) -> Result<Snapshot, String> {
        Ok(self.0.lock().clone())
    }

    fn replace(&self, expected: &Snapshot, next: &Snapshot) -> Result<(), String> {
        let mut current = self.0.lock();
        if *current != *expected {
            return Err("系统代理已被其他程序修改".into());
        }
        *current = next.clone();
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    original: Snapshot,
    applied: Snapshot,
}

impl Change {
    fn rollback(&self, current: &Snapshot) -> Snapshot {
        // A different proxy is now in charge. In particular do not disable it
        // just because ProxyEnable is also 1.
        if current.server != self.applied.server
            && (current.server != self.original.server || current.enabled != self.original.enabled)
        {
            return current.clone();
        }
        let mut next = current.clone();
        if current.enabled == self.applied.enabled {
            next.enabled = self.original.enabled;
        }
        if current.server == self.applied.server {
            next.server.clone_from(&self.original.server);
        }
        if current.bypass == self.applied.bypass {
            next.bypass.clone_from(&self.original.bypass);
        }
        next
    }
}

struct Pending {
    change: Change,
    // OS releases this lock even if the process is killed. Never delete the
    // lock file: another process might already have opened it.
    _lease: Option<File>,
    active: bool,
}

pub struct SystemProxy {
    backend: Arc<dyn Backend>,
    journal: Option<PathBuf>,
    pending: Mutex<Option<Pending>>,
}

impl Default for SystemProxy {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemProxy {
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            let path = std::env::var_os("LOCALAPPDATA")
                .or_else(|| std::env::var_os("APPDATA"))
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|dir| dir.join("com.mercurytools.rust").join("data").join(JOURNAL));
            Self::with_backend(Arc::new(windows::WinInet), path)
        }
        #[cfg(not(windows))]
        Self::isolated()
    }

    pub fn for_data_dir(dir: &Path) -> Self {
        #[cfg(windows)]
        {
            Self::with_backend(Arc::new(windows::WinInet), Some(dir.join(JOURNAL)))
        }
        #[cfg(not(windows))]
        {
            let _ = dir;
            Self::isolated()
        }
    }

    /// No registry access, WinHTTP commands or recovery files.
    pub fn isolated() -> Self {
        Self::with_backend(Arc::new(Memory::default()), None)
    }

    fn with_backend(backend: Arc<dyn Backend>, journal: Option<PathBuf>) -> Self {
        Self {
            backend,
            journal,
            pending: Mutex::new(None),
        }
    }

    pub fn read_current(&self) -> Result<ProxyConfig, String> {
        self.backend.read().map(Into::into)
    }

    pub fn show_winhttp_proxy(&self) -> Result<String, String> {
        self.backend.winhttp()
    }

    fn lock_journal(&self) -> Result<Option<File>, String> {
        let Some(path) = &self.journal else {
            if self.backend.needs_journal() {
                return Err("未配置代理恢复目录，无法更改系统代理".into());
            }
            return Ok(None);
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("创建代理恢复目录失败: {e}"))?;
        }
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))
            .map_err(|e| format!("打开代理恢复锁失败: {e}"))?;
        file.try_lock()
            .map_err(|e| format!("代理恢复锁不可用: {e}"))?;
        Ok(Some(file))
    }

    fn write_verified(&self, current: &Snapshot, next: &Snapshot) -> Result<(), String> {
        self.backend.replace(current, next)?;
        if self.backend.read()? != *next {
            return Err("系统代理写入后校验失败".into());
        }
        Ok(())
    }

    pub fn set_proxy(&self, host: &str, port: u16) -> Result<(), String> {
        let endpoint = crate::proxy::upstream::format_host_port(host, port);
        let applied = Snapshot::new(
            true,
            &format!("http={endpoint};https={endpoint}"),
            CAPTURE_BYPASS,
        );
        let mut pending = self.pending.lock();
        if let Some(previous) = pending.as_ref()
            && previous.active
        {
            return if previous.change.applied == applied && self.backend.read()? == applied {
                Ok(())
            } else {
                Err("系统代理配置已变化，请先停止代理".into())
            };
        }
        // A failed rollback always has priority over a new session.
        self.restore_locked(&mut pending)?;
        let lease = self.lock_journal()?;
        if let Some(path) = &self.journal
            && path.try_exists().map_err(|e| e.to_string())?
        {
            return Err("上次系统代理配置尚未恢复，请先恢复".into());
        }
        let original = self.backend.read()?;
        let change = Change { original, applied };
        if let Some(path) = &self.journal {
            let bytes = serde_json::to_vec(&change).map_err(|e| e.to_string())?;
            mercury_core::atomic_write(path, &bytes)?;
        }
        let state = pending.insert(Pending {
            change,
            _lease: lease,
            active: false,
        });
        match self.write_verified(&state.change.original, &state.change.applied) {
            Ok(()) => {
                state.active = true;
                Ok(())
            }
            Err(error) => match self.restore_locked(&mut pending) {
                Ok(()) => Err(error),
                Err(rollback) => Err(format!("{error}，回滚失败: {rollback}")),
            },
        }
    }

    pub fn is_set(&self) -> bool {
        self.pending.lock().is_some()
    }

    // WinHTTP is a separate configuration. This WinINet manager never imports
    // or resets it. Retain the status accessor for existing frontends.
    pub fn winhttp_sync_failed(&self) -> bool {
        false
    }

    fn restore_locked(&self, pending: &mut Option<Pending>) -> Result<(), String> {
        let Some(state) = pending.as_mut() else {
            return Ok(());
        };
        state.active = false;
        let current = self.backend.read()?;
        let next = state.change.rollback(&current);
        // If a notification failed after the last registry write, retry it
        // even when the registry already matches the original values.
        if next != current
            || (current.server == state.change.original.server
                && current.enabled == state.change.original.enabled)
        {
            self.write_verified(&current, &next)?;
        }
        if let Some(path) = &self.journal {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => return Err(format!("清理代理恢复记录失败: {err}")),
            }
        }
        *pending = None;
        Ok(())
    }

    pub fn restore(&self) -> Result<(), String> {
        self.restore_locked(&mut self.pending.lock())
    }

    /// Recover our own interrupted session only. Do not infer ownership from
    /// the address, the default port or a substring of another proxy's URI.
    pub fn recover_stale(&self) -> Result<(), String> {
        let mut pending = self.pending.lock();
        if let Some(state) = pending.as_ref() {
            return if state.active {
                Ok(())
            } else {
                self.restore_locked(&mut pending)
            };
        }
        let Some(path) = &self.journal else {
            return Ok(());
        };
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(());
        }
        let lease = self.lock_journal()?;
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(format!("读取系统代理恢复记录失败: {err}")),
        };
        let change: Change =
            serde_json::from_slice(&bytes).map_err(|e| format!("系统代理恢复记录无效: {e}"))?;
        let server = change.applied.server.as_deref().unwrap_or_default();
        if change.applied.enabled != Some(1)
            || change.applied.bypass.as_deref() != Some(CAPTURE_BYPASS)
            || !server
                .strip_prefix("http=")
                .and_then(|v| v.split_once(";https="))
                .is_some_and(|(http, https)| !http.is_empty() && http == https)
        {
            return Err("系统代理恢复记录与本应用配置不符".into());
        }
        *pending = Some(Pending {
            change,
            _lease: lease,
            active: false,
        });
        self.restore_locked(&mut pending)
    }

    pub fn force_restore_if_stale(&self, _port: u16) {
        let _ = self.recover_stale();
    }
}

impl Drop for SystemProxy {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

pub fn get_system_proxy() -> Result<ProxyConfig, String> {
    #[cfg(windows)]
    {
        windows::WinInet.read().map(Into::into)
    }
    #[cfg(not(windows))]
    {
        unix::get_system_proxy()
    }
}

pub fn apply_system_proxy(enabled: bool, server: &str, bypass: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let current = windows::WinInet.read()?;
        windows::WinInet.replace(&current, &Snapshot::new(enabled, server, bypass))
    }
    #[cfg(not(windows))]
    {
        unix::set_system_proxy(enabled, server, bypass)
    }
}

pub fn show_winhttp_proxy() -> Result<String, String> {
    #[cfg(windows)]
    {
        windows::WinInet.winhttp()
    }
    #[cfg(not(windows))]
    {
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests;
