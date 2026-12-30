use crate::types::Device;
use libloading::{Library, Symbol};
use parking_lot::Mutex;
use std::ffi::{CStr, CString, c_char, c_int, c_uchar, c_uint, c_void};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ptr;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PCAP_ERRBUF_SIZE: usize = 256;
const PCAP_IF_LOOPBACK: u32 = 0x0000_0001;

#[repr(C)]
struct PcapIf {
    next: *mut PcapIf,
    name: *const c_char,
    description: *const c_char,
    addresses: *mut PcapAddr,
    flags: u32,
}

#[repr(C)]
struct PcapAddr {
    next: *mut PcapAddr,
    addr: *const SockAddr,
    netmask: *const SockAddr,
    broadaddr: *const SockAddr,
    dstaddr: *const SockAddr,
}

#[repr(C)]
struct SockAddr {
    sa_family: u16,
    sa_data: [u8; 14],
}

#[repr(C)]
struct SockAddrIn {
    sin_family: u16,
    sin_port: u16,
    sin_addr: [u8; 4],
    sin_zero: [u8; 8],
}

#[repr(C)]
struct SockAddrIn6 {
    sin6_family: u16,
    sin6_port: u16,
    sin6_flowinfo: u32,
    sin6_addr: [u8; 16],
    sin6_scope_id: u32,
}

#[repr(C)]
struct Timeval {
    #[cfg(windows)]
    tv_sec: i32,
    #[cfg(windows)]
    tv_usec: i32,
    #[cfg(not(windows))]
    tv_sec: isize,
    #[cfg(not(windows))]
    tv_usec: isize,
}

#[repr(C)]
struct PcapPkthdr {
    ts: Timeval,
    caplen: u32,
    len: u32,
}

impl PcapPkthdr {
    fn checked_len(&self, snaplen: i32) -> Result<usize, String> {
        // For a platform-default snapshot length, use the same upper bound
        // as the frame reader. Validate before constructing a borrowed slice.
        let limit = if snaplen > 0 {
            snaplen as u32
        } else {
            16 << 20
        };
        if self.caplen > self.len || self.caplen > limit {
            return Err("网卡返回的数据长度超过原始包或抓取长度".into());
        }
        Ok(self.caplen as usize)
    }
}

#[repr(C)]
struct BpfProgram {
    bf_len: c_uint,
    bf_insns: *mut c_void,
}

type FnFindAllDevs = unsafe extern "C" fn(*mut *mut PcapIf, *mut c_char) -> c_int;
type FnFreeAllDevs = unsafe extern "C" fn(*mut PcapIf);
type FnOpenLive =
    unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, *mut c_char) -> *mut c_void;
type FnClose = unsafe extern "C" fn(*mut c_void);
type FnBreakLoop = unsafe extern "C" fn(*mut c_void);
type FnDatalink = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnCompile =
    unsafe extern "C" fn(*mut c_void, *mut BpfProgram, *const c_char, c_int, u32) -> c_int;
type FnSetFilter = unsafe extern "C" fn(*mut c_void, *mut BpfProgram) -> c_int;
type FnFreeCode = unsafe extern "C" fn(*mut BpfProgram);
type FnNextEx =
    unsafe extern "C" fn(*mut c_void, *mut *const PcapPkthdr, *mut *const c_uchar) -> c_int;
type FnGetErr = unsafe extern "C" fn(*mut c_void) -> *const c_char;

struct PcapLib {
    _lib: Library,
    findalldevs: FnFindAllDevs,
    freealldevs: FnFreeAllDevs,
    open_live: FnOpenLive,
    ops: PcapOps,
}

struct PcapOps {
    close: FnClose,
    breakloop: FnBreakLoop,
    datalink: FnDatalink,
    compile: FnCompile,
    setfilter: FnSetFilter,
    freecode: FnFreeCode,
    next_ex: FnNextEx,
    geterr: FnGetErr,
}

static PCAP_LIB: OnceLock<Result<PcapLib, String>> = OnceLock::new();

fn load_pcap() -> Result<&'static PcapLib, String> {
    PCAP_LIB
        .get_or_init(|| {
            let candidates: &[&str] = {
                #[cfg(windows)]
                {
                    &[r"C:\Windows\System32\Npcap\wpcap.dll", "wpcap.dll"]
                }
                #[cfg(target_os = "macos")]
                {
                    &["/usr/lib/libpcap.dylib", "libpcap.dylib"]
                }
                #[cfg(all(not(windows), not(target_os = "macos")))]
                {
                    &["libpcap.so.1", "libpcap.so.0.8", "libpcap.so"]
                }
            };
            let mut last_err = String::new();
            for path in candidates {
                match unsafe { Library::new(path) } {
                    Ok(lib) => {
                        let loaded = unsafe {
                            let findalldevs: Symbol<FnFindAllDevs> =
                                lib.get(b"pcap_findalldevs\0").map_err(|e| e.to_string())?;
                            let freealldevs: Symbol<FnFreeAllDevs> =
                                lib.get(b"pcap_freealldevs\0").map_err(|e| e.to_string())?;
                            let open_live: Symbol<FnOpenLive> =
                                lib.get(b"pcap_open_live\0").map_err(|e| e.to_string())?;
                            let close: Symbol<FnClose> =
                                lib.get(b"pcap_close\0").map_err(|e| e.to_string())?;
                            let breakloop: Symbol<FnBreakLoop> =
                                lib.get(b"pcap_breakloop\0").map_err(|e| e.to_string())?;
                            let datalink: Symbol<FnDatalink> =
                                lib.get(b"pcap_datalink\0").map_err(|e| e.to_string())?;
                            let compile: Symbol<FnCompile> =
                                lib.get(b"pcap_compile\0").map_err(|e| e.to_string())?;
                            let setfilter: Symbol<FnSetFilter> =
                                lib.get(b"pcap_setfilter\0").map_err(|e| e.to_string())?;
                            let freecode: Symbol<FnFreeCode> =
                                lib.get(b"pcap_freecode\0").map_err(|e| e.to_string())?;
                            let next_ex: Symbol<FnNextEx> =
                                lib.get(b"pcap_next_ex\0").map_err(|e| e.to_string())?;
                            let geterr: Symbol<FnGetErr> =
                                lib.get(b"pcap_geterr\0").map_err(|e| e.to_string())?;
                            let (
                                findalldevs,
                                freealldevs,
                                open_live,
                                close,
                                breakloop,
                                datalink,
                                compile,
                                setfilter,
                                freecode,
                                next_ex,
                                geterr,
                            ) = (
                                *findalldevs,
                                *freealldevs,
                                *open_live,
                                *close,
                                *breakloop,
                                *datalink,
                                *compile,
                                *setfilter,
                                *freecode,
                                *next_ex,
                                *geterr,
                            );
                            PcapLib {
                                _lib: lib,
                                findalldevs,
                                freealldevs,
                                open_live,
                                ops: PcapOps {
                                    close,
                                    breakloop,
                                    datalink,
                                    compile,
                                    setfilter,
                                    freecode,
                                    next_ex,
                                    geterr,
                                },
                            }
                        };
                        return Ok(loaded);
                    }
                    Err(e) => last_err = e.to_string(),
                }
            }
            Err(format!(
                "未检测到 Npcap / libpcap（请先安装 Npcap 后重试）: {last_err}"
            ))
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub fn list_devices() -> Result<Vec<Device>, String> {
    let lib = load_pcap()?;
    let mut alldevs: *mut PcapIf = ptr::null_mut();
    let mut errbuf = [0 as c_char; PCAP_ERRBUF_SIZE];
    let rc = unsafe { (lib.findalldevs)(&mut alldevs, errbuf.as_mut_ptr()) };
    if rc != 0 {
        let msg = unsafe { CStr::from_ptr(errbuf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        return Err(format!("枚举网卡失败: {msg}"));
    }

    let mut devices = Vec::new();
    let mut cur = alldevs;
    while !cur.is_null() {
        unsafe {
            let dev = &*cur;
            let name = if dev.name.is_null() {
                String::new()
            } else {
                CStr::from_ptr(dev.name).to_string_lossy().into_owned()
            };
            let description = if dev.description.is_null() {
                name.clone()
            } else {
                CStr::from_ptr(dev.description)
                    .to_string_lossy()
                    .into_owned()
            };
            let loopback = (dev.flags & PCAP_IF_LOOPBACK) != 0
                || description.to_ascii_lowercase().contains("loopback");

            let mut addresses = Vec::new();
            let mut a = dev.addresses;
            while !a.is_null() {
                let addr_ptr = (*a).addr;
                if !addr_ptr.is_null() {
                    let family = (*addr_ptr).sa_family;
                    // AF_INET = 2 on Windows/Linux/macOS; AF_INET6 = 23 (Win) / 10 (Linux) / 30 (macOS)
                    if family == 2 {
                        let sin = &*(addr_ptr.cast::<SockAddrIn>());
                        let ip = Ipv4Addr::from(sin.sin_addr);
                        addresses.push(ip.to_string());
                    } else if matches!(family, 10 | 23 | 30) {
                        let sin6 = &*(addr_ptr.cast::<SockAddrIn6>());
                        let ip = Ipv6Addr::from(sin6.sin6_addr);
                        addresses.push(ip.to_string());
                    }
                }
                a = (*a).next;
            }

            let desc_lower = description.to_ascii_lowercase();
            let is_virtual = desc_lower.contains("tun")
                || desc_lower.contains("wintun")
                || desc_lower.contains("wireguard")
                || desc_lower.contains("clash")
                || desc_lower.contains("mihomo")
                || desc_lower.contains("vpn")
                || desc_lower.contains("tap-windows");

            devices.push(Device {
                name,
                description,
                addresses,
                loopback,
                r#virtual: is_virtual,
            });
            cur = dev.next;
        }
    }
    unsafe {
        (lib.freealldevs)(alldevs);
    }
    Ok(devices)
}

pub struct CapturedPacket {
    pub timestamp: SystemTime,
    pub orig_len: usize,
    pub data: Vec<u8>,
}

pub struct PcapHandle {
    // PCAP_LIB keeps the dynamic library loaded for the lifetime of the process.
    lib: &'static PcapOps,
    raw: *mut c_void,
    snaplen: i32,
    access: Mutex<()>,
}

// SAFETY: libpcap permits transfer between threads. All uses of the same pcap_t
// (including copying borrowed packets and errors) hold access, except for
// pcap_breakloop, which is explicitly intended to interrupt a blocking read.
// Drop has exclusive ownership, including when the handle is shared by Arc.
unsafe impl Send for PcapHandle {}
unsafe impl Sync for PcapHandle {}

impl PcapHandle {
    pub fn open_live(
        device_name: &str,
        snaplen: i32,
        promisc: bool,
        timeout_ms: i32,
    ) -> Result<Self, String> {
        let lib = load_pcap()?;
        let cname = CString::new(device_name).map_err(|_| "网卡名称无效".to_owned())?;
        let mut errbuf = [0 as c_char; PCAP_ERRBUF_SIZE];
        let raw = unsafe {
            (lib.open_live)(
                cname.as_ptr(),
                snaplen,
                c_int::from(promisc),
                timeout_ms,
                errbuf.as_mut_ptr(),
            )
        };
        if raw.is_null() {
            let msg = unsafe { CStr::from_ptr(errbuf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            let lower = msg.to_ascii_lowercase();
            if lower.contains("access") || lower.contains("denied") || lower.contains("permission")
            {
                return Err(format!(
                    "打开网卡失败（需要管理员权限，或以管理员运行 Mercury）: {msg}"
                ));
            }
            return Err(format!("打开网卡失败（请确认已安装 Npcap）: {msg}"));
        }
        Ok(Self {
            lib: &lib.ops,
            raw,
            snaplen,
            access: Mutex::new(()),
        })
    }

    pub fn datalink(&self) -> u16 {
        let _access = self.access.lock();
        unsafe { (self.lib.datalink)(self.raw).max(0) as u16 }
    }

    pub fn set_filter(&self, bpf: &str) -> Result<(), String> {
        let expr = CString::new(bpf).map_err(|_| "BPF 过滤器包含非法字符".to_owned())?;
        // Some backends do not honor the read timeout while the NIC is idle.
        let _access = self
            .access
            .try_lock_for(Duration::from_secs(2))
            .ok_or_else(|| "网卡正在读取，更新过滤器超时".to_owned())?;
        let mut prog = BpfProgram {
            bf_len: 0,
            bf_insns: ptr::null_mut(),
        };
        let rc = unsafe { (self.lib.compile)(self.raw, &mut prog, expr.as_ptr(), 1, 0xffff_ffff) };
        if rc != 0 {
            let err = self.last_error();
            return Err(format!("BPF 语法错误: {err}"));
        }
        let set_rc = unsafe { (self.lib.setfilter)(self.raw, &mut prog) };
        unsafe {
            (self.lib.freecode)(&mut prog);
        }
        if set_rc != 0 {
            let err = self.last_error();
            return Err(format!("设置 BPF 过滤器失败: {err}"));
        }
        Ok(())
    }

    /// Returns `Ok(Some(pkt))` on packet, `Ok(None)` on read timeout, `Err` on EOF/breakloop/error.
    pub fn next_packet(&self) -> Result<Option<CapturedPacket>, String> {
        let _access = self.access.lock();
        let mut hdr: *const PcapPkthdr = ptr::null();
        let mut data: *const c_uchar = ptr::null();
        let rc = unsafe { (self.lib.next_ex)(self.raw, &mut hdr, &mut data) };
        match rc {
            1 => {
                if hdr.is_null() || data.is_null() {
                    return Err("网卡返回空数据指针".into());
                }
                let h = unsafe { &*hdr };
                let caplen = h.checked_len(self.snaplen)?;
                let slice = unsafe { std::slice::from_raw_parts(data, caplen) };
                let secs = (h.ts.tv_sec as i64).max(0) as u64;
                let usecs = (h.ts.tv_usec as i64).max(0) as u64;
                let ts = UNIX_EPOCH
                    .checked_add(Duration::from_secs(secs))
                    .and_then(|ts| ts.checked_add(Duration::from_micros(usecs)))
                    .ok_or_else(|| "网卡时间戳超出范围".to_owned())?;
                Ok(Some(CapturedPacket {
                    timestamp: ts,
                    orig_len: h.len as usize,
                    data: slice.to_vec(),
                }))
            }
            0 => Ok(None), // timeout
            -2 => Err("breakloop".into()),
            _ => Err(self.last_error()),
        }
    }

    pub fn breakloop(&self) {
        // Must not wait for access: the reader can be holding it inside next_ex.
        unsafe {
            (self.lib.breakloop)(self.raw);
        }
    }

    fn last_error(&self) -> String {
        let ptr = unsafe { (self.lib.geterr)(self.raw) };
        if ptr.is_null() {
            "unknown pcap error".into()
        } else {
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

impl Drop for PcapHandle {
    fn drop(&mut self) {
        unsafe {
            (self.lib.close)(self.raw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;

    struct Mock {
        reading: mpsc::Sender<()>,
        interrupted: AtomicBool,
        overlap: AtomicBool,
        closed: AtomicUsize,
    }

    unsafe extern "C" fn read(
        raw: *mut c_void,
        _: *mut *const PcapPkthdr,
        _: *mut *const c_uchar,
    ) -> c_int {
        let mock = unsafe { &*raw.cast::<Mock>() };
        let _ = mock.reading.send(());
        let start = std::time::Instant::now();
        while !mock.interrupted.load(Ordering::Acquire) {
            if start.elapsed() > Duration::from_secs(3) {
                return 0;
            }
            thread::sleep(Duration::from_millis(1));
        }
        -2
    }

    unsafe extern "C" fn interrupt(raw: *mut c_void) {
        unsafe { &*raw.cast::<Mock>() }
            .interrupted
            .store(true, Ordering::Release);
    }
    unsafe extern "C" fn close(raw: *mut c_void) {
        unsafe { &*raw.cast::<Mock>() }
            .closed
            .fetch_add(1, Ordering::Relaxed);
    }
    unsafe extern "C" fn compile(
        raw: *mut c_void,
        _: *mut BpfProgram,
        _: *const c_char,
        _: c_int,
        _: u32,
    ) -> c_int {
        let mock = unsafe { &*raw.cast::<Mock>() };
        if !mock.interrupted.load(Ordering::Acquire) {
            mock.overlap.store(true, Ordering::Relaxed);
        }
        0
    }
    unsafe extern "C" fn datalink(_: *mut c_void) -> c_int {
        1
    }
    unsafe extern "C" fn set_filter(_: *mut c_void, _: *mut BpfProgram) -> c_int {
        0
    }
    unsafe extern "C" fn free(_: *mut BpfProgram) {}
    unsafe extern "C" fn geterr(_: *mut c_void) -> *const c_char {
        ptr::null()
    }
    static MOCK_OPS: PcapOps = PcapOps {
        close,
        breakloop: interrupt,
        datalink,
        compile,
        setfilter: set_filter,
        freecode: free,
        next_ex: read,
        geterr,
    };

    #[test]
    fn invalid_capture_length_is_rejected_before_borrowing_packet_bytes() {
        let mut hdr = PcapPkthdr {
            ts: Timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            caplen: u32::MAX,
            len: u32::MAX,
        };
        assert!(hdr.checked_len(65535).is_err());
        assert!(hdr.checked_len(0).is_err());
        hdr.caplen = 1024;
        hdr.len = 512;
        assert!(hdr.checked_len(65535).is_err());
        hdr.len = 2048;
        assert_eq!(hdr.checked_len(1024).unwrap(), 1024);
    }

    #[test]
    fn pcap_filter_waits_for_read_but_breakloop_can_interrupt() {
        let (tx, rx) = mpsc::channel();
        let mock = Mock {
            reading: tx,
            interrupted: AtomicBool::new(false),
            overlap: AtomicBool::new(false),
            closed: AtomicUsize::new(0),
        };
        thread::scope(|scope| {
            let handle = Arc::new(PcapHandle {
                lib: &MOCK_OPS,
                raw: ptr::from_ref(&mock).cast_mut().cast(),
                snaplen: 65535,
                access: Mutex::new(()),
            });
            let reader = Arc::clone(&handle);
            let join = scope.spawn(move || reader.next_packet());
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(handle.access.try_lock().is_none());
            let writer = Arc::clone(&handle);
            let (tx, rx) = mpsc::channel();
            scope.spawn(move || tx.send(writer.set_filter("tcp")).unwrap());
            assert_eq!(
                rx.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            handle.breakloop();
            assert!(matches!(join.join().unwrap(), Err(reason) if reason == "breakloop"));
            rx.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
        });
        assert!(!mock.overlap.load(Ordering::Relaxed));
        assert_eq!(mock.closed.load(Ordering::Relaxed), 1);
    }
}
