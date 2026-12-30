#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

struct CachedProc {
    name: String,
    expires: Instant,
}

static PID_NAME_CACHE: LazyLock<Mutex<HashMap<u32, CachedProc>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn process_name_by_pid(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    let now = Instant::now();
    {
        let cache = PID_NAME_CACHE.lock();
        if let Some(entry) = cache.get(&pid)
            && now < entry.expires
        {
            return entry.name.clone();
        }
    }
    let name = {
        #[cfg(windows)]
        {
            windows::process_name_by_pid(pid)
        }
        #[cfg(not(windows))]
        {
            unix::process_name_by_pid(pid)
        }
    };
    let mut cache = PID_NAME_CACHE.lock();
    if cache.len() > 2048 {
        cache.clear();
    }
    cache.insert(
        pid,
        CachedProc {
            name: name.clone(),
            expires: now + Duration::from_secs(10),
        },
    );
    name
}

/// Resolve the local client process name for an incoming TCP connection to our proxy.
pub fn lookup_tcp_client_process(client_addr: SocketAddr, proxy_port: u16) -> (u32, String) {
    let pid = lookup_tcp_owner_pid(client_addr.ip(), client_addr.port(), proxy_port);
    match pid {
        Some(p) if p != 0 => (p, process_name_by_pid(p)),
        _ => (0, String::new()),
    }
}

pub fn lookup_tcp_owner_pid(local_ip: IpAddr, local_port: u16, remote_port: u16) -> Option<u32> {
    #[cfg(windows)]
    {
        windows::lookup_tcp_owner_pid(local_ip, local_port, remote_port)
    }
    #[cfg(not(windows))]
    {
        unix::lookup_tcp_owner_pid(local_ip, local_port, remote_port)
    }
}

pub fn lookup_udp_owner_pid(local_port: u16, is_v6: bool) -> Option<u32> {
    #[cfg(windows)]
    {
        windows::lookup_udp_owner_pid(local_port, is_v6)
    }
    #[cfg(not(windows))]
    {
        unix::lookup_udp_owner_pid(local_port, is_v6)
    }
}

pub fn listener_process(port: u16) -> String {
    #[cfg(windows)]
    {
        windows::listener_process(port)
    }
    #[cfg(not(windows))]
    {
        unix::listener_process(port)
    }
}

pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        windows::is_elevated()
    }
    #[cfg(not(windows))]
    {
        unix::is_elevated()
    }
}
