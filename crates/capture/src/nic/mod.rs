pub mod layertree;
pub mod nic_store;
pub mod parser;
pub mod pcap_ffi;
pub mod pcap_io;
pub mod raw_socket;

use crate::helper::{HelperNicStream, global_helper};
use crate::process::{
    is_elevated, lookup_tcp_owner_pid, lookup_udp_owner_pid, process_name_by_pid,
};
use crate::types::{
    Device, NicConnSummary, PacketData, PacketPage, PacketStatus, PacketTree, connection_key,
};
use chrono::{DateTime, Datelike, Timelike, Utc};
use mercury_core::Context;
use nic_store::{MAX_NIC_PACKETS, NicDiskStore};
use parking_lot::{Mutex, MutexGuard, RwLock};
use pcap_ffi::PcapHandle;
use pcap_io::{PcapExportPacket, PcapStreamWriter, majority_link_type, read_pcap_packets};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const DEFAULT_NIC_PACKET_PAGE: usize = 500;
const WORKER_STOP_TIMEOUT: Duration = Duration::from_secs(5);
const STREAM_DISABLED: u8 = 0;
const STREAM_LEGACY: u8 = 1;
const STREAM_VERSIONED: u8 = 2;

#[derive(Hash, PartialEq, Eq, Clone)]
struct TcpFlowKey {
    src_ip: String,
    dst_ip: String,
    src_port: u16,
    dst_port: u16,
}

#[derive(Default)]
struct NicIndex {
    packets: Vec<PacketData>,
    persisted_packets: usize,
    packets_by_id: HashMap<String, usize>,
    conn_packet_ids: HashMap<String, Vec<String>>,
    conns: HashMap<String, NicConnSummary>,
    last_warn: String,
}

type OnPacketHook = Arc<dyn Fn(&str, &PacketData) + Send + Sync>;

pub struct NicManager {
    ctx: Context,
    disk: Arc<NicDiskStore>,
    index: RwLock<NicIndex>,
    running: AtomicBool,
    using_helper: AtomicBool,
    stop_flag: Arc<AtomicBool>,
    filter: RwLock<String>,
    dropped_at_packet_limit: AtomicU64,
    active_handle: Mutex<Option<Arc<PcapHandle>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    lifecycle: Mutex<()>,
    start_cancel: Mutex<CancellationToken>,
    index_writer: Mutex<Option<JoinHandle<()>>>,
    packet_stream: AtomicU8,
    on_packet_stored: Mutex<Option<OnPacketHook>>,
}

// Each saved packet belongs to exactly one connection. Use the session's packet
// count as the cursor, even when many packets coalesce into the same summary.
struct PendingConnections<'a> {
    manager: &'a NicManager,
    rows: HashMap<String, NicConnSummary>,
    from: usize,
    last_emit: Instant,
}

impl<'a> PendingConnections<'a> {
    fn new(manager: &'a NicManager) -> Self {
        Self {
            manager,
            rows: HashMap::new(),
            from: manager.index.read().packets.len(),
            last_emit: Instant::now(),
        }
    }

    fn push(&mut self, summary: NicConnSummary) {
        self.rows.insert(summary.key.clone(), summary);
    }

    fn flush(&mut self, now: Instant, force: bool) {
        if self.rows.is_empty()
            || (!force && now.duration_since(self.last_emit) < Duration::from_millis(80))
        {
            return;
        }
        let count = self.manager.index.read().packets.len();
        let mode = self.manager.packet_stream.load(Ordering::Relaxed);
        if force || mode != STREAM_DISABLED {
            let rows: Vec<_> = self.rows.drain().map(|(_, row)| row).collect();
            let payload = if mode == STREAM_VERSIONED {
                json!({ "from": self.from, "count": count, "rows": rows })
            } else {
                json!(rows)
            };
            self.manager.ctx.emit("nic-conn-batch", payload);
        } else {
            self.rows.clear();
        }
        self.from = count;
        self.last_emit = now;
    }
}

// start/stop serialize and reap the previous worker before reusing these flags.
// Never acquire lifecycle here: the stopping thread may be waiting for us.
struct WorkerExit<'a>(&'a NicManager);

impl Drop for WorkerExit<'_> {
    fn drop(&mut self) {
        *self.0.active_handle.lock() = None;
        if self.0.using_helper.swap(false, Ordering::AcqRel) {
            // The helper may still be blocked in a backend read after our pipe closed.
            global_helper().stop_nic_capture();
        }
        self.0.running.store(false, Ordering::Release);
    }
}

impl NicManager {
    pub fn new(ctx: Context) -> Arc<Self> {
        let disk = Arc::new(NicDiskStore::open(&ctx));
        let (restored_pkts, restored_conns) = disk.restore_index();
        let mut idx = NicIndex::default();
        for p in restored_pkts {
            let key = connection_key(&p.src_ip, &p.dst_ip, p.src_port, p.dst_port, &p.protocol);
            let pos = idx.packets.len();
            idx.packets_by_id.insert(p.id.clone(), pos);
            idx.conn_packet_ids
                .entry(key)
                .or_default()
                .push(p.id.clone());
            idx.packets.push(p);
        }
        for c in restored_conns {
            idx.conns.insert(c.key.clone(), c);
        }
        idx.persisted_packets = idx.packets.len();

        Arc::new(Self {
            ctx,
            disk,
            index: RwLock::new(idx),
            running: AtomicBool::new(false),
            using_helper: AtomicBool::new(false),
            stop_flag: Arc::new(AtomicBool::new(false)),
            filter: RwLock::new("tcp or udp".into()),
            dropped_at_packet_limit: AtomicU64::new(0),
            active_handle: Mutex::new(None),
            worker: Mutex::new(None),
            lifecycle: Mutex::new(()),
            start_cancel: Mutex::new(CancellationToken::new()),
            index_writer: Mutex::new(None),
            packet_stream: AtomicU8::new(STREAM_LEGACY),
            on_packet_stored: Mutex::new(None),
        })
    }

    pub fn set_on_packet_stored(&self, cb: impl Fn(&str, &PacketData) + Send + Sync + 'static) {
        *self.on_packet_stored.lock() = Some(Arc::new(cb));
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn get_devices(&self) -> Result<Vec<Device>, String> {
        self.get_devices_until(&CancellationToken::new())
    }

    fn get_devices_until(&self, cancel: &CancellationToken) -> Result<Vec<Device>, String> {
        if let Some(devs) = global_helper().get_nic_devices_if_connected_until(cancel.clone())
            && !devs.is_empty()
        {
            return Ok(devs);
        }
        check_start(cancel)?;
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

    pub fn set_packet_stream_enabled(&self, enabled: bool, versioned: bool) {
        let mode = match (enabled, versioned) {
            (false, _) => STREAM_DISABLED,
            (true, false) => STREAM_LEGACY,
            (true, true) => STREAM_VERSIONED,
        };
        self.packet_stream.store(mode, Ordering::Relaxed);
    }

    pub fn set_filter(&self, bpf: &str) -> Result<(), String> {
        let expr = if bpf.trim().is_empty() {
            "tcp or udp".to_owned()
        } else {
            bpf.trim().to_owned()
        };
        let active = self.active_handle.lock().clone();
        if let Some(handle) = active {
            handle.set_filter(&expr)?;
        }
        if self.using_helper.load(Ordering::Relaxed) {
            global_helper().set_nic_filter(&expr)?;
        }
        *self.filter.write() = expr;
        Ok(())
    }

    fn begin_start(&self) -> Result<(MutexGuard<'_, ()>, CancellationToken), String> {
        // Register before waiting for lifecycle. A queued start from the same
        // generation must not start a capture after stop has returned.
        let cancel = self.start_cancel.lock().child_token();
        let lifecycle = self.lifecycle.lock();
        check_start(&cancel)?;
        Ok((lifecycle, cancel))
    }

    fn cancel_start_and_lock(&self) -> MutexGuard<'_, ()> {
        let mut generation = self.start_cancel.lock();
        generation.cancel();
        // A pending helper start observes cancellation without waiting for UAC.
        let lifecycle = self.lifecycle.lock();
        *generation = CancellationToken::new();
        lifecycle
    }

    pub fn start(
        self: &Arc<Self>,
        interface_name: &str,
        bpf_filter: &str,
    ) -> Result<String, String> {
        let (_lifecycle, cancel) = self.begin_start()?;
        if self.is_running() {
            if self.stop_flag.load(Ordering::Acquire) {
                return Err("上次网卡捕获仍在停止，请稍后重试".into());
            }
            return Ok("数据包捕获已在运行".into());
        }
        self.reap_worker()?;

        check_start(&cancel)?;
        let devices = self.get_devices_until(&cancel)?;
        check_start(&cancel)?;
        let target = resolve_device(&devices, interface_name)?;
        let filter = if bpf_filter.trim().is_empty() {
            self.filter.read().clone()
        } else {
            bpf_filter.trim().to_owned()
        };

        // 1. Driverless Windows Raw Socket (`raw://`): requires admin -> delegate to Helper if GUI is unprivileged
        if let Some(ip_str) = target.strip_prefix(raw_socket::RAW_PREFIX) {
            if !is_elevated() {
                return self.start_via_helper(&target, &filter, cancel);
            }
            let raw_cap = raw_socket::RawSocketCapture::open(ip_str)?;
            self.disk.ensure_session()?;
            check_start(&cancel)?;
            self.spawn_worker("nic-rawsock-loop", filter, false, None, move |mgr, stop| {
                mgr.raw_socket_loop(raw_cap, stop);
            })?;
            return Ok(format!("免驱原生数据包捕获已启动: {ip_str}（无需 Npcap）"));
        }

        // 2. Npcap / libpcap live capture: try unprivileged direct open first; seamlessly escalate via Helper if admin-only
        let handle = match PcapHandle::open_live(&target, 65535, true, 100) {
            Ok(h) => Arc::new(h),
            Err(err) => {
                #[cfg(windows)]
                if !is_elevated() {
                    return self.start_via_helper(&target, &filter, cancel);
                }
                return Err(err);
            }
        };
        handle.set_filter(&filter)?;
        let link_type = handle.datalink();

        self.disk.ensure_session()?;
        check_start(&cancel)?;
        self.spawn_worker(
            "nic-pcap-loop",
            filter,
            false,
            Some(handle.clone()),
            move |mgr, stop| {
                mgr.capture_loop(handle, link_type, stop);
            },
        )?;

        Ok(format!("数据包捕获已启动: {target}"))
    }

    fn start_via_helper(
        self: &Arc<Self>,
        target: &str,
        filter: &str,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let is_raw = target.starts_with(raw_socket::RAW_PREFIX);
        self.disk.ensure_session()?;
        check_start(&cancel)?;
        let (msg, stream) =
            global_helper().open_nic_stream_until(target, filter, cancel.clone())?;
        if let Err(error) = check_start(&cancel) {
            drop(stream);
            global_helper().stop_nic_capture();
            return Err(error);
        }
        self.spawn_worker(
            "nic-helper-stream",
            filter.to_owned(),
            true,
            None,
            move |mgr, stop| {
                mgr.helper_stream_loop(stream, is_raw, stop);
            },
        )?;
        Ok(msg)
    }

    fn spawn_worker(
        self: &Arc<Self>,
        name: &str,
        filter: String,
        helper: bool,
        handle: Option<Arc<PcapHandle>>,
        run: impl FnOnce(&Arc<Self>, Arc<AtomicBool>) + Send + 'static,
    ) -> Result<(), String> {
        *self.filter.write() = filter;
        self.stop_flag.store(false, Ordering::Relaxed);
        self.using_helper.store(helper, Ordering::Release);
        *self.active_handle.lock() = handle;
        self.running.store(true, Ordering::Release);

        let mgr = self.clone();
        let stop = self.stop_flag.clone();
        let join = thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _exit = WorkerExit(&mgr);
                run(&mgr, stop);
                if let Err(e) = mgr.flush_index() {
                    mgr.set_warn(e);
                }
            })
            .map_err(|e| {
                drop(WorkerExit(self));
                format!("启动网卡抓包线程失败: {e}")
            })?;
        *self.worker.lock() = Some(join);
        Ok(())
    }

    fn reap_worker(&self) -> Result<(), String> {
        self.reap_worker_until(WORKER_STOP_TIMEOUT)
    }

    fn reap_worker_until(&self, timeout: Duration) -> Result<(), String> {
        let join = self.worker.lock().take();
        if let Some(worker) = &join {
            let deadline = Instant::now() + timeout;
            while !worker.is_finished() {
                if Instant::now() >= deadline || worker.thread().id() == thread::current().id() {
                    // Do not detach an in-flight read or allow another start to
                    // reuse stop_flag. A later stop/restart will reap it.
                    *self.worker.lock() = join;
                    return Err("网卡捕获线程尚未退出，请稍后重试".into());
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        let failed = join.is_some_and(|join| join.join().is_err());
        self.flush_index()?;
        if failed {
            return Err("网卡抓包线程异常退出".into());
        }
        Ok(())
    }

    pub fn stop(&self) -> Result<String, String> {
        let _lifecycle = self.cancel_start_and_lock();
        self.stop_locked()
    }

    fn stop_locked(&self) -> Result<String, String> {
        if !self.is_running() {
            self.reap_worker()?;
            return Ok("数据包捕获未运行".into());
        }
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.active_handle.lock().as_ref() {
            handle.breakloop();
        }
        if self.using_helper.swap(false, Ordering::AcqRel) {
            global_helper().stop_nic_capture();
        }
        self.reap_worker()?;
        Ok("数据包捕获已停止".into())
    }

    fn helper_stream_loop(
        self: &Arc<Self>,
        mut stream: HelperNicStream,
        apply_soft_filter: bool,
        stop: Arc<AtomicBool>,
    ) {
        let mut syn_next: HashMap<TcpFlowKey, u32> = HashMap::new();
        let mut pending_conns = PendingConnections::new(self);
        let mut last_persist = Instant::now();

        while !stop.load(Ordering::Relaxed) {
            match stream.next_frame() {
                Ok(Some(raw_pkt)) => {
                    let ts: DateTime<Utc> = raw_pkt.timestamp.into();
                    if let Some(mut parsed) = parser::parse_frame_packet(
                        &raw_pkt.data,
                        raw_pkt.link_type,
                        ts,
                        raw_pkt.orig_len,
                    ) {
                        if apply_soft_filter
                            && !matches_simple_filter(&self.filter.read(), &parsed.packet)
                        {
                            continue;
                        }
                        track_tcp_stream_start(&mut parsed, &mut syn_next);
                        if let Some(summary) = self.store_packet(parsed.packet) {
                            pending_conns.push(summary);
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    if !stop.load(Ordering::Relaxed) {
                        self.set_warn(format!("提权网卡抓包流异常: {e}"));
                    }
                    break;
                }
            }

            let now = Instant::now();
            pending_conns.flush(now, false);
            if now.duration_since(last_persist) >= Duration::from_secs(10) {
                self.schedule_persist();
                last_persist = now;
            }
        }

        pending_conns.flush(Instant::now(), true);
    }

    fn capture_loop(
        self: &Arc<Self>,
        handle: Arc<PcapHandle>,
        link_type: u16,
        stop: Arc<AtomicBool>,
    ) {
        let mut syn_next: HashMap<TcpFlowKey, u32> = HashMap::new();
        let mut pending_conns = PendingConnections::new(self);
        let mut last_persist = Instant::now();

        while !stop.load(Ordering::Relaxed) {
            match handle.next_packet() {
                Ok(Some(raw_pkt)) => {
                    let ts: DateTime<Utc> = raw_pkt.timestamp.into();
                    if let Some(mut parsed) =
                        parser::parse_frame_packet(&raw_pkt.data, link_type, ts, raw_pkt.orig_len)
                    {
                        track_tcp_stream_start(&mut parsed, &mut syn_next);
                        if let Some(summary) = self.store_packet(parsed.packet) {
                            pending_conns.push(summary);
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    if !stop.load(Ordering::Relaxed) && e != "breakloop" {
                        self.set_warn(format!("网卡抓包异常: {e}"));
                    }
                    break;
                }
            }

            let now = Instant::now();
            pending_conns.flush(now, false);
            if now.duration_since(last_persist) >= Duration::from_secs(10) {
                self.schedule_persist();
                last_persist = now;
            }
        }

        pending_conns.flush(Instant::now(), true);
    }

    fn raw_socket_loop(
        self: &Arc<Self>,
        raw_cap: raw_socket::RawSocketCapture,
        stop: Arc<AtomicBool>,
    ) {
        const DLT_RAW: u16 = 101;
        let mut buf = vec![0u8; 65536];
        let mut syn_next: HashMap<TcpFlowKey, u32> = HashMap::new();
        let mut pending_conns = PendingConnections::new(self);
        let mut last_persist = Instant::now();

        while !stop.load(Ordering::Relaxed) {
            match raw_cap.recv_packet(&mut buf, &stop) {
                Ok(Some((sys_ts, n))) => {
                    let ts: DateTime<Utc> = sys_ts.into();
                    if let Some(mut parsed) = parser::parse_frame_packet(&buf[..n], DLT_RAW, ts, n)
                    {
                        if !matches_simple_filter(&self.filter.read(), &parsed.packet) {
                            continue;
                        }
                        track_tcp_stream_start(&mut parsed, &mut syn_next);
                        if let Some(summary) = self.store_packet(parsed.packet) {
                            pending_conns.push(summary);
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    if !stop.load(Ordering::Relaxed) && e != "stopped" {
                        self.set_warn(format!("原生抓包异常: {e}"));
                    }
                    break;
                }
            }

            let now = Instant::now();
            pending_conns.flush(now, false);
            if now.duration_since(last_persist) >= Duration::from_secs(10) {
                self.schedule_persist();
                last_persist = now;
            }
        }
        pending_conns.flush(Instant::now(), true);
    }

    fn at_packet_limit(&self, count: usize) -> bool {
        if count < MAX_NIC_PACKETS {
            return false;
        }
        // Once full, no more connection updates will trigger a frontend status poll.
        if self.dropped_at_packet_limit.fetch_add(1, Ordering::Relaxed) == 0 {
            self.set_warn(format!(
                "网卡会话包数已达上限（{MAX_NIC_PACKETS} 个），后续数据包未保存"
            ));
        }
        true
    }

    pub fn store_packet(&self, mut pkt: PacketData) -> Option<NicConnSummary> {
        let count = self.index.read().packets.len();
        if self.at_packet_limit(count) {
            return None;
        }

        match self.disk.append_frame(&pkt.frame) {
            Ok(offset) => {
                pkt.file_offset = offset;
            }
            Err(e) => {
                self.set_warn(e);
                return None;
            }
        }

        let key = connection_key(
            &pkt.src_ip,
            &pkt.dst_ip,
            pkt.src_port,
            pkt.dst_port,
            &pkt.protocol,
        );
        let is_new_conn = !self.index.read().conns.contains_key(&key);
        let (owner_pid, owner_app) = if is_new_conn {
            resolve_packet_owner(&pkt)
        } else {
            (0, String::new())
        };

        let hook = self.on_packet_stored.lock().clone();
        let frame = std::mem::take(&mut pkt.frame);
        let payload = std::mem::take(&mut pkt.payload);
        let raw_hex = std::mem::take(&mut pkt.raw_hex);

        let (summary, hook_pkt) = {
            let mut idx = self.index.write();
            // The parser counter restarts with the process. Continue the restored
            // sequence so a new batch cannot replace a packet from a previous run.
            if let Some(last) = idx.packets.last()
                && pkt.capture_seq <= last.capture_seq
            {
                pkt.capture_seq = last.capture_seq.checked_add(1)?;
                pkt.id = format!("pkt-{}", pkt.capture_seq);
            }
            let hook_pkt = hook.as_ref().map(|_| {
                let mut copy = pkt.clone();
                copy.frame = frame;
                copy.payload = payload;
                copy.raw_hex = raw_hex;
                copy
            });
            let pos = idx.packets.len();
            idx.packets_by_id.insert(pkt.id.clone(), pos);
            idx.conn_packet_ids
                .entry(key.clone())
                .or_default()
                .push(pkt.id.clone());

            let last_http = pkt
                .headers
                .get("http")
                .or_else(|| pkt.headers.get("tls.sni"))
                .or_else(|| pkt.headers.get("dns"))
                .or_else(|| pkt.headers.get("quic"))
                .cloned()
                .unwrap_or_default();

            let entry = idx
                .conns
                .entry(key.clone())
                .or_insert_with(|| NicConnSummary {
                    key: key.clone(),
                    src_ip: pkt.src_ip.clone(),
                    src_port: pkt.src_port,
                    dst_ip: pkt.dst_ip.clone(),
                    dst_port: pkt.dst_port,
                    protocol: pkt.protocol.clone(),
                    kind: pkt.protocol.clone(),
                    packet_count: 0,
                    total_bytes: 0,
                    first_seen: pkt.timestamp,
                    last_seen: pkt.timestamp,
                    last_http: String::new(),
                    pid: owner_pid,
                    app_name: owner_app,
                });
            entry.packet_count += 1;
            entry.total_bytes += pkt.length as i64;
            if pkt.timestamp > entry.last_seen {
                entry.last_seen = pkt.timestamp;
            }
            if !last_http.is_empty() {
                entry.last_http = last_http;
            }
            let out = entry.clone();
            idx.packets.push(pkt);
            (out, hook_pkt)
        };

        if let (Some(cb), Some(hook_pkt)) = (hook, hook_pkt) {
            cb(&key, &hook_pkt);
        }
        Some(summary)
    }

    fn set_warn(&self, msg: String) {
        let mut idx = self.index.write();
        if idx.last_warn == msg {
            return;
        }
        idx.last_warn.clone_from(&msg);
        drop(idx);
        self.ctx.emit("nic-capture-warn", json!(msg));
    }

    fn schedule_persist(self: &Arc<Self>) {
        let mut slot = self.index_writer.lock();
        if slot.as_ref().is_some_and(|writer| !writer.is_finished()) {
            return;
        }
        if let Some(writer) = slot.take()
            && writer.join().is_err()
        {
            drop(slot);
            self.set_warn("保存网卡索引的线程异常退出，将重试".into());
            return;
        }
        let mgr = self.clone();
        match thread::Builder::new()
            .name("nic-index".into())
            .spawn(move || {
                if let Err(e) = mgr.persist_index() {
                    mgr.set_warn(e);
                }
            }) {
            Ok(writer) => *slot = Some(writer),
            Err(e) => {
                drop(slot);
                self.set_warn(format!("启动网卡索引线程失败: {e}"));
            }
        }
    }

    fn flush_index(&self) -> Result<(), String> {
        let writer = self.index_writer.lock().take();
        if writer.is_some_and(|writer| writer.join().is_err()) {
            self.set_warn("保存网卡索引的线程异常退出，将重试".into());
        }
        self.persist_index()
    }

    // Packets are append-only until clear. Only a successful transaction advances
    // the cursor, so a failed batch is automatically included in the next save.
    fn persist_index(&self) -> Result<(), String> {
        let (end, pkts, conns) = {
            let idx = self.index.read();
            let pending = &idx.packets[idx.persisted_packets..];
            if pending.is_empty() {
                return Ok(());
            }
            let keys: HashSet<_> = pending
                .iter()
                .map(|p| connection_key(&p.src_ip, &p.dst_ip, p.src_port, p.dst_port, &p.protocol))
                .collect();
            let conns: Vec<_> = keys
                .iter()
                .filter_map(|k| idx.conns.get(k).cloned())
                .collect();
            (idx.packets.len(), pending.to_vec(), conns)
        };
        self.disk.flush()?;
        self.disk.save_index(&pkts, &conns)?;
        self.index.write().persisted_packets = end;
        Ok(())
    }

    pub fn status(&self) -> PacketStatus {
        let stats = self.disk.stats();
        let idx = self.index.read();
        PacketStatus {
            running: self.is_running(),
            count: idx.packets.len(),
            // Retain the original IPC field name for existing clients.
            dropped_queue: self.dropped_at_packet_limit.load(Ordering::Relaxed),
            session_bytes: stats.bytes,
            session_frames: stats.frames,
            session_max: stats.max_bytes,
            write_stopped: stats.write_stopped,
            last_error: stats.last_error,
            warn: idx.last_warn.clone(),
        }
    }

    pub fn get_connections(&self) -> Vec<NicConnSummary> {
        let mut list: Vec<NicConnSummary> = self.index.read().conns.values().cloned().collect();
        list.sort_by(|a, b| {
            a.last_seen
                .cmp(&b.last_seen)
                .then_with(|| a.first_seen.cmp(&b.first_seen))
        });
        list
    }

    pub fn get_connection_summary(&self, conn_key: &str) -> Option<NicConnSummary> {
        self.index.read().conns.get(conn_key).cloned()
    }

    pub fn get_connection_packet_ids(&self, conn_key: &str) -> Vec<String> {
        self.index
            .read()
            .conn_packet_ids
            .get(conn_key)
            .cloned()
            .unwrap_or_default()
    }

    pub fn get_connection_packets(&self, conn_key: &str, offset: i64, limit: usize) -> PacketPage {
        let limit = if limit == 0 {
            DEFAULT_NIC_PACKET_PAGE
        } else {
            limit
        };
        let idx = self.index.read();
        let ids = idx
            .conn_packet_ids
            .get(conn_key)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let total = ids.len();
        let start = if offset < 0 {
            total.saturating_sub(limit)
        } else {
            (offset as usize).min(total)
        };
        let end = start.saturating_add(limit).min(total);
        let packets: Vec<PacketData> = ids[start..end]
            .iter()
            .filter_map(|id| idx.packets_by_id.get(id).and_then(|&i| idx.packets.get(i)))
            .map(PacketData::meta_copy)
            .collect();
        PacketPage {
            packets,
            total,
            offset: start,
            limit,
        }
    }

    pub fn lookup_packet(&self, id: &str) -> Option<PacketData> {
        let idx = self.index.read();
        idx.packets_by_id
            .get(id)
            .and_then(|&i| idx.packets.get(i))
            .cloned()
    }

    pub fn read_packet_frame(&self, pkt: &PacketData) -> Result<Vec<u8>, String> {
        if !pkt.frame.is_empty() {
            return Ok(pkt.frame.clone());
        }
        self.disk.read_frame(pkt.file_offset)
    }

    pub fn read_packet_payload(&self, pkt: &PacketData) -> Result<Vec<u8>, String> {
        if pkt.payload_size == 0 {
            return Ok(Vec::new());
        }
        let frame = self.read_packet_frame(pkt)?;
        if pkt.payload_off > frame.len() {
            return Err("bad payload offset".into());
        }
        let end = pkt
            .payload_off
            .saturating_add(pkt.payload_size)
            .min(frame.len());
        Ok(frame[pkt.payload_off..end].to_vec())
    }

    pub fn get_packet_layer_tree(&self, packet_id: &str) -> Result<PacketTree, String> {
        if packet_id.is_empty() {
            return Err("packet id required".into());
        }
        let pkt = self
            .lookup_packet(packet_id)
            .ok_or_else(|| format!("packet not found: {packet_id}"))?;
        let raw = self.read_packet_frame(&pkt)?;
        let layers = layertree::build_frame_layers(&raw, pkt.link_type);
        Ok(PacketTree {
            layers,
            raw_hex: hex::encode(&raw),
            length: pkt.length,
        })
    }

    pub fn export_connection_hex(&self, conn_key: &str) -> Result<String, String> {
        let (conn, pkts) = {
            let idx = self.index.read();
            let Some(conn) = idx.conns.get(conn_key).cloned() else {
                return Ok(String::new());
            };
            let ids = idx
                .conn_packet_ids
                .get(conn_key)
                .cloned()
                .unwrap_or_default();
            let pkts: Vec<PacketData> = ids
                .iter()
                .filter_map(|id| idx.packets_by_id.get(id).and_then(|&i| idx.packets.get(i)))
                .cloned()
                .collect();
            (conn, pkts)
        };

        let mut sorted = pkts;
        sorted.sort_by_key(|p| p.timestamp);
        let mut out = String::new();
        for p in sorted {
            if p.payload_size == 0 {
                continue;
            }
            let Ok(payload) = self.read_packet_payload(&p) else {
                continue;
            };
            if payload.is_empty() {
                continue;
            }
            let dir = if p.src_ip == conn.src_ip && p.src_port == conn.src_port {
                "Send"
            } else {
                "Recv"
            };
            if !out.is_empty() {
                out.push('\n');
            }
            let ts = p.timestamp;
            out.push_str(&format!(
                "[{dir} {}-{}-{} {:02}:{:02}:{:02}]\n{}\n",
                ts.year(),
                ts.month(),
                ts.day(),
                ts.hour(),
                ts.minute(),
                ts.second(),
                hex::encode_upper(&payload),
            ));
        }
        Ok(out)
    }

    pub fn clear_packets(&self) -> Result<String, String> {
        let _lifecycle = self.cancel_start_and_lock();
        self.clear_locked()
    }

    fn clear_locked(&self) -> Result<String, String> {
        self.stop_locked()?;
        self.disk.reset()?;
        {
            let mut idx = self.index.write();
            *idx = NicIndex::default();
        }
        self.dropped_at_packet_limit.store(0, Ordering::Relaxed);
        self.ctx.emit("nic-packets-cleared", json!(null));
        Ok("已清空网卡捕获数据".into())
    }

    pub fn export_pcap(&self, path: &Path, conn_key: Option<&str>) -> Result<usize, String> {
        let pkts: Vec<PacketData> = {
            let idx = self.index.read();
            match conn_key {
                Some(k) if !k.is_empty() => idx
                    .conn_packet_ids
                    .get(k)
                    .map(|ids| {
                        ids.iter()
                            .filter_map(|id| {
                                idx.packets_by_id.get(id).and_then(|&i| idx.packets.get(i))
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default(),
                _ => idx.packets.clone(),
            }
        };
        if pkts.is_empty() {
            return Err("没有可导出的数据包".into());
        }
        let link_types: Vec<u16> = pkts.iter().map(|p| p.link_type.unwrap_or(1)).collect();
        let mut writer = PcapStreamWriter::create(path, majority_link_type(&link_types))?;
        for p in &pkts {
            if let Ok(raw) = self.read_packet_frame(p)
                && !raw.is_empty()
            {
                writer.write_packet(PcapExportPacket {
                    link_type: p.link_type.unwrap_or(1),
                    timestamp: p.timestamp,
                    orig_len: p.length.max(raw.len()),
                    data: &raw,
                })?;
            }
        }
        writer.finish()
    }

    pub fn import_pcap(&self, path: &Path) -> Result<String, String> {
        let _lifecycle = self.lifecycle.lock();
        if self.is_running() {
            return Err("请先停止网卡抓包再导入".into());
        }
        if !path.is_file() {
            return Err(format!("文件不存在: {}", path.display()));
        }
        self.clear_locked()?;
        self.disk.ensure_session()?;

        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("capture.pcap")
            .to_owned();
        let kept = std::sync::atomic::AtomicUsize::new(0);
        let skipped = std::sync::atomic::AtomicUsize::new(0);

        self.ctx.emit(
            "nic-pcap-import-progress",
            json!({ "fileName": file_name, "frames": 0, "kept": 0, "skipped": 0, "percent": 0.0 }),
        );

        let stats = read_pcap_packets(
            path,
            |raw, ts, orig_len, lt| {
                if let Some(parsed) = parser::parse_frame_packet(raw, lt, ts, orig_len) {
                    if self.store_packet(parsed.packet).is_some() {
                        kept.fetch_add(1, Ordering::Relaxed);
                    } else {
                        skipped.fetch_add(1, Ordering::Relaxed);
                    }
                } else {
                    skipped.fetch_add(1, Ordering::Relaxed);
                }
            },
            |frames, percent| {
                self.ctx.emit(
                    "nic-pcap-import-progress",
                    json!({
                        "fileName": file_name,
                        "frames": frames,
                        "kept": kept.load(Ordering::Relaxed),
                        "skipped": skipped.load(Ordering::Relaxed),
                        "percent": percent,
                    }),
                );
            },
        )?;

        let kept = kept.load(Ordering::Relaxed);
        let skipped = skipped.load(Ordering::Relaxed);

        self.ctx.emit(
            "nic-pcap-import-progress",
            json!({
                "fileName": file_name,
                "frames": stats.total_frames,
                "kept": kept,
                "skipped": skipped,
                "percent": 100.0,
                "phase": "flush",
            }),
        );
        self.flush_index()?;

        self.ctx.emit("nic-packets-cleared", json!(null));
        let conns = self.get_connections();
        if !conns.is_empty() {
            self.ctx.emit("nic-conn-batch", json!(conns));
        }

        Ok(format!(
            "已从 {file_name} 导入 {kept} 个包（扫描 {} 帧，跳过 {skipped}）",
            stats.total_frames
        ))
    }
}

fn check_start(cancel: &CancellationToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        return Err("网卡抓包启动已取消".into());
    }
    Ok(())
}

fn track_tcp_stream_start(
    parsed: &mut parser::ParsedTransport,
    syn_next: &mut HashMap<TcpFlowKey, u32>,
) {
    if parsed.packet.protocol == "TCP" {
        let fk = TcpFlowKey {
            src_ip: parsed.packet.src_ip.clone(),
            dst_ip: parsed.packet.dst_ip.clone(),
            src_port: parsed.packet.src_port,
            dst_port: parsed.packet.dst_port,
        };
        if parsed.tcp_syn {
            if syn_next.len() > 4096 {
                syn_next.clear();
            }
            syn_next.insert(fk, parsed.packet.seq.wrapping_add(1));
        } else if parsed.packet.payload_size > 0
            && syn_next.get(&fk).copied() == Some(parsed.packet.seq)
        {
            syn_next.remove(&fk);
            parsed.packet.stream_start = true;
        }
    }
}

fn resolve_packet_owner(pkt: &PacketData) -> (u32, String) {
    let pid = match pkt.protocol.as_str() {
        "TCP" => pkt
            .src_ip
            .parse::<IpAddr>()
            .ok()
            .and_then(|ip| lookup_tcp_owner_pid(ip, pkt.src_port, pkt.dst_port))
            .or_else(|| {
                pkt.dst_ip
                    .parse::<IpAddr>()
                    .ok()
                    .and_then(|ip| lookup_tcp_owner_pid(ip, pkt.dst_port, pkt.src_port))
            }),
        "UDP" => {
            let v6 = pkt.src_ip.contains(':');
            lookup_udp_owner_pid(pkt.src_port, v6)
                .or_else(|| lookup_udp_owner_pid(pkt.dst_port, v6))
        }
        _ => None,
    };
    match pid {
        Some(p) if p != 0 => (p, process_name_by_pid(p)),
        _ => (0, String::new()),
    }
}

fn matches_simple_filter(bpf: &str, pkt: &PacketData) -> bool {
    let f = bpf.trim().to_ascii_lowercase();
    if f.is_empty() || f == "tcp or udp" || f == "ip" {
        return true;
    }
    if f == "tcp" {
        return pkt.protocol == "TCP";
    }
    if f == "udp" {
        return pkt.protocol == "UDP";
    }
    if let Some(port_str) = f
        .strip_prefix("port ")
        .or_else(|| f.strip_prefix("tcp port "))
        && let Ok(p) = port_str.trim().parse::<u16>()
    {
        return pkt.src_port == p || pkt.dst_port == p;
    }
    true
}

fn resolve_device(devices: &[Device], requested: &str) -> Result<String, String> {
    if requested.trim().is_empty() {
        return devices
            .iter()
            .find(|d| !d.addresses.is_empty() && !d.loopback)
            .or_else(|| devices.iter().find(|d| !d.addresses.is_empty()))
            .or_else(|| devices.first())
            .map(|d| d.name.clone())
            .ok_or_else(|| "未找到可用网卡（请安装 Npcap 后刷新网卡列表）".to_owned());
    }
    if let Some(d) = devices.iter().find(|d| d.name == requested) {
        return Ok(d.name.clone());
    }
    if let Some(d) = devices.iter().find(|d| d.description == requested) {
        return Ok(d.name.clone());
    }
    if let Some(d) = devices
        .iter()
        .find(|d| d.name.contains(requested) || d.description.contains(requested))
    {
        return Ok(d.name.clone());
    }
    Err(format!("找不到网卡 {requested}（请刷新列表后重选）"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(seq: u64) -> PacketData {
        // An application-independent fixture: never query the OS TCP/UDP owner tables.
        let mut packet: PacketData = serde_json::from_value(json!({
            "id": format!("pkt-{seq}"), "captureSeq": seq,
            "timestamp": "2026-01-01T00:00:00Z",
            "srcIP": "192.0.2.1", "dstIP": "192.0.2.2",
            "srcPort": 0, "dstPort": 0, "protocol": "ICMP",
            "payloadSize": 0, "length": 1500,
        }))
        .unwrap();
        packet.frame = vec![42; 1500];
        packet
    }

    #[test]
    fn batch_cursor_counts_saved_packets_across_coalescing_and_pauses() {
        let dir = tempfile::tempdir().unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |event, payload| {
            if event == "nic-conn-batch" {
                send.send(payload).unwrap();
            }
        });
        let mgr = NicManager::new(ctx);
        mgr.store_packet(packet(1)).unwrap();
        let mut pending = PendingConnections::new(&mgr);
        mgr.set_packet_stream_enabled(true, true);
        for seq in 2..=4 {
            pending.push(mgr.store_packet(packet(seq)).unwrap());
        }
        let mut now = pending.last_emit + Duration::from_millis(79);
        pending.flush(now, false);
        assert!(recv.try_recv().is_err());
        now += Duration::from_millis(1);
        pending.flush(now, false);
        let batch = recv.try_recv().unwrap();
        assert_eq!(batch["from"], 1);
        assert_eq!(batch["count"], 4);
        assert_eq!(batch["rows"].as_array().unwrap().len(), 1);
        assert_eq!(batch["rows"][0]["packetCount"], 4);

        mgr.set_packet_stream_enabled(false, false);
        pending.push(mgr.store_packet(packet(5)).unwrap());
        now += Duration::from_millis(80);
        pending.flush(now, false);
        assert!(recv.try_recv().is_err());
        mgr.set_packet_stream_enabled(true, true);
        pending.push(mgr.store_packet(packet(6)).unwrap());
        pending.flush(now, true);
        let tail = recv.try_recv().unwrap();
        assert_eq!(tail["from"], 5);
        assert_eq!(tail["count"], mgr.status().count);
        assert_eq!(tail["rows"][0]["packetCount"], 6);

        mgr.set_packet_stream_enabled(true, false);
        pending.push(mgr.store_packet(packet(7)).unwrap());
        pending.flush(now, true);
        let legacy = recv.try_recv().unwrap();
        assert!(legacy.is_array());
        assert_eq!(legacy[0]["packetCount"], 7);
        pending.flush(now, true);
        assert!(recv.try_recv().is_err());
    }

    #[test]
    fn packet_limit_warns_once_and_counts_only_rejected_packets_until_clear() {
        let dir = tempfile::tempdir().unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |event, payload| {
            if event == "nic-capture-warn" {
                send.send(payload).unwrap();
            }
        });
        let mgr = NicManager::new(ctx);
        assert!(!mgr.at_packet_limit(MAX_NIC_PACKETS - 1));
        assert!(mgr.at_packet_limit(MAX_NIC_PACKETS));
        assert!(mgr.at_packet_limit(MAX_NIC_PACKETS));
        let status = mgr.status();
        assert_eq!(status.dropped_queue, 2);
        assert!(!status.write_stopped);
        assert!(status.last_error.is_empty());
        assert!(status.warn.contains("包数已达上限"));
        assert_eq!(recv.try_recv().unwrap(), status.warn);
        assert!(recv.try_recv().is_err());
        mgr.clear_packets().unwrap();
        assert_eq!(mgr.status().dropped_queue, 0);
        assert!(mgr.status().warn.is_empty());
        assert!(mgr.at_packet_limit(MAX_NIC_PACKETS));
        assert!(recv.try_recv().is_ok());
    }

    #[test]
    fn index_owns_only_metadata_and_callback_can_reenter() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NicManager::new(Context::new(dir.path().to_owned()));
        let weak = Arc::downgrade(&mgr);
        let (tx, rx) = std::sync::mpsc::channel();
        mgr.set_on_packet_stored(move |_, pkt| {
            let mgr = weak.upgrade().unwrap();
            assert!(mgr.on_packet_stored.try_lock().is_some());
            assert!(mgr.lookup_packet(&pkt.id).is_some());
            tx.send(pkt.frame.clone()).unwrap();
        });
        let expected = packet(1);
        mgr.store_packet(expected.clone()).unwrap();
        assert_eq!(rx.try_recv().unwrap(), expected.frame);
        assert_eq!(mgr.index.read().packets[0].frame.capacity(), 0);
        let meta = mgr.lookup_packet("pkt-1").unwrap();
        assert_eq!(mgr.read_packet_frame(&meta).unwrap(), expected.frame);
    }

    #[test]
    fn stop_cancels_pending_start_before_waiting_for_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NicManager::new(Context::new(dir.path().to_owned()));
        let (ready, waiting) = std::sync::mpsc::channel();
        let starting = mgr.clone();
        let start = thread::spawn(move || {
            let (_guard, cancel) = starting.begin_start().unwrap();
            ready.send(()).unwrap();
            // Stand in for the helper waiting for user confirmation.
            let deadline = Instant::now() + Duration::from_secs(3);
            while !cancel.is_cancelled() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            check_start(&cancel)
        });
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        mgr.stop().unwrap();
        assert!(start.join().unwrap().is_err());
        assert!(mgr.worker.lock().is_none());
        assert!(!mgr.begin_start().unwrap().1.is_cancelled());
    }

    #[test]
    fn timed_out_worker_keeps_ownership_and_blocks_restart_until_reaped() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NicManager::new(Context::new(dir.path().to_owned()));
        let (release, wait) = std::sync::mpsc::channel();
        mgr.spawn_worker(
            "nic-blocked-test",
            String::new(),
            false,
            None,
            move |_, _| {
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
            },
        )
        .unwrap();
        mgr.stop_flag.store(true, Ordering::Release);
        assert!(mgr.reap_worker_until(Duration::ZERO).is_err());
        assert!(mgr.worker.lock().is_some());
        assert!(mgr.is_running());
        release.send(()).unwrap();
        mgr.stop().unwrap();
        assert!(mgr.worker.lock().is_none());
        assert!(!mgr.is_running());
    }

    #[test]
    fn worker_eof_resets_state_and_flushes_before_restart() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let mgr = NicManager::new(ctx.clone());
        mgr.spawn_worker("nic-test", String::new(), false, None, |mgr, _| {
            mgr.store_packet(packet(1)).unwrap();
            mgr.schedule_persist();
            mgr.store_packet(packet(2)).unwrap();
        })
        .unwrap();
        mgr.worker.lock().take().unwrap().join().unwrap();
        assert!(!mgr.is_running());
        assert!(mgr.index_writer.lock().is_none());
        assert_eq!(mgr.index.read().persisted_packets, 2);
        drop(mgr);
        let restored = NicManager::new(ctx);
        assert_eq!(restored.status().count, 2);
        assert_eq!(restored.get_connections()[0].packet_count, 2);
    }

    #[test]
    fn unavailable_frames_do_not_replace_a_saved_index() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let mgr = NicManager::new(ctx.clone());
        mgr.store_packet(packet(1)).unwrap();
        mgr.flush_index().unwrap();
        drop(mgr);
        let root = dir.path().join("nic-sessions-v2");
        let db = rusqlite::Connection::open(root.join("index.db")).unwrap();
        let name: String = db
            .query_row("SELECT val FROM nic_meta WHERE key='session'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let frames = root.join(name).join("frames.bin");
        let unavailable = frames.with_extension("offline");
        std::fs::rename(&frames, &unavailable).unwrap();
        let mgr = NicManager::new(ctx.clone());
        assert!(mgr.disk.ensure_session().is_err());
        drop(mgr);
        std::fs::rename(unavailable, frames).unwrap();
        let restored = NicManager::new(ctx);
        let meta = restored.lookup_packet("pkt-1").unwrap();
        assert_eq!(restored.read_packet_frame(&meta).unwrap(), packet(1).frame);
    }

    #[test]
    fn delta_index_rollback_retries_without_replacing_prior_packets() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let mgr = NicManager::new(ctx.clone());
        mgr.store_packet(packet(1)).unwrap();
        mgr.flush_index().unwrap();
        drop(mgr);
        let mgr = NicManager::new(ctx.clone());
        // Simulate a parser process restart with its sequence reset to one.
        mgr.store_packet(packet(1)).unwrap();
        assert!(mgr.lookup_packet("pkt-2").is_some());
        let db = rusqlite::Connection::open(dir.path().join("nic-sessions-v2/index.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER no_delete BEFORE DELETE ON nic_packets
             BEGIN SELECT RAISE(ABORT, 'unexpected delete'); END;
             CREATE TRIGGER fail_summary BEFORE INSERT ON nic_conns
             BEGIN SELECT RAISE(ABORT, 'summary failed'); END;",
        )
        .unwrap();
        let count = || {
            db.query_row("SELECT COUNT(*) FROM nic_packets", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert!(mgr.flush_index().unwrap_err().contains("summary failed"));
        assert_eq!(mgr.index.read().persisted_packets, 1);
        assert_eq!(count(), 1);
        db.execute_batch("DROP TRIGGER fail_summary;").unwrap();
        mgr.flush_index().unwrap();
        mgr.flush_index().unwrap();
        assert_eq!(count(), 2);
        assert_eq!(mgr.index.read().persisted_packets, 2);
        drop(mgr);
        let restored = NicManager::new(ctx);
        assert_eq!(restored.get_connections()[0].packet_count, 2);
        assert_eq!(restored.lookup_packet("pkt-2").unwrap().file_offset, 1504);
    }
}
