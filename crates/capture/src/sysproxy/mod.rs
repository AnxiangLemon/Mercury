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

pub(crate) struct ProxyStatus {
    pub(crate) state: &'static str,
    pub(crate) server: String,
    pub(crate) message: String,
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
    fn auto_config(&self) -> Result<bool, String> {
        Ok(false)
    }
}

fn same_applied_server(actual: Option<&str>, applied: Option<&str>) -> bool {
    if actual == applied {
        return true;
    }
    let (Some(actual), Some(applied)) = (actual, applied) else {
        return false;
    };
    applied
        .strip_prefix("http=")
        .and_then(|v| v.split_once(";https="))
        .is_some_and(|(http, https)| !http.is_empty() && http == https && actual.trim() == http)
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
        let matches_applied =
            same_applied_server(current.server.as_deref(), self.applied.server.as_deref());
        if !matches_applied
            && (current.server != self.original.server || current.enabled != self.original.enabled)
        {
            return current.clone();
        }
        let mut next = current.clone();
        if current.enabled == self.applied.enabled {
            next.enabled = self.original.enabled;
        }
        if matches_applied {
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
}

#[derive(Default)]
struct ProxyState {
    pending: Option<Pending>,
    // Recovery can fail before acquiring the journal lock or reading a Change.
    // Keep the reason available even if no UI was listening during startup.
    recovery_error: Option<String>,
}

impl ProxyState {
    fn active(&self) -> Option<&Pending> {
        self.pending
            .as_ref()
            .filter(|_| self.recovery_error.is_none())
    }
}

pub struct SystemProxy {
    backend: Arc<dyn Backend>,
    journal: Option<PathBuf>,
    state: Mutex<ProxyState>,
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
            state: Mutex::default(),
        }
    }

    pub fn read_current(&self) -> Result<ProxyConfig, String> {
        self.backend.read().map(Into::into)
    }

    pub(crate) fn status(&self) -> ProxyStatus {
        let guard = self.state.lock();
        let current = self.backend.read();
        let (state, message) = match (&guard.recovery_error, &guard.pending, &current) {
            (Some(error), _, _) => ("recoveryPending", format!("系统代理恢复未完成，{error}")),
            (_, _, Err(error)) => ("unknown", format!("无法读取系统代理，{error}")),
            (_, None, _) => ("inactive", String::new()),
            (_, Some(pending), Ok(actual))
                if actual.enabled == pending.change.applied.enabled
                    && same_applied_server(
                        actual.server.as_deref(),
                        pending.change.applied.server.as_deref(),
                    )
                    && actual.bypass == pending.change.applied.bypass =>
            {
                ("active", String::new())
            }
            (_, _, Ok(actual)) if actual.enabled.unwrap_or_default() == 0 => {
                ("changed", "系统代理已被关闭".into())
            }
            (_, Some(pending), Ok(actual))
                if !same_applied_server(
                    actual.server.as_deref(),
                    pending.change.applied.server.as_deref(),
                ) =>
            {
                let expected = pending.change.applied.server.as_deref().unwrap_or_default();
                ("changed", format!("系统代理地址已变更，预期为 {expected}"))
            }
            _ => ("changed", "系统代理启用状态或绕过列表已变更".into()),
        };
        ProxyStatus {
            state,
            server: current.ok().and_then(|s| s.server).unwrap_or_default(),
            message,
        }
    }

    pub fn show_winhttp_proxy(&self) -> Result<String, String> {
        self.backend.winhttp()
    }

    pub fn pac_enabled(&self) -> Option<bool> {
        self.backend.auto_config().ok()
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
        let mut state = self.state.lock();
        if let Some(previous) = state.active() {
            return if previous.change.applied == applied && self.backend.read()? == applied {
                Ok(())
            } else {
                Err("系统代理配置已变化，请先停止代理".into())
            };
        }
        // A failed rollback always has priority over a new session.
        self.restore_locked(&mut state)?;
        let lease = self.lock_journal()?;
        if let Some(path) = &self.journal
            && path.try_exists().map_err(|e| e.to_string())?
        {
            let error = "上次系统代理配置尚未恢复，请先恢复";
            state.recovery_error.get_or_insert_with(|| error.into());
            return Err(error.into());
        }
        let original = self.backend.read()?;
        let change = Change { original, applied };
        if let Some(path) = &self.journal {
            let bytes = serde_json::to_vec(&change).map_err(|e| e.to_string())?;
            mercury_core::atomic_write(path, &bytes)?;
        }
        state.recovery_error = None;
        let pending = state.pending.insert(Pending {
            change,
            _lease: lease,
        });
        match self.write_verified(&pending.change.original, &pending.change.applied) {
            Ok(()) => Ok(()),
            Err(error) => match self.restore_locked(&mut state) {
                Ok(()) => Err(error),
                Err(rollback) => Err(format!("{error}，回滚失败: {rollback}")),
            },
        }
    }

    pub fn is_set(&self) -> bool {
        self.state.lock().pending.is_some()
    }

    // WinHTTP is a separate configuration. This WinINet manager never imports
    // or resets it. Retain the status accessor for existing frontends.
    pub fn winhttp_sync_failed(&self) -> bool {
        false
    }

    fn restore_locked(&self, state: &mut ProxyState) -> Result<(), String> {
        let Some(pending) = state.pending.as_ref() else {
            return Ok(());
        };
        let result = self.restore_change(&pending.change);
        state.recovery_error = result.as_ref().err().cloned();
        if result.is_ok() {
            state.pending = None;
        }
        result
    }

    fn restore_change(&self, change: &Change) -> Result<(), String> {
        let current = self.backend.read()?;
        let next = change.rollback(&current);
        // If a notification failed after the last registry write, retry it
        // even when the registry already matches the original values.
        if next != current
            || (current.server == change.original.server
                && current.enabled == change.original.enabled)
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
        Ok(())
    }

    pub fn restore(&self) -> Result<(), String> {
        self.restore_locked(&mut self.state.lock())
    }

    /// Recover our own interrupted session only. Do not infer ownership from
    /// the address, the default port or a substring of another proxy's URI.
    pub fn recover_stale(&self) -> Result<(), String> {
        self.recover(false)
    }

    pub(crate) fn retry_restore(&self) -> Result<(), String> {
        self.recover(true)
    }

    fn recover(&self, manual: bool) -> Result<(), String> {
        let mut state = self.state.lock();
        if state.active().is_some() {
            return if manual {
                Err("系统代理正在使用，请先停止代理捕获".into())
            } else {
                Ok(())
            };
        }
        if state.pending.is_none() {
            let result = self.read_journal();
            state.recovery_error = result.as_ref().err().cloned();
            state.pending = result?;
        }
        self.restore_locked(&mut state)
    }

    fn read_journal(&self) -> Result<Option<Pending>, String> {
        let Some(path) = &self.journal else {
            return Ok(None);
        };
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(None);
        }
        let lease = self.lock_journal()?;
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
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
        Ok(Some(Pending {
            change,
            _lease: lease,
        }))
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
