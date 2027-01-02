pub mod filter;
pub mod shim;
pub mod sni;

#[cfg(not(windows))]
mod windivert_other;
#[cfg(windows)]
mod windivert_windows;

use crate::helper::global_helper;
use crate::process::is_elevated;
use crate::proxy::{CaptureManager, session::Session};
use crate::types::{DEFAULT_SHIM_PORT, RedirectStatus};
use filter::RedirectFilter;
use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[cfg(not(windows))]
pub use windivert_other::{
    lookup_original_target, start_windivert, stop_windivert, windivert_available,
};
#[cfg(windows)]
pub(crate) use windivert_windows::stop_windivert_checked;
#[cfg(windows)]
pub use windivert_windows::{
    lookup_original_target, start_windivert, stop_windivert, windivert_available,
};
#[cfg(not(windows))]
fn stop_windivert_checked() -> Result<(), String> {
    stop_windivert();
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Backend {
    Local,
    Helper,
    Direct,
}

impl Backend {
    fn ready(self) -> bool {
        match self {
            Self::Local => false,
            Self::Helper => global_helper().windivert_running(),
            Self::Direct => windivert_available(),
        }
    }
}

// Ownership transfers from startup to the published run. If the startup future
// disappears while a blocking operation is in flight, dropping its result still
// rolls back the operation, before a subsequent start is allowed to proceed.
struct DriverLease {
    backend: Backend,
    complete: CancellationToken,
    stop_error: Arc<OnceLock<String>>,
}

impl Drop for DriverLease {
    fn drop(&mut self) {
        let result = match self.backend {
            Backend::Local => Ok(()),
            Backend::Helper => global_helper().stop_windivert_checked(),
            Backend::Direct => stop_windivert_checked(),
        };
        if let Err(error) = result {
            eprintln!("停止透明重定向失败: {error}");
            let _ = self.stop_error.set(error);
        }
        self.complete.cancel();
    }
}

enum Phase {
    Starting,
    Running { addr: String, lease: DriverLease },
    Stopping,
}

struct Run {
    phase: Mutex<Phase>,
    session: Session,
    runtime: Option<tokio::runtime::Handle>,
    cancelled: CancellationToken,
    startup_done: CancellationToken,
    complete: CancellationToken,
    stop_error: Arc<OnceLock<String>>,
}

impl Run {
    fn stop(&self) -> Option<DriverLease> {
        let old = std::mem::replace(&mut *self.phase.lock(), Phase::Stopping);
        self.cancelled.cancel();
        self.session.stop();
        match old {
            Phase::Running { lease, .. } => Some(lease),
            _ => None,
        }
    }

    fn draining(&self) -> bool {
        matches!(*self.phase.lock(), Phase::Stopping)
            && (!self.startup_done.is_cancelled()
                || !self.complete.is_cancelled()
                || self.session.draining())
    }

    async fn drain(&self) -> Result<(), String> {
        tokio::time::timeout(Duration::from_secs(6), async {
            // The startup future owns the bound sockets until publication.
            self.startup_done.cancelled().await;
            self.complete.cancelled().await;
        })
        .await
        .map_err(|_| "等待透明重定向退出超时".to_owned())?;
        self.session.drain().await
    }
}

struct PendingRun(Arc<Run>);

impl Drop for PendingRun {
    fn drop(&mut self) {
        // Publication and Stop are serialized by the same phase lock.
        let mut phase = self.0.phase.lock();
        if matches!(*phase, Phase::Starting) {
            *phase = Phase::Stopping;
            self.0.cancelled.cancel();
            self.0.session.stop();
        }
        self.0.startup_done.cancel();
    }
}

#[derive(Default)]
pub struct GlobalRedirectManager {
    state: Mutex<Option<Arc<Run>>>,
}

impl GlobalRedirectManager {
    pub fn new() -> Self {
        Self::default()
    }

    fn running(&self) -> Option<(String, Backend)> {
        let run = self.state.lock().clone()?;
        match &*run.phase.lock() {
            Phase::Running { addr, lease } => Some((addr.clone(), lease.backend)),
            _ => None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running().is_some()
    }

    pub fn uses_windivert(&self) -> bool {
        self.running()
            .is_some_and(|(_, backend)| backend != Backend::Local)
    }

    pub fn status(&self, proxy_running: bool, proxy_port: u16) -> RedirectStatus {
        let active = self.running();
        RedirectStatus {
            shim_running: active.is_some(),
            windivert_ready: active.as_ref().is_some_and(|(_, backend)| backend.ready()),
            shim_addr: active
                .map(|(addr, _)| addr)
                .unwrap_or_else(|| format!("127.0.0.1:{DEFAULT_SHIM_PORT}")),
            proxy_running,
            proxy_port,
            helper_connected: global_helper().is_connected(),
        }
    }

    fn reserve(&self) -> Result<(PendingRun, DriverLease, Option<Arc<Run>>), String> {
        let mut state = self.state.lock();
        if let Some(previous) = state.as_ref() {
            match &*previous.phase.lock() {
                Phase::Starting => return Err("透明重定向正在启动".into()),
                Phase::Running { .. } => return Err("透明重定向已在运行".into()),
                Phase::Stopping
                    if !previous.complete.is_cancelled()
                        || !previous.startup_done.is_cancelled() =>
                {
                    return Err("上一次透明重定向仍在退出".into());
                }
                Phase::Stopping => {}
            }
        }
        let run = Arc::new(Run {
            phase: Mutex::new(Phase::Starting),
            session: Session::default(),
            runtime: tokio::runtime::Handle::try_current().ok(),
            cancelled: CancellationToken::new(),
            startup_done: CancellationToken::new(),
            complete: CancellationToken::new(),
            stop_error: Arc::default(),
        });
        let lease = DriverLease {
            backend: Backend::Local,
            complete: run.complete.clone(),
            stop_error: run.stop_error.clone(),
        };
        let old = state.replace(run.clone());
        Ok((PendingRun(run), lease, old))
    }

    pub async fn start(
        &self,
        proxy: Arc<CaptureManager>,
        shim_port: u16,
        use_windivert: bool,
        mut filter: RedirectFilter,
    ) -> Result<String, String> {
        let port = if shim_port == 0 {
            DEFAULT_SHIM_PORT
        } else {
            shim_port
        };
        if let Some((addr, backend)) = self.running() {
            if use_windivert != (backend != Backend::Local) || addr != format!("127.0.0.1:{port}") {
                return Err("现有透明监听模式或端口不同，请先停止再启动".into());
            }
            if use_windivert && !backend.ready() {
                return Err("透明监听仍在运行，但重定向后端已退出，请先停止再启动".into());
            }
            return Ok("全局透明重定向已在运行".into());
        }
        let (pending, mut lease, previous) = self.reserve()?;
        let run = &pending.0;
        if let Some(old) = previous {
            old.drain().await?;
        }
        if run.cancelled.is_cancelled() {
            return Err("透明重定向启动已取消".into());
        }
        let backend = if !use_windivert {
            Backend::Local
        } else if is_elevated() {
            Backend::Direct
        } else {
            Backend::Helper
        };
        let listeners = shim::Listeners::bind(port, use_windivert)?;
        let addr = listeners.display_addr();
        let port = listeners.port;
        let mut msg = listeners.configure_redirect(&mut filter);
        let resolver: shim::TargetResolver = match backend {
            Backend::Local => Arc::new(|_, _| None),
            Backend::Helper => Arc::new(|local, remote| global_helper().lookup_nat(local, remote)),
            Backend::Direct => Arc::new(lookup_original_target),
        };
        if use_windivert {
            let self_pid = std::process::id();
            if !filter.excluded_pids.contains(&self_pid) {
                filter.excluded_pids.push(self_pid);
            }
            let mode = if backend == Backend::Helper {
                "提权守护模式"
            } else {
                "内核直连模式"
            };
            msg.push_str(&format!(
                " · WinDivert {} [{mode}]，系统代理保持原状",
                filter.describe()
            ));
            let cancel = run.cancelled.clone();
            lease = tokio::task::spawn_blocking(move || {
                if cancel.is_cancelled() {
                    return Err("透明重定向启动已取消".to_owned());
                }
                if backend == Backend::Helper {
                    global_helper().start_windivert_until(port, filter, cancel.clone())?;
                } else {
                    start_windivert(port, filter)?;
                }
                lease.backend = backend;
                if cancel.is_cancelled() {
                    return Err("透明重定向启动已取消".to_owned());
                }
                Ok(lease)
            })
            .await
            .map_err(|e| format!("启动透明重定向线程异常: {e}"))??;
        } else {
            msg.push_str(&format!(" · 本地透明/Proxifier 入口 {addr}"));
        }
        let mut phase = run.phase.lock();
        if !matches!(*phase, Phase::Starting) {
            drop(phase);
            tokio::task::spawn_blocking(move || drop(lease));
            return Err("透明重定向启动已取消".into());
        }
        listeners.serve(&run.session, proxy, resolver);
        *phase = Phase::Running { addr, lease };
        Ok(msg)
    }

    pub fn stop(&self) -> bool {
        let run = self.state.lock().clone();
        let lease = run.and_then(|s| s.stop());
        lease.is_some_and(|lease| lease.backend != Backend::Local)
    }

    pub fn draining(&self) -> bool {
        self.state.lock().as_ref().is_some_and(|run| run.draining())
    }

    pub(crate) async fn wait_until_stopped(&self) -> Result<(), String> {
        let Some(run) = self.state.lock().clone() else {
            return Ok(());
        };
        if !matches!(*run.phase.lock(), Phase::Stopping) {
            return Err("请先停止透明捕获再导入会话".into());
        }
        run.drain().await
    }

    pub(crate) fn begin_shutdown(&self) -> Option<crate::proxy::ShutdownTask> {
        let run = self.state.lock().clone()?;
        let lease = run.stop();
        let runtime = run.runtime.clone();
        Some((
            runtime,
            Box::pin(async move {
                if lease.as_ref().is_some_and(|l| l.backend != Backend::Local) {
                    tokio::task::spawn_blocking(move || drop(lease));
                } else {
                    drop(lease);
                }
                run.drain().await?;
                if let Some(error) = run.stop_error.get() {
                    return Err(error.clone());
                }
                Ok(())
            }),
        ))
    }

    pub async fn stop_and_wait(&self) -> Result<bool, String> {
        let Some(run) = self.state.lock().clone() else {
            return Ok(false);
        };
        let lease = run.stop();
        let was_wd = lease.as_ref().is_some_and(|l| l.backend != Backend::Local);
        if was_wd {
            // The lease signals completion only after the backend has stopped.
            // Dropping this caller cannot abort cleanup.
            tokio::task::spawn_blocking(move || drop(lease));
        } else {
            drop(lease);
        }
        run.drain().await?;
        if let Some(error) = run.stop_error.get() {
            return Err(error.clone());
        }
        Ok(was_wd)
    }
}

impl Drop for GlobalRedirectManager {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_before_publication_owns_cleanup_until_lease_returns() {
        let manager = GlobalRedirectManager::new();
        let (pending, lease, _) = manager.reserve().unwrap();
        assert!(!manager.is_running());
        assert!(manager.reserve().is_err());
        assert!(!manager.stop());
        assert!(pending.0.cancelled.is_cancelled());
        assert!(manager.reserve().is_err());
        drop(lease);
        assert!(manager.reserve().is_err());
        drop(pending);
        assert!(!manager.stop_and_wait().await.unwrap());
        let (next, lease, _) = manager.reserve().unwrap();
        assert!(!next.0.cancelled.is_cancelled());
        let run = next.0.clone();
        drop(next);
        assert!(run.cancelled.is_cancelled());
        drop(lease);
        run.drain().await.unwrap();
    }

    #[tokio::test]
    async fn stopping_reports_backend_cleanup_failure_after_drain() {
        let manager = GlobalRedirectManager::new();
        let (pending, lease, _) = manager.reserve().unwrap();
        lease.stop_error.set("mock timeout".into()).unwrap();
        drop(pending);
        drop(lease);
        assert_eq!(manager.stop_and_wait().await.unwrap_err(), "mock timeout");
    }

    #[tokio::test]
    async fn local_only_stop_and_restart_release_the_port() {
        let tmp = tempfile::tempdir().unwrap();
        let proxy = CaptureManager::isolated(mercury_core::Context::new(tmp.path().to_owned()));
        let manager = GlobalRedirectManager::new();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        for _ in 0..2 {
            manager
                .start(proxy.clone(), port, false, RedirectFilter::default())
                .await
                .unwrap();
            let status = manager.status(false, 0);
            assert!(status.shim_running);
            assert!(!status.windivert_ready);
            let different_port = if port == u16::MAX { port - 1 } else { port + 1 };
            assert!(
                manager
                    .start(
                        proxy.clone(),
                        different_port,
                        false,
                        RedirectFilter::default()
                    )
                    .await
                    .is_err()
            );
            assert!(!manager.stop_and_wait().await.unwrap());
            assert!(!manager.is_running());
        }
    }
}
