use crate::process::{lookup_tcp_owner_pid, lookup_udp_owner_pid, process_name_by_pid};
use crate::proxy::TransparentTarget;
use crate::redir::filter::RedirectFilter;
use libloading::{Library, Symbol};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::ffi::{CString, c_char, c_int, c_uint, c_void};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const WINDIVERT_NETWORK_LAYER: c_int = 0;
// WinDivert 2.2, include/windivert.h. Values 2 and 0x2 denote FLOW and DROP.
const WINDIVERT_SOCKET_LAYER: c_int = 3;
const WINDIVERT_FLAG_SNIFF: u64 = 1;
const WINDIVERT_FLAG_RECV_ONLY: u64 = 4;
const WINDIVERT_SHUTDOWN_BOTH: c_int = 3;
const REDIRECT_TTL: Duration = Duration::from_secs(300);
const SOCKET_PID_TTL: Duration = Duration::from_secs(120);
const CLOSE_GRACE: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const FIRST_PORT: u16 = 49152;
const LAST_PORT: u16 = 65000;
const MAX_MAPPINGS: usize = 65_536;
const MAX_PID_ENTRIES: usize = 16_384;

#[repr(C)]
#[derive(Clone, Copy)]
struct WinDivertAddress {
    timestamp: i64,
    flags: u32,
    reserved: u32,
    data: [u8; 64],
}

const _: () = {
    assert!(size_of::<WinDivertAddress>() == 80);
    assert!(std::mem::align_of::<WinDivertAddress>() == 8);
    assert!(std::mem::offset_of!(WinDivertAddress, flags) == 8);
    assert!(std::mem::offset_of!(WinDivertAddress, reserved) == 12);
    assert!(std::mem::offset_of!(WinDivertAddress, data) == 16);
};

impl Default for WinDivertAddress {
    fn default() -> Self {
        Self {
            timestamp: 0,
            flags: 0,
            reserved: 0,
            data: [0u8; 64],
        }
    }
}

impl WinDivertAddress {
    fn is_outbound(&self) -> bool {
        (self.flags & (1u32 << 17)) != 0
    }
    fn set_outbound(&mut self, outbound: bool) {
        if outbound {
            self.flags |= 1u32 << 17;
        } else {
            self.flags &= !(1u32 << 17);
        }
    }
    fn set_loopback(&mut self, loopback: bool) {
        if loopback {
            self.flags |= 1u32 << 18;
        } else {
            self.flags &= !(1u32 << 18);
        }
    }
    // WINDIVERT_DATA_NETWORK: IfIdx (0..4), SubIfIdx (4..8)
    fn if_idx(&self) -> u32 {
        u32::from_ne_bytes([self.data[0], self.data[1], self.data[2], self.data[3]])
    }
    fn set_if_idx(&mut self, idx: u32) {
        self.data[0..4].copy_from_slice(&idx.to_ne_bytes());
    }
    fn sub_if_idx(&self) -> u32 {
        u32::from_ne_bytes([self.data[4], self.data[5], self.data[6], self.data[7]])
    }
    fn set_sub_if_idx(&mut self, idx: u32) {
        self.data[4..8].copy_from_slice(&idx.to_ne_bytes());
    }
    // WINDIVERT_DATA_SOCKET: Endpoint(0..8), ParentEndpoint(8..16), ProcessId(16..20),
    // LocalAddr(20..36), RemoteAddr(36..52), LocalPort(52..54), RemotePort(54..56), Protocol(56)
    fn socket_pid(&self) -> u32 {
        u32::from_ne_bytes([self.data[16], self.data[17], self.data[18], self.data[19]])
    }
    fn socket_local_port(&self) -> u16 {
        u16::from_ne_bytes([self.data[52], self.data[53]])
    }
    fn socket_protocol(&self) -> u8 {
        self.data[56]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FlowTuple {
    local_ip: IpAddr,
    remote_ip: IpAddr,
    local_port: u16,
    remote_port: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ProxyEndpoint {
    local_ip: IpAddr,
    remote_ip: IpAddr,
    client_port: u16,
}

struct RedirectEntry {
    flow: FlowTuple,
    reflected_port: u16,
    if_idx: u32,
    sub_if_idx: u32,
    pid: u32,
    app_name: String,
    lifetime: Mutex<FlowLifetime>,
}

struct FlowLifetime {
    expires: Instant,
    client_fin: bool,
    server_fin: bool,
}

impl FlowLifetime {
    fn new(now: Instant) -> Self {
        Self {
            expires: now + REDIRECT_TTL,
            client_fin: false,
            server_fin: false,
        }
    }

    fn observe(&mut self, now: Instant, from_server: bool, flags: u8) -> bool {
        if now >= self.expires {
            return false;
        }
        if self.client_fin && self.server_fin {
            // Late ACKs must not renew a connection in its closing grace period.
            return true;
        }
        if flags & 0x04 != 0 {
            self.client_fin = true;
            self.server_fin = true;
        } else if flags & 0x01 != 0 {
            self.client_fin |= !from_server;
            self.server_fin |= from_server;
        }
        self.expires = now
            + if self.client_fin && self.server_fin {
                CLOSE_GRACE
            } else {
                REDIRECT_TTL
            };
        true
    }
}

type ReverseIndex = Arc<RwLock<HashMap<ProxyEndpoint, Arc<RedirectEntry>>>>;

struct RedirectTable {
    by_flow: HashMap<FlowTuple, Arc<RedirectEntry>>,
    reverse: ReverseIndex,
    next_port: u16,
}

impl Drop for RedirectTable {
    fn drop(&mut self) {
        // The control slot can outlive a failed worker. Release its session's
        // reverse entries and backing allocation together with the forward map.
        *self.reverse.write() = HashMap::new();
    }
}

impl RedirectTable {
    fn new(reverse: ReverseIndex) -> Self {
        Self {
            by_flow: HashMap::new(),
            reverse,
            next_port: FIRST_PORT,
        }
    }

    fn remove(&mut self, flow: &FlowTuple) {
        if let Some(entry) = self.by_flow.remove(flow) {
            let key = ProxyEndpoint {
                local_ip: flow.local_ip,
                remote_ip: flow.local_ip,
                client_port: entry.reflected_port,
            };
            let mut rev = self.reverse.write();
            if rev
                .get(&key)
                .is_some_and(|current| Arc::ptr_eq(current, &entry))
            {
                rev.remove(&key);
            }
        }
    }

    fn expire(&mut self, now: Instant) {
        let expired: Vec<_> = self
            .by_flow
            .iter()
            .filter_map(|(flow, entry)| (now >= entry.lifetime.lock().expires).then_some(*flow))
            .collect();
        for flow in expired {
            self.remove(&flow);
        }
    }

    fn insert(&mut self, mut entry: RedirectEntry) -> Option<u16> {
        if self.by_flow.len() >= MAX_MAPPINGS || self.by_flow.contains_key(&entry.flow) {
            return None;
        }
        let ip = entry.flow.local_ip;
        let mut rev = self.reverse.write();
        for _ in FIRST_PORT..=LAST_PORT {
            let port = self.next_port;
            self.next_port = if port == LAST_PORT {
                FIRST_PORT
            } else {
                port + 1
            };
            let key = ProxyEndpoint {
                local_ip: ip,
                remote_ip: ip,
                client_port: port,
            };
            if let std::collections::hash_map::Entry::Vacant(slot) = rev.entry(key) {
                entry.reflected_port = port;
                let entry = Arc::new(entry);
                self.by_flow.insert(entry.flow, entry.clone());
                slot.insert(entry);
                return Some(port);
            }
        }
        None
    }
}

struct SocketPidMap {
    entries: HashMap<(u8, u16), (Option<u32>, Instant)>,
    next_gc: Instant,
}

impl SocketPidMap {
    fn new(now: Instant) -> Self {
        Self {
            entries: HashMap::new(),
            next_gc: now + Duration::from_secs(30),
        }
    }
    fn record(&mut self, key: (u8, u16), pid: u32, now: Instant) {
        if now >= self.next_gc {
            self.entries.retain(|_, (_, expires)| now < *expires);
            self.next_gc = now + Duration::from_secs(30);
        }
        if let Some((owner, expires)) = self.entries.get_mut(&key) {
            // Different owners can share the same port across addresses or IP families.
            *owner = (now >= *expires || *owner == Some(pid)).then_some(pid);
            *expires = now + SOCKET_PID_TTL;
        } else if self.entries.len() < MAX_PID_ENTRIES {
            self.entries.insert(key, (Some(pid), now + SOCKET_PID_TTL));
        }
    }
}

type FnOpen = unsafe extern "C" fn(*const c_char, c_int, i16, u64) -> *mut c_void;
type FnRecv = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    c_uint,
    *mut c_uint,
    *mut WinDivertAddress,
) -> c_int;
type FnSend = unsafe extern "C" fn(
    *mut c_void,
    *const c_void,
    c_uint,
    *mut c_uint,
    *const WinDivertAddress,
) -> c_int;
type FnShutdown = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FnClose = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnCalcChecksums =
    unsafe extern "C" fn(*mut c_void, c_uint, *mut WinDivertAddress, u64) -> c_int;

struct WinDivertFns {
    _lib: Library,
    open: FnOpen,
    recv: FnRecv,
    send: FnSend,
    shutdown: FnShutdown,
    close: FnClose,
    calc_checksums: FnCalcChecksums,
}

#[derive(Clone, Copy)]
struct RawHandle(*mut c_void);
// SAFETY: WinDivert supports concurrent I/O and shutdown. Every user holds
// the same session alive; only its final Drop can close either handle.
unsafe impl Send for RawHandle {}
unsafe impl Sync for RawHandle {}

trait HandleOps {
    fn shutdown(&self, handle: RawHandle) -> Result<(), String>;
    fn close(&self, handle: RawHandle) -> Result<(), String>;
}

impl HandleOps for WinDivertFns {
    fn shutdown(&self, handle: RawHandle) -> Result<(), String> {
        if unsafe { (self.shutdown)(handle.0, WINDIVERT_SHUTDOWN_BOTH) } == 0 {
            return Err(format!(
                "WinDivertShutdown 失败: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn close(&self, handle: RawHandle) -> Result<(), String> {
        if unsafe { (self.close)(handle.0) } == 0 {
            return Err(format!(
                "WinDivertClose 失败: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
}

type CleanupError = Arc<Mutex<Option<String>>>;

struct DriverSession<D: HandleOps = WinDivertFns> {
    fns: D,
    net_handle: RawHandle,
    sock_handle: Option<RawHandle>,
    stop: AtomicBool,
    cleanup_error: CleanupError,
}

impl<D: HandleOps> DriverSession<D> {
    fn record(&self, result: Result<(), String>) {
        if let Err(error) = result {
            self.cleanup_error.lock().get_or_insert(error);
        }
    }

    fn shutdown(&self) {
        if !self.stop.swap(true, Ordering::AcqRel) {
            self.record(self.fns.shutdown(self.net_handle));
            if let Some(sock) = self.sock_handle {
                self.record(self.fns.shutdown(sock));
            }
        }
    }
}

impl<D: HandleOps> Drop for DriverSession<D> {
    fn drop(&mut self) {
        self.shutdown();
        self.record(self.fns.close(self.net_handle));
        if let Some(sock) = self.sock_handle {
            self.record(self.fns.close(sock));
        }
    }
}

struct WorkerGuard<D: HandleOps>(Arc<DriverSession<D>>);

impl<D: HandleOps> Drop for WorkerGuard<D> {
    fn drop(&mut self) {
        // Also wake the other worker when a backend error ends this one.
        self.0.shutdown();
    }
}

struct ActiveWinDivert<D: HandleOps = WinDivertFns> {
    session: Weak<DriverSession<D>>,
    cleanup_error: CleanupError,
    reverse: ReverseIndex,
    workers: Vec<JoinHandle<()>>,
}

impl<D: HandleOps> ActiveWinDivert<D> {
    fn running(&self) -> bool {
        self.session
            .upgrade()
            .is_some_and(|s| !s.stop.load(Ordering::Acquire))
    }

    fn stop_and_wait(&mut self, timeout: Duration) -> Result<(), String> {
        let session = self.session.upgrade();
        if let Some(session) = &session {
            session.shutdown();
        }
        let deadline = Instant::now() + timeout;
        while self.workers.iter().any(|worker| !worker.is_finished()) {
            if Instant::now() >= deadline {
                // I/O still in flight owns its Arc. Keep the slot until it exits.
                return Err("WinDivert 停止超时，等待现有 I/O 完成后释放句柄".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        for worker in self.workers.drain(..) {
            if worker.join().is_err() {
                self.cleanup_error
                    .lock()
                    .get_or_insert_with(|| "WinDivert 工作线程异常退出".into());
            }
        }
        // Close runs in the last Arc's destructor, possibly on a worker that
        // already exited. Surface its error before releasing the control slot.
        drop(session);
        self.cleanup_error.lock().take().map_or(Ok(()), Err)
    }
}

fn stop_active<D: HandleOps>(
    slot: &mut Option<ActiveWinDivert<D>>,
    timeout: Duration,
) -> Result<(), String> {
    let Some(active) = slot else {
        return Ok(());
    };
    let result = active.stop_and_wait(timeout);
    if active.workers.is_empty() {
        *slot = None;
    }
    result
}

static ACTIVE: Mutex<Option<ActiveWinDivert>> = Mutex::new(None);

fn find_windivert_dll() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("drv").join("WinDivert.dll"));
        candidates.push(dir.join("WinDivert.dll"));
        if let Some(p1) = dir.parent() {
            candidates.push(p1.join("drv").join("WinDivert.dll"));
            if let Some(p2) = p1.parent() {
                candidates.push(p2.join("drv").join("WinDivert.dll"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("drv").join("WinDivert.dll"));
        candidates.push(cwd.join("WinDivert.dll"));
    }
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }
    extract_embedded_windivert()
}

#[cfg(has_embedded_windivert)]
fn extract_embedded_windivert() -> Option<PathBuf> {
    const DLL_BYTES: &[u8] = include_bytes!("../../../../drv/WinDivert.dll");
    const SYS_BYTES: &[u8] = include_bytes!("../../../../drv/WinDivert64.sys");

    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("com.mercurytools.rust")
        .join("drv");
    std::fs::create_dir_all(&base).ok()?;
    let dll_path = base.join("WinDivert.dll");
    let sys_path = base.join("WinDivert64.sys");

    if dll_path.metadata().map(|m| m.len()).ok() != Some(DLL_BYTES.len() as u64) {
        std::fs::write(&dll_path, DLL_BYTES).ok()?;
    }
    if sys_path.metadata().map(|m| m.len()).ok() != Some(SYS_BYTES.len() as u64) {
        std::fs::write(&sys_path, SYS_BYTES).ok()?;
    }
    Some(dll_path)
}

#[cfg(not(has_embedded_windivert))]
fn extract_embedded_windivert() -> Option<PathBuf> {
    None
}

fn load_windivert() -> Result<WinDivertFns, String> {
    let dll_path = find_windivert_dll().ok_or_else(|| {
        "未找到 WinDivert 驱动，请将 WinDivert.dll 与 WinDivert64.sys 放到程序目录下的 drv 文件夹"
            .to_owned()
    })?;
    let lib = unsafe { Library::new(&dll_path) }
        .map_err(|e| format!("加载 WinDivert.dll 失败 ({}): {e}", dll_path.display()))?;
    unsafe {
        let open: Symbol<FnOpen> = lib.get(b"WinDivertOpen\0").map_err(|e| e.to_string())?;
        let recv: Symbol<FnRecv> = lib.get(b"WinDivertRecv\0").map_err(|e| e.to_string())?;
        let send: Symbol<FnSend> = lib.get(b"WinDivertSend\0").map_err(|e| e.to_string())?;
        let shutdown: Symbol<FnShutdown> =
            lib.get(b"WinDivertShutdown\0").map_err(|e| e.to_string())?;
        let close: Symbol<FnClose> = lib.get(b"WinDivertClose\0").map_err(|e| e.to_string())?;
        let calc_checksums: Symbol<FnCalcChecksums> = lib
            .get(b"WinDivertHelperCalcChecksums\0")
            .map_err(|e| e.to_string())?;
        let (open, recv, send, shutdown, close, calc_checksums) =
            (*open, *recv, *send, *shutdown, *close, *calc_checksums);
        Ok(WinDivertFns {
            _lib: lib,
            open,
            recv,
            send,
            shutdown,
            close,
            calc_checksums,
        })
    }
}

pub fn windivert_available() -> bool {
    ACTIVE.lock().as_ref().is_some_and(ActiveWinDivert::running)
}

pub fn start_windivert(shim_port: u16, mut filter: RedirectFilter) -> Result<(), String> {
    let mut guard = ACTIVE.lock();
    if guard.as_ref().is_some_and(ActiveWinDivert::running) {
        // The manager handles repeat starts. A different owner must not inherit
        // a live handle with a stale port or a wider address-family filter.
        return Err("已有 WinDivert 会话在运行，请先停止后再启动".into());
    }
    stop_active(&mut guard, STOP_TIMEOUT)?;

    let self_pid = std::process::id();
    if !filter.excluded_pids.contains(&self_pid) {
        filter.excluded_pids.push(self_pid);
    }

    let fns = load_windivert()?;
    let expr = CString::new(filter.expression(shim_port))
        .map_err(|_| "WinDivert 过滤表达式包含非法空字节".to_owned())?;
    let net_raw = unsafe { (fns.open)(expr.as_ptr(), WINDIVERT_NETWORK_LAYER, 0, 0) };
    if net_raw.is_null() || net_raw as isize == -1 {
        let err = std::io::Error::last_os_error();
        let code = err.raw_os_error().unwrap_or(0);
        if code == 5 {
            return Err("需要管理员权限才能开启透明捕获".into());
        }
        if code == 2 || code == 3 {
            return Err(
                "未找到 WinDivert64.sys 驱动，请确认 WinDivert.dll 与 WinDivert64.sys 在同一 drv 目录"
                    .into(),
            );
        }
        if code == 577 {
            return Err(
                "Windows 拒绝加载 WinDivert64.sys 驱动签名，请检查安全启动或杀毒软件拦截".into(),
            );
        }
        return Err(format!("WinDivert 打开失败: {err}"));
    }

    let mut session = DriverSession {
        fns,
        net_handle: RawHandle(net_raw),
        sock_handle: None,
        stop: AtomicBool::new(false),
        cleanup_error: CleanupError::default(),
    };
    let sock_pid_cache = Arc::new(RwLock::new(SocketPidMap::new(Instant::now())));
    let sock_raw = unsafe {
        (session.fns.open)(
            filter.socket_expression().as_ptr(),
            WINDIVERT_SOCKET_LAYER,
            0,
            WINDIVERT_FLAG_SNIFF | WINDIVERT_FLAG_RECV_ONLY,
        )
    };
    if !sock_raw.is_null() && sock_raw as isize != -1 {
        session.sock_handle = Some(RawHandle(sock_raw));
    } else {
        let err = std::io::Error::last_os_error();
        eprintln!("WinDivert SOCKET 监控不可用，进程归属已降级: {err}");
    }

    let session = Arc::new(session);
    let reverse = Arc::new(RwLock::new(HashMap::new()));
    let mut active = ActiveWinDivert {
        session: Arc::downgrade(&session),
        cleanup_error: session.cleanup_error.clone(),
        reverse: reverse.clone(),
        workers: Vec::with_capacity(2),
    };
    let started = (|| -> Result<(), String> {
        if let Some(sock) = session.sock_handle {
            let cache = sock_pid_cache.clone();
            let sock_session = session.clone();
            let worker = thread::Builder::new()
                .name("windivert-sock-pid".into())
                .spawn(move || {
                    let guard = WorkerGuard(sock_session);
                    run_socket_pid_loop(&guard.0, sock, cache);
                })
                .map_err(|e| format!("启动 WinDivert SOCKET 线程失败: {e}"))?;
            active.workers.push(worker);
        }
        let net_session = session.clone();
        let worker = thread::Builder::new()
            .name("windivert-redir".into())
            .spawn(move || {
                let guard = WorkerGuard(net_session);
                run_network_loop(&guard.0, shim_port, filter, reverse, sock_pid_cache);
            })
            .map_err(|e| format!("启动 WinDivert 线程失败: {e}"))?;
        active.workers.push(worker);
        if !active.running() {
            return Err("WinDivert 工作线程启动后意外退出".into());
        }
        Ok(())
    })();
    *guard = Some(active);
    if let Err(error) = started {
        drop(session);
        if let Err(cleanup) = stop_active(&mut guard, STOP_TIMEOUT) {
            return Err(format!("{error}，回收资源失败: {cleanup}"));
        }
        return Err(error);
    }
    Ok(())
}

pub(crate) fn stop_windivert_checked() -> Result<(), String> {
    stop_active(&mut ACTIVE.lock(), STOP_TIMEOUT)
}

pub fn stop_windivert() {
    if let Err(error) = stop_windivert_checked() {
        eprintln!("{error}");
    }
}

fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                IpAddr::V4(v4)
            } else {
                IpAddr::V6(v6)
            }
        }
        IpAddr::V4(v4) => IpAddr::V4(v4),
    }
}

pub fn lookup_original_target(local: SocketAddr, remote: SocketAddr) -> Option<TransparentTarget> {
    let guard = ACTIVE.lock();
    let active = guard.as_ref()?;
    if !active.running() {
        return None;
    }
    let key = ProxyEndpoint {
        local_ip: canonical_ip(local.ip()),
        remote_ip: canonical_ip(remote.ip()),
        client_port: remote.port(),
    };
    let rev = active.reverse.read();
    let entry = rev.get(&key)?;
    if Instant::now() >= entry.lifetime.lock().expires {
        return None;
    }
    Some(TransparentTarget {
        orig_ip: entry.flow.remote_ip,
        orig_port: entry.flow.remote_port,
        pid: entry.pid,
        app_name: entry.app_name.clone(),
    })
}

#[derive(Default)]
struct IoFailures {
    streak: u8,
    total: u64,
}

impl IoFailures {
    fn failed(&mut self, stage: &str, err: std::io::Error) -> bool {
        self.streak = self.streak.saturating_add(1);
        self.total = self.total.saturating_add(1);
        if self.total.is_power_of_two() || self.streak >= 3 {
            eprintln!("WinDivert {stage} 失败 {} 次: {err}", self.total);
        }
        self.streak >= 3
    }

    fn success(&mut self) {
        self.streak = 0;
    }
}

fn run_socket_pid_loop(
    session: &DriverSession,
    handle: RawHandle,
    cache: Arc<RwLock<SocketPidMap>>,
) {
    let mut failures = IoFailures::default();
    while !session.stop.load(Ordering::Acquire) {
        let mut addr = WinDivertAddress::default();
        let ok = unsafe {
            (session.fns.recv)(
                handle.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut addr,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if session.stop.load(Ordering::Acquire) || failures.failed("SOCKET 接收", err) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        failures.success();
        let pid = addr.socket_pid();
        let lport = addr.socket_local_port();
        let proto = addr.socket_protocol();
        if pid != 0 && lport != 0 && (proto == 6 || proto == 17) {
            cache.write().record((proto, lport), pid, Instant::now());
        }
    }
}

fn resolve_fast_pid(
    sock_cache: &RwLock<SocketPidMap>,
    proto: u8,
    local_ip: IpAddr,
    local_port: u16,
    remote_port: u16,
    is_v6: bool,
) -> Option<u32> {
    let now = Instant::now();
    if let Some(&(pid, exp)) = sock_cache.read().entries.get(&(proto, local_port))
        && now < exp
    {
        return pid;
    }
    if proto == 6 {
        lookup_tcp_owner_pid(local_ip, local_port, remote_port)
    } else {
        lookup_udp_owner_pid(local_port, is_v6)
    }
}

fn run_network_loop(
    session: &DriverSession,
    shim_port: u16,
    filter: RedirectFilter,
    reverse: ReverseIndex,
    sock_cache: Arc<RwLock<SocketPidMap>>,
) {
    let fns = &session.fns;
    let handle = session.net_handle;
    let mut nat = RedirectTable::new(reverse);
    let mut quic_cache = HashMap::new();
    let mut last_gc = Instant::now();
    let mut pkt = vec![0u8; 65536];
    let mut recv_errors = IoFailures::default();
    let mut send_errors = IoFailures::default();
    let mut checksum_errors = IoFailures::default();

    while !session.stop.load(Ordering::Acquire) {
        let mut recv_len: c_uint = 0;
        let mut addr = WinDivertAddress::default();
        let ok = unsafe {
            (fns.recv)(
                handle.0,
                pkt.as_mut_ptr().cast(),
                pkt.len() as c_uint,
                &mut recv_len,
                &mut addr,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if session.stop.load(Ordering::Acquire) || recv_errors.failed("NETWORK 接收", err) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        if session.stop.load(Ordering::Acquire) {
            break;
        }
        let len = recv_len as usize;
        if !(20..=pkt.len()).contains(&len) {
            if recv_errors.failed("接收长度", std::io::Error::other("驱动返回长度超出范围"))
            {
                break;
            }
            continue;
        }
        recv_errors.success();
        let slice = &mut pkt[..len];

        // Drop outbound QUIC (UDP/443) for captured processes so browsers fall back to TCP/HTTPS immediately
        if filter.block_quic && should_drop_quic(slice, &filter, &sock_cache, &mut quic_cache) {
            continue;
        }

        let now = Instant::now();
        if now.duration_since(last_gc) > Duration::from_secs(20) {
            nat.expire(now);
            last_gc = now;
        }

        handle_tcp_packet(
            slice,
            &mut addr,
            shim_port,
            &filter,
            &sock_cache,
            &mut nat,
            now,
        );

        if unsafe { (fns.calc_checksums)(slice.as_mut_ptr().cast(), len as c_uint, &mut addr, 0) }
            == 0
        {
            if checksum_errors.failed("校验和", std::io::Error::last_os_error()) {
                break;
            }
            continue;
        }
        checksum_errors.success();
        if session.stop.load(Ordering::Acquire) {
            break;
        }
        let mut send_len: c_uint = 0;
        let ok = unsafe {
            (fns.send)(
                handle.0,
                slice.as_ptr().cast(),
                len as c_uint,
                &mut send_len,
                &addr,
            )
        };
        if ok == 0 || send_len != recv_len {
            let err = if ok == 0 {
                std::io::Error::last_os_error()
            } else {
                std::io::Error::other("发送长度与请求不符")
            };
            if session.stop.load(Ordering::Acquire) || send_errors.failed("发送", err) {
                break;
            }
        } else {
            send_errors.success();
        }
    }
}

fn should_drop_quic(
    pkt: &[u8],
    filter: &RedirectFilter,
    sock_cache: &RwLock<SocketPidMap>,
    cache: &mut HashMap<(u16, bool), (u32, bool, Instant)>,
) -> bool {
    let (off, v6, src_ip) = match pkt[0] >> 4 {
        4 => {
            let ihl = ((pkt[0] & 0x0f) as usize) * 4;
            if pkt[9] != 17 || ihl < 20 || pkt.len() < ihl + 8 {
                return false;
            }
            let s = IpAddr::V4(Ipv4Addr::new(pkt[12], pkt[13], pkt[14], pkt[15]));
            (ihl, false, s)
        }
        6 => {
            if pkt.len() < 48 || pkt[6] != 17 {
                return false;
            }
            let mut s = [0u8; 16];
            s.copy_from_slice(&pkt[8..24]);
            (40, true, IpAddr::V6(Ipv6Addr::from(s)))
        }
        _ => return false,
    };
    let dst_port = u16::from_be_bytes([pkt[off + 2], pkt[off + 3]]);
    if dst_port != 443 {
        return false;
    }
    let src_port = u16::from_be_bytes([pkt[off], pkt[off + 1]]);
    let now = Instant::now();
    if let Some(&(cached_pid, drop_it, exp)) = cache.get(&(src_port, v6))
        && now < exp
    {
        if let Some(&(pid, until)) = sock_cache.read().entries.get(&(17, src_port))
            && now < until
            && pid != Some(cached_pid)
        {
            return false;
        }
        return drop_it;
    }
    if cache.len() > 4096 {
        cache.clear();
    }
    let Some(pid) =
        resolve_fast_pid(sock_cache, 17, src_ip, src_port, dst_port, v6).filter(|&p| p != 0)
    else {
        return false;
    };
    let drop_it = filter.wants_pid(Some(pid));
    cache.insert(
        (src_port, v6),
        (pid, drop_it, now + Duration::from_secs(10)),
    );
    drop_it
}

fn handle_tcp_packet(
    pkt: &mut [u8],
    addr: &mut WinDivertAddress,
    shim_port: u16,
    filter: &RedirectFilter,
    sock_cache: &RwLock<SocketPidMap>,
    nat: &mut RedirectTable,
    now: Instant,
) {
    let version = pkt[0] >> 4;
    let (ip_hdr_len, src_ip, dst_ip) = match version {
        4 => {
            let ihl = ((pkt[0] & 0x0f) as usize) * 4;
            if ihl < 20 || pkt.len() < ihl + 20 || pkt[9] != 6 {
                return;
            }
            let src = IpAddr::V4(Ipv4Addr::new(pkt[12], pkt[13], pkt[14], pkt[15]));
            let dst = IpAddr::V4(Ipv4Addr::new(pkt[16], pkt[17], pkt[18], pkt[19]));
            (ihl, src, dst)
        }
        6 => {
            if pkt.len() < 60 || pkt[6] != 6 {
                return;
            }
            let mut s = [0u8; 16];
            let mut d = [0u8; 16];
            s.copy_from_slice(&pkt[8..24]);
            d.copy_from_slice(&pkt[24..40]);
            (
                40,
                IpAddr::V6(Ipv6Addr::from(s)),
                IpAddr::V6(Ipv6Addr::from(d)),
            )
        }
        _ => return,
    };

    let src_port = u16::from_be_bytes([pkt[ip_hdr_len], pkt[ip_hdr_len + 1]]);
    let dst_port = u16::from_be_bytes([pkt[ip_hdr_len + 2], pkt[ip_hdr_len + 3]]);
    let tcp_flags = pkt[ip_hdr_len + 13];
    let is_syn = (tcp_flags & 0x02) != 0 && (tcp_flags & 0x10) == 0;

    // Return traffic from local transparent listener -> restore original remote tuple + original IfIdx
    if src_port == shim_port {
        let key = ProxyEndpoint {
            local_ip: src_ip,
            remote_ip: dst_ip,
            client_port: dst_port,
        };
        let entry = nat.reverse.read().get(&key).cloned();
        if let Some(entry) = entry
            && entry.lifetime.lock().observe(now, true, tcp_flags)
        {
            write_ip_ports(
                pkt,
                version,
                ip_hdr_len,
                entry.flow.remote_ip,
                entry.flow.local_ip,
                entry.flow.remote_port,
                entry.flow.local_port,
            );
            // Only use interface information retained by this connection.
            addr.set_outbound(false);
            addr.set_loopback(false);
            addr.set_if_idx(entry.if_idx);
            addr.set_sub_if_idx(entry.sub_if_idx);
        }
        return;
    }

    if !addr.is_outbound() {
        return;
    }

    let flow = FlowTuple {
        local_ip: src_ip,
        remote_ip: dst_ip,
        local_port: src_port,
        remote_port: dst_port,
    };

    if let Some(entry) = nat.by_flow.get(&flow) {
        let current = {
            let mut lifetime = entry.lifetime.lock();
            // Do not keep using an old route after an adapter change or tuple reuse.
            entry.if_idx == addr.if_idx()
                && entry.sub_if_idx == addr.sub_if_idx()
                && !(is_syn && (lifetime.client_fin || lifetime.server_fin))
                && lifetime.observe(now, false, tcp_flags)
        };
        if current {
            let refl = entry.reflected_port;
            write_ip_ports(pkt, version, ip_hdr_len, src_ip, src_ip, refl, shim_port);
            addr.set_outbound(false);
            return;
        }
        nat.remove(&flow);
    }

    if !is_syn {
        return;
    }

    let Some(pid) = resolve_fast_pid(sock_cache, 6, src_ip, src_port, dst_port, version == 6)
    else {
        return;
    };
    if pid == 0 || !filter.wants_pid(Some(pid)) {
        return;
    }

    let entry = RedirectEntry {
        flow,
        reflected_port: 0,
        if_idx: addr.if_idx(),
        sub_if_idx: addr.sub_if_idx(),
        pid,
        app_name: process_name_by_pid(pid),
        lifetime: Mutex::new(FlowLifetime::new(now)),
    };
    let Some(reflected_port) = nat.insert(entry) else {
        // Exhaustion must not overwrite an active mapping.
        return;
    };

    write_ip_ports(
        pkt,
        version,
        ip_hdr_len,
        src_ip,
        src_ip,
        reflected_port,
        shim_port,
    );
    addr.set_outbound(false);
}

fn write_ip_ports(
    pkt: &mut [u8],
    version: u8,
    ip_hdr_len: usize,
    src_ip: IpAddr,
    dst_ip: IpAddr,
    src_port: u16,
    dst_port: u16,
) {
    match (version, src_ip, dst_ip) {
        (4, IpAddr::V4(s), IpAddr::V4(d)) => {
            pkt[12..16].copy_from_slice(&s.octets());
            pkt[16..20].copy_from_slice(&d.octets());
        }
        (6, IpAddr::V6(s), IpAddr::V6(d)) => {
            pkt[8..24].copy_from_slice(&s.octets());
            pkt[24..40].copy_from_slice(&d.octets());
        }
        _ => {}
    }
    pkt[ip_hdr_len..ip_hdr_len + 2].copy_from_slice(&src_port.to_be_bytes());
    pkt[ip_hdr_len + 2..ip_hdr_len + 4].copy_from_slice(&dst_port.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn layout_and_read_only_flags_match_2_2() {
        assert_eq!(WINDIVERT_SOCKET_LAYER, 3);
        assert_eq!(WINDIVERT_FLAG_SNIFF | WINDIVERT_FLAG_RECV_ONLY, 0x5);
        let mut addr = WinDivertAddress::default();
        addr.set_outbound(true);
        addr.set_loopback(true);
        assert_eq!(addr.flags, 0x0006_0000);
        addr.set_if_idx(123);
        addr.set_sub_if_idx(456);
        assert_eq!(addr.if_idx(), 123);
        assert_eq!(addr.sub_if_idx(), 456);
        addr.data[16..20].copy_from_slice(&42_u32.to_le_bytes());
        addr.data[52..54].copy_from_slice(&285_u16.to_le_bytes());
        addr.data[56] = 6;
        assert_eq!(
            (
                addr.socket_pid(),
                addr.socket_local_port(),
                addr.socket_protocol()
            ),
            (42, 285, 6)
        );
    }

    fn make_entry(now: Instant, local_port: u16) -> RedirectEntry {
        RedirectEntry {
            flow: FlowTuple {
                local_ip: Ipv4Addr::LOCALHOST.into(),
                remote_ip: Ipv4Addr::new(192, 0, 2, 3).into(),
                local_port,
                remote_port: 80,
            },
            reflected_port: 0,
            if_idx: 1,
            sub_if_idx: 0,
            pid: 1,
            app_name: String::new(),
            lifetime: Mutex::new(FlowLifetime::new(now)),
        }
    }

    #[test]
    fn both_indexes_share_lifetime_including_half_close_and_reset() {
        let now = Instant::now();
        let mut table = RedirectTable::new(Arc::default());
        let entry = make_entry(now, 1);
        let flow = entry.flow;
        let port = table.insert(entry).unwrap();
        let key = ProxyEndpoint {
            local_ip: flow.local_ip,
            remote_ip: flow.local_ip,
            client_port: port,
        };
        let reverse = table.reverse.read()[&key].clone();
        assert!(Arc::ptr_eq(&reverse, &table.by_flow[&flow]));
        let later = now + REDIRECT_TTL - Duration::from_secs(1);
        assert!(
            table.by_flow[&flow]
                .lifetime
                .lock()
                .observe(later, false, 0x01)
        );
        table.expire(now + REDIRECT_TTL + Duration::from_secs(1));
        assert_eq!(table.reverse.read().len(), 1);
        let after = later + Duration::from_secs(20);
        assert!(reverse.lifetime.lock().observe(after, true, 0x01));
        assert!(
            reverse
                .lifetime
                .lock()
                .observe(after + Duration::from_secs(1), false, 0x10)
        );
        table.expire(after + CLOSE_GRACE);
        assert!(table.by_flow.is_empty() && table.reverse.read().is_empty());

        let new = make_entry(after, 1);
        table.insert(new).unwrap();
        assert!(
            table.by_flow[&flow]
                .lifetime
                .lock()
                .observe(after, true, 0x04)
        );
        table.expire(after + CLOSE_GRACE);
        assert!(table.by_flow.is_empty() && table.reverse.read().is_empty());
    }

    #[test]
    fn worker_exit_releases_reverse_index_even_if_control_slot_remains() {
        let reverse: ReverseIndex = Arc::default();
        let mut table = RedirectTable::new(reverse.clone());
        table.insert(make_entry(Instant::now(), 1)).unwrap();
        assert_eq!(reverse.read().len(), 1);
        drop(table);
        assert!(reverse.read().is_empty());
    }

    #[test]
    fn exhausted_pool_does_not_overwrite_active_entry() {
        let now = Instant::now();
        let mut table = RedirectTable::new(Arc::default());
        for port in FIRST_PORT..=LAST_PORT {
            assert_eq!(table.insert(make_entry(now, port)), Some(port));
        }
        let first = make_entry(now, FIRST_PORT).flow;
        let original = table.by_flow[&first].clone();
        assert_eq!(table.insert(make_entry(now, 1)), None);
        assert!(Arc::ptr_eq(&table.by_flow[&first], &original));
        assert_eq!(table.by_flow.len(), table.reverse.read().len());
        table.remove(&first);
        assert_eq!(table.insert(make_entry(now, 1)), Some(FIRST_PORT));
    }

    #[test]
    fn shared_port_stays_unknown_until_expiry_and_cache_has_a_bound() {
        let now = Instant::now();
        let mut map = SocketPidMap::new(now);
        for port in 1..=(MAX_PID_ENTRIES as u16 + 10) {
            map.record((6, port), 20, now);
        }
        assert_eq!(map.entries.len(), MAX_PID_ENTRIES);
        map.record((6, 1), 21, now);
        map.record((6, 1), 20, now);
        assert_eq!(map.entries[&(6, 1)].0, None);
        map.record((6, 1), 21, now + SOCKET_PID_TTL);
        assert_eq!(map.entries.len(), 1);
        assert_eq!(map.entries[&(6, 1)].0, Some(21));
    }

    struct MockOps(Arc<Mutex<Vec<(&'static str, usize)>>>);
    impl HandleOps for MockOps {
        fn shutdown(&self, handle: RawHandle) -> Result<(), String> {
            self.0.lock().push(("shutdown", handle.0 as usize));
            Ok(())
        }
        fn close(&self, handle: RawHandle) -> Result<(), String> {
            self.0.lock().push(("close", handle.0 as usize));
            Ok(())
        }
    }

    #[test]
    fn stop_timeout_preserves_owners_until_worker_exits() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let session = Arc::new(DriverSession {
            fns: MockOps(events.clone()),
            net_handle: RawHandle(std::ptr::without_provenance_mut(1)),
            sock_handle: Some(RawHandle(std::ptr::without_provenance_mut(2))),
            stop: AtomicBool::new(false),
            cleanup_error: CleanupError::default(),
        });
        let weak = Arc::downgrade(&session);
        let cleanup_error = session.cleanup_error.clone();
        let (wake, wait) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _guard = WorkerGuard(session);
            let _ = wait.recv_timeout(Duration::from_secs(5));
        });
        let mut slot = Some(ActiveWinDivert {
            session: weak,
            cleanup_error,
            reverse: Arc::default(),
            workers: vec![worker],
        });
        assert!(slot.as_ref().unwrap().running());
        assert!(
            stop_active(&mut slot, Duration::ZERO)
                .unwrap_err()
                .contains("超时")
        );
        assert!(!slot.as_ref().unwrap().running());
        assert_eq!(&*events.lock(), &[("shutdown", 1), ("shutdown", 2)]);
        wake.send(()).unwrap();
        stop_active(&mut slot, STOP_TIMEOUT).unwrap();
        assert!(slot.is_none());
        stop_active(&mut slot, Duration::ZERO).unwrap();
        assert_eq!(
            &*events.lock(),
            &[("shutdown", 1), ("shutdown", 2), ("close", 1), ("close", 2)]
        );
    }

    #[test]
    fn late_stop_reports_failure_from_an_already_released_session() {
        struct FailedClose;
        impl HandleOps for FailedClose {
            fn shutdown(&self, _: RawHandle) -> Result<(), String> {
                Ok(())
            }
            fn close(&self, _: RawHandle) -> Result<(), String> {
                Err("mock close failed".into())
            }
        }
        let session = Arc::new(DriverSession {
            fns: FailedClose,
            net_handle: RawHandle(std::ptr::without_provenance_mut(1)),
            sock_handle: None,
            stop: AtomicBool::new(false),
            cleanup_error: CleanupError::default(),
        });
        let mut slot = Some(ActiveWinDivert {
            session: Arc::downgrade(&session),
            cleanup_error: session.cleanup_error.clone(),
            reverse: Arc::default(),
            workers: Vec::new(),
        });
        drop(session);
        assert_eq!(
            stop_active(&mut slot, Duration::ZERO).unwrap_err(),
            "mock close failed"
        );
        assert!(slot.is_none());
    }

    #[test]
    fn unexpected_worker_exit_wakes_peer_and_partial_startup_releases_once() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let session = Arc::new(DriverSession {
            fns: MockOps(events.clone()),
            net_handle: RawHandle(std::ptr::without_provenance_mut(1)),
            sock_handle: None,
            stop: AtomicBool::new(false),
            cleanup_error: CleanupError::default(),
        });
        drop(WorkerGuard(Arc::clone(&session)));
        assert!(session.stop.load(Ordering::Acquire));
        assert_eq!(&*events.lock(), &[("shutdown", 1)]);
        drop(session);
        assert_eq!(&*events.lock(), &[("shutdown", 1), ("close", 1)]);
    }

    #[test]
    fn intermittent_errors_do_not_accumulate_into_fatal_streak() {
        let mut failures = IoFailures::default();
        for _ in 0..4 {
            assert!(!failures.failed("mock", std::io::Error::other("test")));
            failures.success();
        }
        for i in 1..=3 {
            assert_eq!(
                failures.failed("mock", std::io::Error::other("test")),
                i == 3
            );
        }
        assert_eq!(failures.total, 7);
    }
}
