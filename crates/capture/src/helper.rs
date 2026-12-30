//! On-demand Privileged Capture Helper (`--capture-helper`).
//!
//! Keeps the main Mercury Rust GUI running at standard user integrity (so Windows Explorer
//! drag-and-drop, WebView2 isolation, and user data paths work naturally), while spawning
//! an elevated headless instance of the same binary via UAC (`ShellExecuteExW("runas")`)
//! **only when** the user activates WinDivert transparent capture or admin-gated NIC capture.
//!
//! Session controls:
//! 1. Kernel PID verification (`GetNamedPipeClientProcessId == parent_pid`) + `PIPE_REJECT_REMOTE_CLIENTS`
//! 2. Per-session random authentication token handshake
//! 3. Parent process `SYNCHRONIZE` watchdog and bounded teardown on control disconnect

use crate::proxy::TransparentTarget;
use crate::redir::filter::RedirectFilter;
use crate::types::Device;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::sync::OnceLock;
use std::time::SystemTime;

#[cfg(any(windows, test))]
mod wire;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NatTargetWire {
    pub orig_ip: IpAddr,
    pub orig_port: u16,
    pub pid: u32,
    pub app_name: String,
}

impl From<TransparentTarget> for NatTargetWire {
    fn from(t: TransparentTarget) -> Self {
        Self {
            orig_ip: t.orig_ip,
            orig_port: t.orig_port,
            pid: t.pid,
            app_name: t.app_name,
        }
    }
}

impl From<NatTargetWire> for TransparentTarget {
    fn from(w: NatTargetWire) -> Self {
        Self {
            orig_ip: w.orig_ip,
            orig_port: w.orig_port,
            pid: w.pid,
            app_name: w.app_name,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase")]
enum HelperReq {
    Ping,
    StartWinDivert {
        shim_port: u16,
        filter: RedirectFilter,
    },
    StopWinDivert,
    LookupNat {
        local: SocketAddr,
        remote: SocketAddr,
    },
    GetNicDevices,
    SetNicFilter {
        bpf: String,
    },
    StopNicCapture,
    StreamNicCapture {
        iface: String,
        bpf: String,
    },
    Shutdown,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum HelperResp {
    Ok {
        #[serde(default)]
        message: String,
    },
    Err {
        error: String,
    },
    Nat {
        target: Option<NatTargetWire>,
    },
    Devices {
        devices: Vec<Device>,
    },
}

pub struct NicFramePacket {
    pub timestamp: SystemTime,
    pub orig_len: usize,
    pub link_type: u16,
    pub data: Vec<u8>,
}

/// Check CLI args at process startup; if `--capture-helper` is present, run the headless
/// privileged helper daemon and return `true` so `main()` exits cleanly without starting Tauri.
pub fn maybe_run_from_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--capture-helper") {
        return false;
    }
    #[cfg(windows)]
    {
        imp::run_daemon_from_args(&args);
    }
    true
}

pub fn global_helper() -> &'static HelperClient {
    static INSTANCE: OnceLock<HelperClient> = OnceLock::new();
    INSTANCE.get_or_init(HelperClient::new)
}

#[cfg(windows)]
mod imp {
    use super::wire::{
        AUTH_LIMIT, REQUEST_LIMIT, RESPONSE_LIMIT, read_control_line, write_binary_frame,
    };
    use super::*;
    use crate::nic::{pcap_ffi, raw_socket};
    use crate::redir::{
        lookup_original_target, start_windivert, stop_windivert_checked, windivert_available,
    };
    use parking_lot::Mutex;
    use std::ffi::{OsStr, c_void};
    use std::fs::File;
    use std::io::{BufReader, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
    const ERROR_PIPE_CONNECTED: i32 = 535;
    const ERROR_CANCELLED: i32 = 1223;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;
    const WAIT_FAILED: u32 = u32::MAX;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    const SW_HIDE: i32 = 0;
    const SDDL_REVISION_1: u32 = 1;
    const PING_ACTIVE: &str = "pong:running";

    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        security_descriptor: *mut c_void,
        inherit_handle: i32,
    }

    #[repr(C)]
    struct ShellExecuteInfoW {
        cb_size: u32,
        f_mask: u32,
        hwnd: *mut c_void,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: *mut c_void,
        lp_id_list: *mut c_void,
        lp_class: *const u16,
        hkey_class: *mut c_void,
        dw_hot_key: u32,
        h_icon_or_monitor: *mut c_void,
        h_process: *mut c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer_size: u32,
            in_buffer_size: u32,
            default_time_out: u32,
            security_attributes: *const SecurityAttributes,
        ) -> *mut c_void;
        fn ConnectNamedPipe(named_pipe: *mut c_void, overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(named_pipe: *mut c_void) -> i32;
        fn GetNamedPipeClientProcessId(pipe: *mut c_void, client_process_id: *mut u32) -> i32;
        fn GetNamedPipeServerProcessId(pipe: *mut c_void, server_process_id: *mut u32) -> i32;
        fn GetProcessId(process: *mut c_void) -> u32;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CloseHandle(object: *mut c_void) -> i32;
        fn LocalFree(mem: *mut c_void) -> *mut c_void;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_sd: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteExW(exec_info: *mut ShellExecuteInfoW) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    // ── Daemon (Elevated Side) ──────────────────────────────────────────────

    struct DaemonNicState {
        stop: Arc<AtomicBool>,
        pcap_handle: Option<Arc<pcap_ffi::PcapHandle>>,
        stopped: std::sync::mpsc::Receiver<()>,
    }

    static DAEMON_NIC: Mutex<Option<DaemonNicState>> = Mutex::new(None);

    impl DaemonNicState {
        fn stop(self) -> std::sync::mpsc::Receiver<()> {
            self.stop.store(true, Ordering::Release);
            if let Some(h) = self.pcap_handle {
                h.breakloop();
            }
            self.stopped
        }
    }

    fn stop_daemon_nic() -> Result<(), String> {
        let old = DAEMON_NIC.lock().take();
        if let Some(st) = old {
            st.stop()
                .recv_timeout(Duration::from_secs(2))
                .map_err(|e| format!("等待助手网卡会话退出失败: {e}"))?;
        }
        Ok(())
    }

    // A stop can arrive while the device is still being opened. Register before
    // opening, and never allow delayed completion/drop to modify a newer session.
    struct NicLease<'a> {
        slot: &'a Mutex<Option<DaemonNicState>>,
        stop: Arc<AtomicBool>,
        done: std::sync::mpsc::SyncSender<()>,
    }

    impl<'a> NicLease<'a> {
        fn claim(slot: &'a Mutex<Option<DaemonNicState>>) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let (done, stopped) = std::sync::mpsc::sync_channel(1);
            let old = slot.lock().replace(DaemonNicState {
                stop: stop.clone(),
                pcap_handle: None,
                stopped,
            });
            if let Some(st) = old {
                drop(st.stop());
            }
            Self { slot, stop, done }
        }

        fn attach(&self, handle: Arc<pcap_ffi::PcapHandle>) -> bool {
            let mut state = self.slot.lock();
            if let Some(st) = state.as_mut()
                && Arc::ptr_eq(&st.stop, &self.stop)
            {
                st.pcap_handle = Some(handle);
                return true;
            }
            false
        }
    }

    impl Drop for NicLease<'_> {
        fn drop(&mut self) {
            let old = self
                .slot
                .lock()
                .take_if(|st| Arc::ptr_eq(&st.stop, &self.stop));
            drop(old);
            // The lease is declared before the capture resources in
            // stream_nic_on_pipe and therefore drops after those resources.
            let _ = self.done.try_send(());
        }
    }

    #[derive(Default)]
    struct DaemonSession {
        connected: AtomicBool,
        shutdown: AtomicBool,
        control_deadline: Mutex<Option<Instant>>,
    }

    struct ControlLease(Arc<DaemonSession>);

    impl Drop for ControlLease {
        fn drop(&mut self) {
            self.0.shutdown.store(true, Ordering::Release);
        }
    }

    fn process_exited(wait: u32) -> std::io::Result<bool> {
        match wait {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            WAIT_FAILED => Err(std::io::Error::last_os_error()),
            _ => Err(std::io::Error::other(format!("未知进程等待结果 {wait}"))),
        }
    }

    fn watchdog(parent: OwnedHandle, session: Arc<DaemonSession>) -> ! {
        let deadline = Instant::now() + Duration::from_secs(20);
        let failed = loop {
            // The thread owns this handle until the wait has completed.
            match process_exited(unsafe { WaitForSingleObject(parent.as_raw_handle(), 200) }) {
                Ok(true) => break false,
                Err(e) => {
                    eprintln!("父进程监控失败: {e}");
                    break true;
                }
                Ok(false) if session.shutdown.load(Ordering::Acquire) => break false,
                Ok(false)
                    if session
                        .control_deadline
                        .lock()
                        .is_some_and(|d| Instant::now() >= d) =>
                {
                    eprintln!("提权助手控制操作超时，停止服务");
                    break true;
                }
                Ok(false)
                    if !session.connected.load(Ordering::Acquire) && Instant::now() >= deadline =>
                {
                    eprintln!("提权助手未建立控制会话，停止服务");
                    break true;
                }
                Ok(false) => {}
            }
        };
        drop(parent);
        session.shutdown.store(true, Ordering::Release);
        // An unresponsive driver must not keep the helper alive indefinitely.
        let (done, completed) = std::sync::mpsc::sync_channel(1);
        let cleanup = std::thread::Builder::new()
            .name("helper-cleanup".into())
            .spawn(move || {
                let nic = stop_daemon_nic();
                let redirect = stop_windivert_checked();
                let _ = done.send(nic.and(redirect));
            });
        if cleanup.is_err() || !matches!(completed.recv_timeout(Duration::from_secs(5)), Ok(Ok(())))
        {
            eprintln!("助手清理未正常完成，终止助手进程");
            std::process::exit(1);
        }
        std::process::exit(i32::from(failed));
    }

    pub fn run_daemon_from_args(args: &[String]) {
        let mut pipe_name = String::new();
        let mut token = String::new();
        let mut parent_pid: u32 = 0;

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--pipe" if i + 1 < args.len() => {
                    pipe_name = args[i + 1].clone();
                    i += 1;
                }
                "--token" if i + 1 < args.len() => {
                    token = args[i + 1].clone();
                    i += 1;
                }
                "--parent-pid" if i + 1 < args.len() => {
                    parent_pid = args[i + 1].parse().unwrap_or(0);
                    i += 1;
                }
                _ => {}
            }
            i += 1;
        }

        if pipe_name.is_empty() || token.is_empty() || parent_pid == 0 {
            return;
        }

        // Watchdog: monitor parent GUI process handle; immediately tear down WinDivert if GUI exits
        let parent_handle = unsafe { OpenProcess(SYNCHRONIZE, 0, parent_pid) };
        if parent_handle.is_null() {
            return;
        }
        // SAFETY: OpenProcess returned an owned, non-null process handle.
        let parent = unsafe { OwnedHandle::from_raw_handle(parent_handle) };
        let session = Arc::new(DaemonSession::default());
        let watched = session.clone();
        let monitor = match std::thread::Builder::new()
            .name("helper-watchdog".into())
            .spawn(move || watchdog(parent, watched))
        {
            Ok(thread) => thread,
            Err(e) => {
                eprintln!("启动父进程监控失败: {e}");
                return;
            }
        };

        // Build SDDL security descriptor allowing Medium-Integrity local parent connection
        // while retaining kernel PID and session-token checks on each connection.
        let sddl = to_wide("D:(A;;GA;;;WD)S:(ML;;NW;;;ME)");
        let mut sd_ptr: *mut c_void = ptr::null_mut();
        let sd_ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd_ptr,
                ptr::null_mut(),
            )
        };

        if sd_ok == 0 || sd_ptr.is_null() {
            eprintln!(
                "初始化管道安全描述符失败: {}",
                std::io::Error::last_os_error()
            );
            session.shutdown.store(true, Ordering::Release);
            let _ = monitor.join();
            return;
        }
        let pipe_wide = to_wide(&pipe_name);
        let mut first = true;

        while !session.shutdown.load(Ordering::Acquire) {
            let sa = SecurityAttributes {
                length: size_of::<SecurityAttributes>() as u32,
                security_descriptor: sd_ptr,
                inherit_handle: 0,
            };

            let h_pipe = unsafe {
                CreateNamedPipeW(
                    pipe_wide.as_ptr(),
                    PIPE_ACCESS_DUPLEX
                        | if first {
                            FILE_FLAG_FIRST_PIPE_INSTANCE
                        } else {
                            0
                        },
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    256 * 1024,
                    64 * 1024,
                    0,
                    &sa,
                )
            };
            if h_pipe.is_null() || h_pipe == INVALID_HANDLE_VALUE {
                eprintln!("创建控制管道失败: {}", std::io::Error::last_os_error());
                break;
            }
            first = false;

            let connected = unsafe { ConnectNamedPipe(h_pipe, ptr::null_mut()) };
            if connected == 0
                && std::io::Error::last_os_error().raw_os_error() != Some(ERROR_PIPE_CONNECTED)
            {
                unsafe {
                    CloseHandle(h_pipe);
                }
                continue;
            }

            // Kernel-verified caller PID check: reject any process other than our exact parent GUI!
            let mut client_pid: u32 = 0;
            let pid_ok = unsafe { GetNamedPipeClientProcessId(h_pipe, &mut client_pid) };
            if pid_ok == 0 || client_pid != parent_pid {
                unsafe {
                    DisconnectNamedPipe(h_pipe);
                    CloseHandle(h_pipe);
                }
                continue;
            }

            let file = unsafe { File::from_raw_handle(h_pipe as _) };
            let expected_tok = token.clone();
            let sd_flag = session.clone();
            if let Err(e) = std::thread::Builder::new()
                .name("helper-conn".into())
                .spawn(move || {
                    handle_pipe_connection(file, &expected_tok, parent_pid, sd_flag);
                })
            {
                eprintln!("启动管道连接线程失败: {e}");
                break;
            }
        }

        unsafe {
            LocalFree(sd_ptr);
        }
        session.shutdown.store(true, Ordering::Release);
        let _ = monitor.join();
    }

    fn handle_pipe_connection(
        file: File,
        expected_token: &str,
        parent_pid: u32,
        session: Arc<DaemonSession>,
    ) {
        let Ok(mut writer) = file.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(file);

        // Step 1: Verify session token handshake
        let Ok(auth_line) = read_control_line(&mut reader, AUTH_LIMIT) else {
            return;
        };
        if auth_line.trim() != expected_token {
            return;
        }
        if writeln!(writer, "OK").is_err() || writer.flush().is_err() {
            return;
        }

        // Step 2: Process RPC requests or upgrade to binary NIC frame stream
        let mut control = None;
        while let Ok(line) = read_control_line(&mut reader, REQUEST_LIMIT) {
            if session.shutdown.load(Ordering::Acquire) {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let req: HelperReq = match serde_json::from_str(trimmed) {
                Ok(r) => r,
                Err(e) => {
                    let _ = send_json_resp(
                        &mut writer,
                        &HelperResp::Err {
                            error: e.to_string(),
                        },
                    );
                    continue;
                }
            };

            // A separate NIC pipe owns its stream only. Losing the unique control
            // pipe instead ends the session even if the GUI process is still alive.
            if control.is_none() && !matches!(req, HelperReq::StreamNicCapture { .. }) {
                if session.connected.swap(true, Ordering::AcqRel) {
                    break;
                }
                control = Some(ControlLease(session.clone()));
            }
            if control.is_some() {
                *session.control_deadline.lock() = Some(Instant::now() + Duration::from_secs(12));
            }
            match req {
                HelperReq::Ping => {
                    if send_json_resp(
                        &mut writer,
                        &HelperResp::Ok {
                            message: if windivert_available() {
                                PING_ACTIVE
                            } else {
                                "pong"
                            }
                            .into(),
                        },
                    )
                    .is_err()
                    {
                        break;
                    }
                }
                HelperReq::StartWinDivert {
                    shim_port,
                    mut filter,
                } => {
                    if !filter.excluded_pids.contains(&parent_pid) {
                        filter.excluded_pids.push(parent_pid);
                    }
                    let self_pid = std::process::id();
                    if !filter.excluded_pids.contains(&self_pid) {
                        filter.excluded_pids.push(self_pid);
                    }
                    let resp = match start_windivert(shim_port, filter) {
                        Ok(()) => HelperResp::Ok {
                            message: "started".into(),
                        },
                        Err(error) => HelperResp::Err { error },
                    };
                    if send_json_resp(&mut writer, &resp).is_err() {
                        break;
                    }
                }
                HelperReq::StopWinDivert => {
                    if send_json_resp(&mut writer, &stopped_response(stop_windivert_checked()))
                        .is_err()
                    {
                        break;
                    }
                }
                HelperReq::LookupNat { local, remote } => {
                    let target = lookup_original_target(local, remote).map(NatTargetWire::from);
                    if send_json_resp(&mut writer, &HelperResp::Nat { target }).is_err() {
                        break;
                    }
                }
                HelperReq::GetNicDevices => {
                    let resp = match list_elevated_devices() {
                        Ok(devices) => HelperResp::Devices { devices },
                        Err(error) => HelperResp::Err { error },
                    };
                    if send_json_resp(&mut writer, &resp).is_err() {
                        break;
                    }
                }
                HelperReq::SetNicFilter { bpf } => {
                    // The pcap lock may wait on a reader. The session lock must
                    // stay available for stop_daemon_nic and its breakloop call.
                    let handle = DAEMON_NIC.lock().as_ref().map(|st| st.pcap_handle.clone());
                    let result = match handle {
                        Some(Some(h)) => h.set_filter(&bpf),
                        Some(None) => Ok(()), // Raw filtering is performed by the GUI.
                        None => Err("网卡会话已停止".into()),
                    };
                    let resp = match result {
                        Ok(()) => HelperResp::Ok {
                            message: String::new(),
                        },
                        Err(error) => HelperResp::Err { error },
                    };
                    if send_json_resp(&mut writer, &resp).is_err() {
                        break;
                    }
                }
                HelperReq::StopNicCapture => {
                    if send_json_resp(&mut writer, &stopped_response(stop_daemon_nic())).is_err() {
                        break;
                    }
                }
                HelperReq::StreamNicCapture { iface, bpf } => {
                    if control.is_none() && session.connected.load(Ordering::Acquire) {
                        stream_nic_on_pipe(&mut writer, &iface, &bpf, &session);
                    }
                    break;
                }
                HelperReq::Shutdown => {
                    let _ = send_json_resp(
                        &mut writer,
                        &HelperResp::Ok {
                            message: "bye".into(),
                        },
                    );
                    break;
                }
            }
            if control.is_some() {
                *session.control_deadline.lock() = None;
            }
        }
    }

    fn list_elevated_devices() -> Result<Vec<Device>, String> {
        match pcap_ffi::list_devices() {
            Ok(devs) if !devs.is_empty() => Ok(devs),
            Ok(_) => Ok(raw_socket::list_raw_devices()),
            Err(pcap_err) => {
                let fallback = raw_socket::list_raw_devices();
                if !fallback.is_empty() {
                    Ok(fallback)
                } else {
                    Err(pcap_err)
                }
            }
        }
    }

    fn stopped_response(result: Result<(), String>) -> HelperResp {
        match result {
            Ok(()) => HelperResp::Ok {
                message: "stopped".into(),
            },
            Err(error) => HelperResp::Err { error },
        }
    }

    fn stream_nic_on_pipe(writer: &mut File, iface: &str, bpf: &str, session: &DaemonSession) {
        let lease = NicLease::claim(&DAEMON_NIC);
        let stop = &lease.stop;
        if session.shutdown.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
            return;
        }

        if let Some(ip_str) = iface.strip_prefix(raw_socket::RAW_PREFIX) {
            let raw_cap = match raw_socket::RawSocketCapture::open(ip_str) {
                Ok(c) => c,
                Err(error) => {
                    let _ = send_json_resp(writer, &HelperResp::Err { error });
                    return;
                }
            };
            if stop.load(Ordering::Acquire) {
                return;
            }
            if send_json_resp(
                writer,
                &HelperResp::Ok {
                    message: format!("免驱原生数据包捕获已启动: {ip_str}（提权守护模式）"),
                },
            )
            .is_err()
            {
                return;
            }
            const DLT_RAW: u16 = 101;
            let mut buf = vec![0u8; 65536];
            while !stop.load(Ordering::Relaxed) {
                match raw_cap.recv_packet(&mut buf, stop) {
                    Ok(Some((ts, n))) => {
                        if write_binary_frame(writer, ts, n, DLT_RAW, &buf[..n]).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(_) if stop.load(Ordering::Acquire) => break,
                    Err(_) => return,
                }
            }
            let _ = write_eof_frame(writer);
            return;
        }

        let handle = match pcap_ffi::PcapHandle::open_live(iface, 65535, true, 80) {
            Ok(h) => Arc::new(h),
            Err(error) => {
                let _ = send_json_resp(writer, &HelperResp::Err { error });
                return;
            }
        };
        if let Err(error) = handle.set_filter(bpf) {
            let _ = send_json_resp(writer, &HelperResp::Err { error });
            return;
        }
        let link_type = handle.datalink();
        if !lease.attach(handle.clone()) {
            return;
        }
        if send_json_resp(
            writer,
            &HelperResp::Ok {
                message: format!("数据包捕获已启动: {iface}（提权守护模式）"),
            },
        )
        .is_err()
        {
            return;
        }

        while !stop.load(Ordering::Relaxed) {
            match handle.next_packet() {
                Ok(Some(pkt)) => {
                    if write_binary_frame(writer, pkt.timestamp, pkt.orig_len, link_type, &pkt.data)
                        .is_err()
                    {
                        return;
                    }
                }
                Ok(None) => {}
                Err(_) if stop.load(Ordering::Acquire) => break,
                Err(_) => return,
            }
        }
        let _ = write_eof_frame(writer);
    }

    fn write_eof_frame(writer: &mut File) -> std::io::Result<()> {
        writer.write_all(&0u32.to_le_bytes())?;
        writer.flush()
    }

    fn send_json_resp(writer: &mut File, resp: &HelperResp) -> std::io::Result<()> {
        let line = wire::json_line(resp, RESPONSE_LIMIT)
            .unwrap_or_else(|_| b"{\"kind\":\"err\",\"error\":\"response too large\"}\n".to_vec());
        writer.write_all(&line)?;
        writer.flush()
    }

    mod client;
    pub use client::{HelperClient, HelperNicStream};

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn stop_ack_follows_lease_release_and_preserves_errors() {
            let slot = Mutex::new(None);
            let lease = NicLease::claim(&slot);
            let state = slot.lock().take().unwrap();
            let stopped = state.stop();
            assert!(lease.stop.load(Ordering::Acquire));
            assert_eq!(
                stopped.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            );
            drop(lease);
            assert_eq!(stopped.try_recv(), Ok(()));
            assert!(
                matches!(stopped_response(Err("mock timeout".into())), HelperResp::Err { error } if error == "mock timeout")
            );
        }

        #[test]
        fn old_lease_cannot_unregister_a_new_stream() {
            let slot = Mutex::new(None);
            let old = NicLease::claim(&slot);
            let new = NicLease::claim(&slot);
            assert!(old.stop.load(Ordering::Acquire));
            drop(old);
            assert!(!new.stop.load(Ordering::Acquire));
            assert!(Arc::ptr_eq(&slot.lock().as_ref().unwrap().stop, &new.stop));
            drop(new);
            assert!(slot.lock().is_none());
        }

        #[test]
        fn losing_control_signals_shutdown_without_a_parent_exit() {
            let session = Arc::new(DaemonSession::default());
            let lease = ControlLease(session.clone());
            assert!(!session.shutdown.load(Ordering::Acquire));
            drop(lease);
            assert!(session.shutdown.load(Ordering::Acquire));
        }

        #[test]
        fn failed_wait_is_not_reported_as_clean_shutdown() {
            assert!(!process_exited(WAIT_TIMEOUT).unwrap());
            assert!(process_exited(WAIT_OBJECT_0).unwrap());
            assert!(process_exited(WAIT_FAILED).is_err());
            assert!(process_exited(42).is_err());
            assert_eq!(
                size_of::<SecurityAttributes>(),
                if cfg!(target_pointer_width = "64") {
                    24
                } else {
                    12
                }
            );
            #[cfg(target_pointer_width = "64")]
            {
                assert_eq!(size_of::<ShellExecuteInfoW>(), 112);
                assert_eq!(std::mem::offset_of!(ShellExecuteInfoW, h_process), 104);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct HelperClient;

    impl Default for HelperClient {
        fn default() -> Self {
            Self::new()
        }
    }

    impl HelperClient {
        pub fn new() -> Self {
            Self
        }
        pub fn is_connected(&self) -> bool {
            false
        }
        pub(crate) fn windivert_running(&self) -> bool {
            false
        }
        pub(crate) fn start_windivert_until(
            &self,
            shim_port: u16,
            filter: RedirectFilter,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> Result<(), String> {
            self.start_windivert(shim_port, filter)
        }
        pub fn start_windivert(
            &self,
            _shim_port: u16,
            _filter: RedirectFilter,
        ) -> Result<(), String> {
            Err("当前平台不支持 Windows WinDivert 提权助手".into())
        }
        pub fn stop_windivert(&self) {}
        pub(crate) fn stop_windivert_checked(&self) -> Result<(), String> {
            Ok(())
        }
        pub fn lookup_nat(
            &self,
            _local: SocketAddr,
            _remote: SocketAddr,
        ) -> Option<TransparentTarget> {
            None
        }
        pub fn get_nic_devices_if_connected(&self) -> Option<Vec<Device>> {
            let _ = HelperReq::Ping;
            let _ = HelperResp::Ok {
                message: String::new(),
            };
            None
        }
        pub(crate) fn get_nic_devices_if_connected_until(
            &self,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> Option<Vec<Device>> {
            self.get_nic_devices_if_connected()
        }
        pub fn set_nic_filter(&self, _bpf: &str) -> Result<(), String> {
            Ok(())
        }
        pub fn stop_nic_capture(&self) {}
        pub fn open_nic_stream(
            &self,
            _iface: &str,
            _bpf: &str,
        ) -> Result<(String, HelperNicStream), String> {
            Err("请使用 sudo 或授予 libpcap 权限（setcap cap_net_raw,cap_net_admin=eip）".into())
        }
        pub(crate) fn open_nic_stream_until(
            &self,
            iface: &str,
            bpf: &str,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> Result<(String, HelperNicStream), String> {
            self.open_nic_stream(iface, bpf)
        }
        pub fn shutdown(&self) {}
    }

    pub struct HelperNicStream;

    impl HelperNicStream {
        pub fn next_frame(&mut self) -> Result<Option<NicFramePacket>, String> {
            Ok(None)
        }
    }
}

pub use imp::{HelperClient, HelperNicStream};
