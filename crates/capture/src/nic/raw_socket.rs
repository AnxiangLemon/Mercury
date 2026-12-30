//! Driverless Windows Native Raw Socket (`WSAIoctl(SIO_RCVALL)`) packet capture fallback.
//! Works out-of-the-box on any Windows PC (run as Administrator) even when Npcap is NOT installed!

use crate::types::Device;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

pub const RAW_PREFIX: &str = "raw://";

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ptr;
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_IP, RCVALL_ON, SIO_RCVALL, SO_RCVBUF, SO_RCVTIMEO,
        SOCK_RAW, SOCKADDR_IN, SOCKET_ERROR, SOL_SOCKET, WSACleanup, WSADATA, WSAGetLastError,
        WSAIoctl, WSAStartup, bind, closesocket, recv, setsockopt, socket,
    };

    pub fn list_raw_devices() -> Vec<Device> {
        let mut ips = Vec::new();
        // Discover primary outbound IPv4 address without sending packets
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect("8.8.8.8:80").is_ok()
            && let Ok(local) = sock.local_addr()
            && let std::net::IpAddr::V4(v4) = local.ip()
            && !v4.is_unspecified()
        {
            ips.push(v4);
        }
        // Also enumerate host IPv4 addresses via standard DNS resolution of local hostname
        if let Ok(host_ips) = collect_local_ipv4s() {
            for ip in host_ips {
                if !ips.contains(&ip) {
                    ips.push(ip);
                }
            }
        }
        ips.into_iter()
            .map(|ip| Device {
                name: format!("{RAW_PREFIX}{ip}"),
                description: ip.to_string(),
                addresses: vec![ip.to_string()],
                loopback: ip.is_loopback(),
                r#virtual: false,
            })
            .collect()
    }

    fn collect_local_ipv4s() -> Result<Vec<Ipv4Addr>, ()> {
        use std::net::ToSocketAddrs;
        let mut out = Vec::new();
        if let Ok(name) = std::env::var("COMPUTERNAME")
            && let Ok(addrs) = (name.as_str(), 0u16).to_socket_addrs()
        {
            for a in addrs {
                if let std::net::IpAddr::V4(v4) = a.ip()
                    && !v4.is_unspecified()
                {
                    out.push(v4);
                }
            }
        }
        Ok(out)
    }

    // One WSACleanup for every successful WSAStartup, including open failures.
    struct WinsockSession(unsafe extern "system" fn() -> i32);

    impl WinsockSession {
        fn after_startup(
            status: i32,
            cleanup: unsafe extern "system" fn() -> i32,
        ) -> Result<Self, String> {
            if status != 0 {
                return Err(format!("初始化 Winsock 失败 (WSA error {status})"));
            }
            Ok(Self(cleanup))
        }
    }

    impl Drop for WinsockSession {
        fn drop(&mut self) {
            unsafe {
                (self.0)();
            }
        }
    }

    pub struct RawSocketCapture {
        sock: usize,
        // Dropped after RawSocketCapture::drop closes the socket.
        _winsock: WinsockSession,
    }

    impl RawSocketCapture {
        pub fn open(ipv4_str: &str) -> Result<Self, String> {
            let ip: Ipv4Addr = ipv4_str
                .parse()
                .map_err(|_| format!("无效的 IPv4 接口地址: {ipv4_str}"))?;
            unsafe {
                let mut wsa: WSADATA = std::mem::zeroed();
                let winsock =
                    WinsockSession::after_startup(WSAStartup(0x0202, &mut wsa), WSACleanup)?;

                let sock = socket(AF_INET as i32, SOCK_RAW, IPPROTO_IP);
                if sock == !0usize {
                    let code = WSAGetLastError();
                    if code == 10013 {
                        return Err("免驱原生抓包需要以管理员身份运行 Mercury".into());
                    }
                    return Err(format!("创建 Raw Socket 失败 (WSA error {code})"));
                }
                let capture = Self {
                    sock,
                    _winsock: winsock,
                };

                // 4 MiB kernel receive buffer to avoid packet drops under burst load
                let rcvbuf: i32 = 4 << 20;
                let _ = setsockopt(
                    sock,
                    SOL_SOCKET,
                    SO_RCVBUF,
                    (&rcvbuf as *const i32).cast(),
                    size_of::<i32>() as i32,
                );
                // 100ms recv timeout so stop flag is checked promptly
                let timeout_ms: u32 = 100;
                if setsockopt(
                    sock,
                    SOL_SOCKET,
                    SO_RCVTIMEO,
                    (&timeout_ms as *const u32).cast(),
                    size_of::<u32>() as i32,
                ) == SOCKET_ERROR
                {
                    return Err(format!(
                        "设置网卡读取超时失败 (WSA error {})",
                        WSAGetLastError()
                    ));
                }

                let oct = ip.octets();
                let addr = SOCKADDR_IN {
                    sin_family: AF_INET,
                    sin_port: 0,
                    sin_addr: IN_ADDR {
                        S_un: IN_ADDR_0 {
                            S_addr: u32::from_ne_bytes(oct),
                        },
                    },
                    sin_zero: [0; 8],
                };
                if bind(
                    sock,
                    (&addr as *const SOCKADDR_IN).cast(),
                    size_of::<SOCKADDR_IN>() as i32,
                ) == SOCKET_ERROR
                {
                    let code = WSAGetLastError();
                    return Err(format!("绑定接口 {ip} 失败 (WSA error {code})"));
                }

                let mut mode: u32 = RCVALL_ON as u32;
                let mut bytes_ret: u32 = 0;
                let rc = WSAIoctl(
                    sock,
                    SIO_RCVALL,
                    (&mut mode as *mut u32).cast(),
                    size_of::<u32>() as u32,
                    ptr::null_mut(),
                    0,
                    &mut bytes_ret,
                    ptr::null_mut(),
                    None,
                );
                if rc == SOCKET_ERROR {
                    let code = WSAGetLastError();
                    if code == 10013 {
                        return Err("启用 SIO_RCVALL 需要管理员权限（或检查系统防火墙）".into());
                    }
                    return Err(format!("启用 SIO_RCVALL 失败 (WSA error {code})"));
                }

                Ok(capture)
            }
        }

        pub fn recv_packet(
            &self,
            buf: &mut [u8],
            stop: &Arc<AtomicBool>,
        ) -> Result<Option<(SystemTime, usize)>, String> {
            if stop.load(Ordering::Relaxed) {
                return Err("stopped".into());
            }
            let n = unsafe { recv(self.sock, buf.as_mut_ptr().cast(), buf.len() as i32, 0) };
            if n > 0 {
                Ok(Some((SystemTime::now(), n as usize)))
            } else if n == 0 {
                Err("EOF".into())
            } else {
                let code = unsafe { WSAGetLastError() };
                // WSAETIMEDOUT = 10060, WSAEWOULDBLOCK = 10035
                if code == 10060 || code == 10035 {
                    Ok(None)
                } else {
                    Err(format!("Raw Socket 读取错误 (WSA {code})"))
                }
            }
        }
    }

    impl Drop for RawSocketCapture {
        fn drop(&mut self) {
            unsafe {
                closesocket(self.sock);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::AtomicUsize;

        #[test]
        fn winsock_lifetime_balances_success_only() {
            static CLEANUPS: AtomicUsize = AtomicUsize::new(0);
            unsafe extern "system" fn mock_cleanup() -> i32 {
                CLEANUPS.fetch_add(1, Ordering::Relaxed);
                0
            }
            assert!(WinsockSession::after_startup(10093, mock_cleanup).is_err());
            assert_eq!(CLEANUPS.load(Ordering::Relaxed), 0);
            let guard = WinsockSession::after_startup(0, mock_cleanup).unwrap();
            assert_eq!(CLEANUPS.load(Ordering::Relaxed), 0);
            drop(guard);
            assert_eq!(CLEANUPS.load(Ordering::Relaxed), 1);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn list_raw_devices() -> Vec<Device> {
        let _ = UdpSocket::bind;
        let _ = Ipv4Addr::LOCALHOST;
        Vec::new()
    }

    pub struct RawSocketCapture;

    impl RawSocketCapture {
        pub fn open(_ipv4_str: &str) -> Result<Self, String> {
            Err("当前平台请安装 libpcap".into())
        }

        pub fn recv_packet(
            &self,
            _buf: &mut [u8],
            _stop: &Arc<AtomicBool>,
        ) -> Result<Option<(SystemTime, usize)>, String> {
            let _ = Ordering::Relaxed;
            Err("unsupported".into())
        }
    }
}

pub use imp::{RawSocketCapture, list_raw_devices};
