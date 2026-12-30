use super::filter::RedirectFilter;
use crate::proxy::{CaptureManager, TransparentTarget, session::Session};
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

pub type TargetResolver =
    Arc<dyn Fn(SocketAddr, SocketAddr) -> Option<TransparentTarget> + Send + Sync>;

const MAX_PENDING_RESOLUTIONS: usize = 16;

// Resolve the available families before starting tasks or a redirect. Retaining
// the sockets here also makes startup rollback independent of the Tokio scheduler.
pub(super) struct Listeners {
    v4: TcpListener,
    v6: Result<TcpListener, String>,
    pub(super) port: u16,
}

impl Listeners {
    pub(super) fn bind(port: u16, all: bool) -> Result<Self, String> {
        let v4 = if all {
            Ipv4Addr::UNSPECIFIED
        } else {
            Ipv4Addr::LOCALHOST
        };
        let addr = SocketAddr::from((v4, port));
        let listener = std::net::TcpListener::bind(addr)
            .map_err(|e| format!("绑定透明监听端口 ({addr}) 失败: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("设置透明端口非阻塞失败: {e}"))?;
        let v4 = TcpListener::from_std(listener).map_err(|e| format!("注册 IPv4 监听失败: {e}"))?;
        let port = v4
            .local_addr()
            .map_err(|e| format!("读取监听地址失败: {e}"))?
            .port();
        let v6 = bind_v6_only_listener(port, all)
            .map_err(|e| format!("IPv6 透明端口 {port} 未启动: {e}"));
        Ok(Self { v4, v6, port })
    }

    // Apply the constraint before selecting the direct or serialized helper
    // path. The UI displays this single startup message after publication.
    pub(super) fn configure_redirect(&self, filter: &mut RedirectFilter) -> String {
        if let Err(warning) = &self.v6 {
            filter.ipv4_only = true;
            return format!("透明抓包已启动（仅 IPv4），{warning}");
        }
        let mode = if filter.ipv4_only {
            "仅 IPv4"
        } else {
            "双栈"
        };
        format!("{mode}透明抓包已启动 (:{})", self.port)
    }

    pub(super) fn display_addr(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub(super) fn serve(
        self,
        session: &Session,
        proxy: Arc<CaptureManager>,
        resolver: TargetResolver,
    ) {
        let permits = Arc::new(Semaphore::new(MAX_PENDING_RESOLUTIONS));
        for listener in [Some(self.v4), self.v6.ok()].into_iter().flatten() {
            let clients = session.clone();
            let proxy = proxy.clone();
            let resolver = resolver.clone();
            let permits = permits.clone();
            session.spawn(async move {
                loop {
                    let (client, peer) = match listener.accept().await {
                        Ok(pair) => pair,
                        Err(e) => {
                            proxy.emit_warn(format!("透明端口接受连接失败: {e}"));
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    };
                    let _ = client.set_nodelay(true);
                    let Ok(local) = client.local_addr() else {
                        continue;
                    };
                    let Ok(permit) = permits.clone().acquire_owned().await else {
                        return;
                    };
                    let resolve = resolver.clone();
                    let mgr = proxy.clone();
                    clients.spawn(async move {
                        // The synchronous resolver can wait on an IPC round trip.
                        // Keep the permit until the blocking operation actually ends.
                        let target = tokio::task::spawn_blocking(move || {
                            let _permit = permit;
                            resolve(local, peer)
                        })
                        .await;
                        match target {
                            Ok(target) => {
                                mgr.handle_transparent_connection(client, peer, target)
                                    .await
                            }
                            Err(e) => mgr.emit_warn(format!("透明端口地址查询失败: {e}")),
                        }
                    });
                }
            });
        }
    }
}

/// Compatibility entry point for callers that provide their own cancellation token.
pub async fn start_transparent_listener(
    shim_port: u16,
    bind_all_interfaces: bool,
    proxy: Arc<CaptureManager>,
    resolver: TargetResolver,
    cancel: CancellationToken,
) -> Result<(String, u16), String> {
    if cancel.is_cancelled() {
        return Err("透明监听启动已取消".into());
    }
    let listeners = Listeners::bind(shim_port, bind_all_interfaces)?;
    let addr = listeners.display_addr();
    let port = listeners.port;
    if let Err(warning) = &listeners.v6 {
        proxy.emit_warn(warning);
    }
    let session = Session::default();
    listeners.serve(&session, proxy, resolver);
    tokio::spawn(async move {
        cancel.cancelled().await;
        session.stop();
        let _ = session.drain().await;
    });
    Ok((addr, port))
}

fn bind_v6_only_listener(port: u16, all_interfaces: bool) -> std::io::Result<TcpListener> {
    let ip = if all_interfaces {
        Ipv6Addr::UNSPECIFIED
    } else {
        Ipv6Addr::LOCALHOST
    };
    let sock = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    sock.set_only_v6(true)?;
    sock.set_nonblocking(true)?;
    sock.bind(&SocketAddr::from((ip, port)).into())?;
    sock.listen(1024)?;
    TcpListener::from_std(sock.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;
    use tokio::time::timeout;

    #[tokio::test]
    async fn local_port_reports_ipv6_failure_and_remains_ipv4_only() {
        let held = bind_v6_only_listener(0, false).ok();
        let port = held.as_ref().map_or(0, |s| s.local_addr().unwrap().port());
        let listeners = Listeners::bind(port, false).unwrap();
        assert!(listeners.v6.is_err());
        let mut filter = RedirectFilter::default();
        let message = listeners.configure_redirect(&mut filter);
        assert!(message.contains("仅 IPv4"));
        assert_eq!(message.matches("IPv6 透明端口").count(), 1);
        assert!(filter.ipv4_only);
        assert!(filter.expression(listeners.port).starts_with("ip and "));
        assert_eq!(
            listeners.v4.local_addr().unwrap(),
            SocketAddr::from((Ipv4Addr::LOCALHOST, listeners.port))
        );
        let _client = timeout(
            Duration::from_secs(2),
            TcpStream::connect(listeners.display_addr()),
        )
        .await
        .unwrap()
        .unwrap();
    }

    #[tokio::test]
    async fn ipv4_is_required_and_usable_ipv6_keeps_dual_stack() {
        let listeners = Listeners::bind(0, false).unwrap();
        assert!(Listeners::bind(listeners.port, false).is_err());
        if let Ok(v6) = &listeners.v6 {
            let mut filter = RedirectFilter::default();
            let message = listeners.configure_redirect(&mut filter);
            assert!(!filter.ipv4_only);
            assert!(message.contains("双栈"));
            assert_eq!(v6.local_addr().unwrap().port(), listeners.port);
            let _client = timeout(
                Duration::from_secs(2),
                TcpStream::connect(v6.local_addr().unwrap()),
            )
            .await
            .unwrap()
            .unwrap();
        }
    }

    #[tokio::test]
    async fn blocking_resolver_does_not_pin_the_listener_or_prevent_drain() {
        let tmp = tempfile::tempdir().unwrap();
        let proxy = CaptureManager::isolated(mercury_core::Context::new(tmp.path().to_owned()));
        let session = Session::default();
        let listeners = Listeners::bind(0, false).unwrap();
        let addr = listeners.display_addr();
        let (ready, mut entered) = tokio::sync::mpsc::unbounded_channel();
        let (release, wait) = std::sync::mpsc::channel();
        let wait = parking_lot::Mutex::new(wait);
        listeners.serve(
            &session,
            proxy,
            Arc::new(move |_, _| {
                let _ = ready.send(());
                let _ = wait.lock().recv_timeout(Duration::from_secs(2));
                None
            }),
        );
        let mut client = TcpStream::connect(&addr).await.unwrap();
        timeout(Duration::from_secs(1), entered.recv())
            .await
            .unwrap()
            .unwrap();
        session.stop();
        timeout(Duration::from_secs(1), session.drain())
            .await
            .unwrap()
            .unwrap();
        let _ = release.send(());
        let mut byte = [0];
        assert!(
            !matches!(timeout(Duration::from_secs(1),client.read(&mut byte)).await.unwrap(),Ok(n) if n>0)
        );
        assert!(std::net::TcpListener::bind(addr).is_ok());
    }
}
