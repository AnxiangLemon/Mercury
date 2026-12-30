//! Only this thread owns the control pipe. No UI mutex spans UAC, a blocking
//! wait, or pipe I/O. The Tokio pipe uses overlapped I/O; on timeout we discard
//! the entire connection, never replay a partially written request.
use super::*;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const RPC_TIMEOUT: Duration = Duration::from_secs(8);
const STOP_TIMEOUT: Duration = Duration::from_secs(3);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const START_TIMEOUT: Duration = Duration::from_secs(90); // Includes the user-owned UAC prompt.
const QUEUE_DEPTH: usize = 32;

type Pipe = BufReader<NamedPipeClient>;
type Frame = Result<Option<NicFramePacket>, String>;

struct Endpoint {
    name: String,
    token: String,
    process: OwnedHandle,
}

struct Connection {
    endpoint: Endpoint,
    pipe: Pipe,
}

enum Answer {
    Control(HelperResp),
    Stream(String, HelperNicStream),
}

struct Job {
    request: HelperReq,
    cancel: CancellationToken,
    // Only start requests need a handoff. Either the caller cancels first,
    // or dispatch owns the request and the caller must observe its result.
    start_claim: Option<Arc<AtomicBool>>,
    deadline: Instant,
    reply: SyncSender<Result<Answer, String>>,
}

#[derive(Default)]
struct WorkerState {
    connected: AtomicBool,
    redirect: AtomicBool,
    close: CancellationToken,
    stream: Mutex<Option<CancellationToken>>,
}

impl WorkerState {
    fn cancel_stream(&self) {
        if let Some(cancel) = self.stream.lock().take() {
            cancel.cancel();
        }
    }

    fn disconnect(&self) {
        self.connected.store(false, Ordering::Release);
        self.redirect.store(false, Ordering::Release);
        self.cancel_stream();
    }
}

struct Worker {
    queue: mpsc::Sender<Job>,
    state: Arc<WorkerState>,
    finished: Receiver<()>,
}

impl Worker {
    fn start() -> Result<Self, String> {
        let (queue, mut receiver) = mpsc::channel::<Job>(QUEUE_DEPTH);
        let (done, finished) = sync_channel(1);
        let state = Arc::new(WorkerState::default());
        let shared = state.clone();
        std::thread::Builder::new()
            .name("helper-control".into())
            .spawn(move || {
                // Construct and drop the runtime here, including when setup fails.
                match tokio::runtime::Builder::new_current_thread()
                    .enable_io()
                    .enable_time()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(run_worker(receiver, &shared)),
                    Err(e) => {
                        receiver.close();
                        while let Ok(job) = receiver.try_recv() {
                            let _ = job
                                .reply
                                .send(Err(format!("初始化助手管道运行时失败: {e}")));
                        }
                    }
                }
                shared.disconnect();
                let _ = done.send(());
            })
            .map_err(|e| format!("启动助手管道线程失败: {e}"))?;
        Ok(Self {
            queue,
            state,
            finished,
        })
    }

    fn connected(&self) -> bool {
        !self.queue.is_closed()
            && !self.state.close.is_cancelled()
            && self.state.connected.load(Ordering::Acquire)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.state.close.cancel();
        self.state.cancel_stream();
    }
}

#[derive(Default)]
pub struct HelperClient {
    worker: Mutex<Option<Worker>>,
}

fn starts_session(req: &HelperReq) -> bool {
    matches!(
        req,
        HelperReq::StartWinDivert { .. } | HelperReq::StreamNicCapture { .. }
    )
}

fn stops_capture(req: &HelperReq) -> bool {
    matches!(req, HelperReq::StopWinDivert | HelperReq::StopNicCapture)
}

impl HelperClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_connected(&self) -> bool {
        self.worker.lock().as_ref().is_some_and(Worker::connected)
    }

    pub(crate) fn windivert_running(&self) -> bool {
        self.worker.lock().as_ref().is_some_and(|worker| {
            worker.connected() && worker.state.redirect.load(Ordering::Acquire)
        })
    }

    fn call(&self, request: HelperReq) -> Result<Answer, String> {
        self.call_until(request, CancellationToken::new())
    }

    fn call_until(&self, request: HelperReq, cancel: CancellationToken) -> Result<Answer, String> {
        if cancel.is_cancelled() {
            return Err("助手操作已取消".into());
        }
        let start = starts_session(&request);
        let start_claim = start.then(|| Arc::new(AtomicBool::new(false)));
        let stop = stops_capture(&request);
        let (reply, result) = sync_channel(1);
        let (deadline, state) = {
            let mut guard = self.worker.lock();
            if start && guard.as_ref().is_none_or(|worker| worker.queue.is_closed()) {
                *guard = Some(Worker::start()?);
            }
            let worker = guard.as_ref().ok_or("提权守护进程未连接")?;
            if matches!(request, HelperReq::StopNicCapture) {
                // Wake the GUI's blocking frame reader even when control is stalled.
                worker.state.cancel_stream();
            }
            if worker.state.close.is_cancelled() || (!start && !worker.connected()) {
                if stop {
                    worker.state.close.cancel();
                }
                return Err("提权守护进程未连接".into());
            }
            let budget = match &request {
                _ if start && !worker.connected() => START_TIMEOUT,
                _ if stop => STOP_TIMEOUT,
                HelperReq::LookupNat { .. } => Duration::from_secs(2),
                _ => RPC_TIMEOUT,
            };
            let deadline = Instant::now() + budget;
            if let Err(e) = worker.queue.try_send(Job {
                request,
                cancel: cancel.clone(),
                start_claim: start_claim.clone(),
                deadline,
                reply,
            }) {
                // A lost stop request must never leave an existing capture running.
                if stop {
                    worker.state.close.cancel();
                }
                return Err(format!("提交提权守护进程请求失败: {e}"));
            }
            (deadline, worker.state.clone())
        };
        // ShellExecuteExW may still be displaying a user-owned dialog. The
        // caller can leave now. Dispatch checks the token again after launch.
        loop {
            if cancel.is_cancelled()
                && start_claim
                    .as_ref()
                    .is_none_or(|claimed| !claimed.swap(true, Ordering::AcqRel))
            {
                return Err("助手操作已取消".into());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match result.recv_timeout(left.min(Duration::from_millis(50))) {
                Ok(answer) => return answer,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(e) => {
                    if stop || start {
                        state.close.cancel();
                    }
                    return Err(format!("等待提权守护进程响应失败: {e}"));
                }
            }
        }
    }

    fn rpc(&self, req: HelperReq) -> Result<HelperResp, String> {
        match self.call(req)? {
            Answer::Control(resp) => Ok(resp),
            Answer::Stream(..) => Err("助手控制响应格式异常".into()),
        }
    }

    pub fn start_windivert(&self, shim_port: u16, filter: RedirectFilter) -> Result<(), String> {
        self.start_windivert_until(shim_port, filter, CancellationToken::new())
    }

    pub(crate) fn start_windivert_until(
        &self,
        shim_port: u16,
        filter: RedirectFilter,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        match self.call_until(HelperReq::StartWinDivert { shim_port, filter }, cancel)? {
            Answer::Control(HelperResp::Ok { .. }) => Ok(()),
            Answer::Control(HelperResp::Err { error }) => Err(error),
            _ => Err("提权守护进程响应异常".into()),
        }
    }

    pub fn stop_windivert(&self) {
        let _ = self.stop_windivert_checked();
    }

    pub(crate) fn stop_windivert_checked(&self) -> Result<(), String> {
        match self.rpc(HelperReq::StopWinDivert)? {
            HelperResp::Ok { .. } => Ok(()),
            HelperResp::Err { error } => Err(error),
            _ => Err("助手未确认停止重定向".into()),
        }
    }

    pub fn lookup_nat(&self, local: SocketAddr, remote: SocketAddr) -> Option<TransparentTarget> {
        match self.rpc(HelperReq::LookupNat { local, remote }).ok()? {
            HelperResp::Nat { target } => target.map(TransparentTarget::from),
            _ => None,
        }
    }

    pub fn get_nic_devices_if_connected(&self) -> Option<Vec<Device>> {
        self.get_nic_devices_if_connected_until(CancellationToken::new())
    }

    pub(crate) fn get_nic_devices_if_connected_until(
        &self,
        cancel: CancellationToken,
    ) -> Option<Vec<Device>> {
        match self.call_until(HelperReq::GetNicDevices, cancel).ok()? {
            Answer::Control(HelperResp::Devices { devices }) => Some(devices),
            _ => None,
        }
    }

    pub fn set_nic_filter(&self, bpf: &str) -> Result<(), String> {
        match self.rpc(HelperReq::SetNicFilter {
            bpf: bpf.to_owned(),
        })? {
            HelperResp::Ok { .. } => Ok(()),
            HelperResp::Err { error } => Err(error),
            _ => Err("提权过滤器响应格式异常".into()),
        }
    }

    pub fn stop_nic_capture(&self) {
        let _ = self.rpc(HelperReq::StopNicCapture);
    }

    pub fn open_nic_stream(
        &self,
        iface: &str,
        bpf: &str,
    ) -> Result<(String, HelperNicStream), String> {
        self.open_nic_stream_until(iface, bpf, CancellationToken::new())
    }

    pub(crate) fn open_nic_stream_until(
        &self,
        iface: &str,
        bpf: &str,
        cancel: CancellationToken,
    ) -> Result<(String, HelperNicStream), String> {
        match self.call_until(
            HelperReq::StreamNicCapture {
                iface: iface.to_owned(),
                bpf: bpf.to_owned(),
            },
            cancel,
        )? {
            Answer::Stream(message, stream) => Ok((message, stream)),
            Answer::Control(HelperResp::Err { error }) => Err(error),
            _ => Err("提权抓包响应格式异常".into()),
        }
    }

    pub fn shutdown(&self) {
        let worker = self.worker.lock().take();
        if let Some(worker) = worker {
            worker.state.cancel_stream();
            worker.state.close.cancel();
            // An outstanding system UAC dialog remains under the user's control.
            // The worker checks cancellation before starting any RPC afterwards.
            let _ = worker.finished.recv_timeout(STOP_TIMEOUT);
        }
    }
}

pub struct HelperNicStream {
    frames: mpsc::Receiver<Frame>,
    cancel: CancellationToken,
}

impl HelperNicStream {
    // Called by the dedicated synchronous NIC consumer thread.
    pub fn next_frame(&mut self) -> Frame {
        if self.cancel.is_cancelled() {
            return Ok(None);
        }
        match self.frames.blocking_recv() {
            Some(frame) => frame,
            None if self.cancel.is_cancelled() => Ok(None),
            None => Err("助手数据通道意外关闭".into()),
        }
    }

    fn spawn(
        mut reader: impl AsyncRead + Unpin + Send + 'static,
        cancel: CancellationToken,
    ) -> Self {
        let (tx, frames) = mpsc::channel(8);
        let stop = cancel.clone();
        tokio::spawn(async move {
            let pump = async {
                loop {
                    let next = wire::next_frame(&mut reader)
                        .await
                        .map_err(|e| format!("读取抓包流失败: {e}"));
                    let finished = !matches!(next, Ok(Some(_)));
                    if tx.send(next).await.is_err() || finished {
                        break;
                    }
                }
            };
            tokio::select! {
                biased;
                _ = stop.cancelled() => {},
                _ = pump => {},
            }
        });
        Self { frames, cancel }
    }
}

impl Drop for HelperNicStream {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn peer_closed(conn: &mut Option<Connection>) {
    if let Some(c) = conn {
        // Replies are strictly request/response; idle data means a lost boundary.
        let _ = c.pipe.fill_buf().await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn run_worker(mut queue: mpsc::Receiver<Job>, state: &WorkerState) {
    let mut conn: Option<Connection> = None;
    let mut probe = tokio::time::interval(Duration::from_secs(2));
    probe.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let job = tokio::select! {
            biased;
            _ = state.close.cancelled() => {
                if let Some(c) = conn.as_mut() {
                    let _ = timeout(Duration::from_secs(1), exchange(&mut c.pipe, &HelperReq::Shutdown)).await;
                }
                break;
            },
            _ = peer_closed(&mut conn) => break,
            _ = probe.tick(), if state.redirect.load(Ordering::Acquire) => {
                let Some(c) = conn.as_mut() else { break };
                // The UI reads a cached flag. Probe on the pipe owner thread,
                // so a worker exit is visible even without another lookup.
                let Ok(Ok(reply)) = timeout(Duration::from_secs(2), exchange(&mut c.pipe, &HelperReq::Ping)).await else {
                    break;
                };
                state.redirect.store(matches!(reply, HelperResp::Ok { message } if message == PING_ACTIVE), Ordering::Release);
                continue;
            }
            Some(job) = queue.recv() => job,
        };
        if job.deadline <= Instant::now() || job.cancel.is_cancelled() {
            let _ = job.reply.send(Err("提权助手请求在排队期间超时".into()));
            if stops_capture(&job.request) {
                break;
            }
            continue;
        }
        let result = tokio::select! {
            biased;
            _ = state.close.cancelled() => break,
            _ = job.cancel.cancelled(), if starts_session(&job.request) => break,
            result = tokio::time::timeout_at(job.deadline.into(),
                dispatch(&mut conn, state, &job)
            ) => result.unwrap_or_else(|_|Err("助手管道请求超时".into())),
        };
        let confirmed = matches!(result, Ok(Answer::Control(HelperResp::Ok { .. })));
        let lost = result.is_err() || (stops_capture(&job.request) && !confirmed);
        if confirmed {
            match job.request {
                HelperReq::StartWinDivert { .. } => state.redirect.store(true, Ordering::Release),
                HelperReq::StopWinDivert => state.redirect.store(false, Ordering::Release),
                _ => {}
            }
        }
        let abandoned = job.reply.send(result).is_err();
        if lost || (abandoned && starts_session(&job.request)) {
            // A timeout can leave a partial reply in flight. Never reuse it.
            break;
        }
    }
}

async fn dispatch(
    conn: &mut Option<Connection>,
    state: &WorkerState,
    job: &Job,
) -> Result<Answer, String> {
    let req = &job.request;
    if conn.is_none() {
        if !starts_session(req) {
            return Err("助手控制通道未连接".into());
        }
        let endpoint = launch()?;
        if state.close.is_cancelled() || job.cancel.is_cancelled() || job.deadline <= Instant::now()
        {
            return Err("启动助手已取消或超时".into());
        }
        let mut pipe = authenticated_pipe(&endpoint).await?;
        if !matches!(
            rpc_with_timeout(&mut pipe, &HelperReq::Ping).await?,
            HelperResp::Ok { .. }
        ) {
            return Err("助手未确认控制会话".into());
        }
        *conn = Some(Connection { endpoint, pipe });
        state.connected.store(true, Ordering::Release);
    }
    let active = conn.as_mut().ok_or("助手控制通道未连接")?;
    if job
        .start_claim
        .as_ref()
        .is_some_and(|claimed| claimed.swap(true, Ordering::AcqRel))
    {
        return Err("启动助手已取消".into());
    }
    if matches!(req, HelperReq::StreamNicCapture { .. }) {
        let mut stream = authenticated_pipe(&active.endpoint).await?;
        let reply = rpc_with_timeout(&mut stream, req).await?;
        if let HelperResp::Ok { message } = reply {
            let cancel = state.close.child_token();
            if let Some(old) = state.stream.lock().replace(cancel.clone()) {
                old.cancel();
            }
            return Ok(Answer::Stream(
                message,
                HelperNicStream::spawn(stream, cancel),
            ));
        }
        return Ok(Answer::Control(reply));
    }
    Ok(Answer::Control(
        rpc_with_timeout(&mut active.pipe, req).await?,
    ))
}

async fn rpc_with_timeout(pipe: &mut Pipe, request: &HelperReq) -> Result<HelperResp, String> {
    timeout(RPC_TIMEOUT, exchange(pipe, request))
        .await
        .map_err(|_| "助手控制操作超时".to_owned())?
}

async fn exchange(
    pipe: &mut (impl AsyncBufRead + AsyncWrite + Unpin),
    req: &HelperReq,
) -> Result<HelperResp, String> {
    let line = wire::json_line(req, REQUEST_LIMIT).map_err(|e| e.to_string())?;
    pipe.write_all(&line)
        .await
        .map_err(|e| format!("发送助手请求失败: {e}"))?;
    pipe.flush()
        .await
        .map_err(|e| format!("刷新助手请求失败: {e}"))?;
    let reply = wire::read_reply(pipe, RESPONSE_LIMIT)
        .await
        .map_err(|e| format!("读取助手响应失败: {e}"))?;
    serde_json::from_str(&reply).map_err(|e| format!("解析助手响应失败: {e}"))
}

async fn authenticated_pipe(endpoint: &Endpoint) -> Result<Pipe, String> {
    timeout(CONNECT_TIMEOUT, async {
        let mut pipe = loop {
            let exited =
                process_exited(unsafe { WaitForSingleObject(endpoint.process.as_raw_handle(), 0) })
                    .map_err(|e| format!("检查助手状态失败: {e}"))?;
            if exited {
                return Err("提权抓包助手意外退出".into());
            }
            match ClientOptions::new().open(&endpoint.name) {
                Ok(client) => break client,
                Err(e) if matches!(e.raw_os_error(), Some(2 | 231)) => {
                    // ERROR_FILE_NOT_FOUND / ERROR_PIPE_BUSY while the helper initializes.
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
                Err(e) => return Err(format!("打开助手控制管道失败: {e}")),
            }
        };
        let mut server = 0;
        let expected = unsafe { GetProcessId(endpoint.process.as_raw_handle()) };
        if expected == 0
            || unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } == 0
            || expected != server
            || unsafe { WaitForSingleObject(endpoint.process.as_raw_handle(), 0) } != WAIT_TIMEOUT
        {
            return Err("提权助手服务端身份验证失败".into());
        }
        let auth = format!("{}\n", endpoint.token);
        pipe.write_all(auth.as_bytes())
            .await
            .map_err(|e| format!("发送助手握手失败: {e}"))?;
        let mut reader = BufReader::new(pipe);
        let ack = wire::read_reply(&mut reader, AUTH_LIMIT)
            .await
            .map_err(|e| format!("读取助手握手失败: {e}"))?;
        if ack.trim() != "OK" {
            return Err("提权抓包助手鉴权失败".into());
        }
        Ok(reader)
    })
    .await
    .map_err(|_| "等待提权助手就绪超时".to_owned())?
}

fn launch() -> Result<Endpoint, String> {
    let parent_pid = std::process::id();
    let nonce = Uuid::new_v4().simple().to_string();
    let pipe_name = format!(r"\\.\pipe\mercury-rust-capture-{parent_pid}-{nonce}");
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let exe_str = exe.display().to_string();
    let params = format!(
        "--capture-helper --pipe \"{pipe_name}\" --token {token} --parent-pid {parent_pid}"
    );
    let verb_w = to_wide("runas");
    let file_w = to_wide(&exe_str);
    let params_w = to_wide(&params);
    let dir_w = exe
        .parent()
        .map(|p| to_wide(&p.display().to_string()))
        .unwrap_or_else(|| to_wide("."));
    let mut sei = ShellExecuteInfoW {
        cb_size: size_of::<ShellExecuteInfoW>() as u32,
        f_mask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: ptr::null_mut(),
        lp_verb: verb_w.as_ptr(),
        lp_file: file_w.as_ptr(),
        lp_parameters: params_w.as_ptr(),
        lp_directory: dir_w.as_ptr(),
        n_show: SW_HIDE,
        h_inst_app: ptr::null_mut(),
        lp_id_list: ptr::null_mut(),
        lp_class: ptr::null(),
        hkey_class: ptr::null_mut(),
        dw_hot_key: 0,
        h_icon_or_monitor: ptr::null_mut(),
        h_process: ptr::null_mut(),
    };
    let ok = unsafe { ShellExecuteExW(&mut sei) };
    if ok == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_CANCELLED) {
            return Err(
                "已取消管理员授权（UAC）：透明抓包或底层网卡抓包只需授权一次后台抓包助手，主窗口无需管理员运行"
                    .into(),
            );
        }
        return Err(format!("拉起提权抓包助手失败: {err}"));
    }

    if sei.h_process.is_null() || sei.h_process == INVALID_HANDLE_VALUE {
        return Err("未取得提权助手进程句柄".into());
    }
    // SAFETY: SEE_MASK_NOCLOSEPROCESS transfers a process handle on success.
    let process = unsafe { OwnedHandle::from_raw_handle(sei.h_process) };
    Ok(Endpoint {
        name: pipe_name,
        token,
        process,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    // In-memory queue only. No worker is launched.
    fn mock_worker(connected: bool) -> (HelperClient, mpsc::Receiver<Job>) {
        let (queue, rx) = mpsc::channel(1);
        let (_, finished) = sync_channel(1);
        let state = Arc::new(WorkerState::default());
        state.connected.store(connected, Ordering::Release);
        (
            HelperClient {
                worker: Mutex::new(Some(Worker {
                    queue,
                    state,
                    finished,
                })),
            },
            rx,
        )
    }

    #[test]
    fn cancellation_during_launch_prevents_a_late_start() {
        let (client, mut queue) = mock_worker(false);
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        let wait =
            std::thread::spawn(move || client.open_nic_stream_until("mock", "", cancel).is_err());
        let job = queue.blocking_recv().unwrap();
        trigger.cancel();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !wait.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let claimed = job.start_claim.unwrap().swap(true, Ordering::AcqRel);
        drop(job.reply);
        assert!(wait.join().unwrap());
        assert!(claimed);
    }

    #[test]
    fn acknowledged_start_is_not_lost_to_concurrent_cancellation() {
        let (client, mut queue) = mock_worker(true);
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        let wait = std::thread::spawn(move || {
            client.start_windivert_until(0, RedirectFilter::default(), cancel)
        });
        let job = queue.blocking_recv().unwrap();
        assert!(!job.start_claim.unwrap().swap(true, Ordering::AcqRel));
        trigger.cancel();
        assert!(
            job.reply
                .send(Ok(Answer::Control(HelperResp::Ok {
                    message: "mock".into()
                })))
                .is_ok()
        );
        wait.join().unwrap().unwrap();
    }

    #[tokio::test]
    async fn expired_stop_discards_the_session() {
        let (queue, receiver) = mpsc::channel(1);
        let (reply, result) = sync_channel(1);
        assert!(
            queue
                .try_send(Job {
                    request: HelperReq::StopWinDivert,
                    cancel: CancellationToken::new(),
                    start_claim: None,
                    deadline: Instant::now(),
                    reply,
                })
                .is_ok()
        );
        let state = WorkerState::default();
        timeout(Duration::from_secs(1), run_worker(receiver, &state))
            .await
            .unwrap();
        assert!(queue.is_closed());
        assert!(result.try_recv().unwrap().is_err());
    }

    #[tokio::test]
    async fn control_deadline_cancels_a_stalled_reply() {
        let (client, mut peer) = duplex(128);
        let mut client = BufReader::new(client);
        let result = timeout(
            Duration::from_millis(25),
            exchange(&mut client, &HelperReq::Ping),
        )
        .await;
        assert!(result.is_err());
        let mut buf = [0; 64];
        drop(client);
        use tokio::io::AsyncReadExt;
        let n = peer.read(&mut buf).await.unwrap();
        assert!(matches!(
            serde_json::from_slice(&buf[..n]),
            Ok(HelperReq::Ping)
        ));
        assert_eq!(peer.read(&mut buf).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn responds_after_json_ack_without_losing_buffered_frame() {
        let (client, mut peer) = duplex(128);
        let mut client = BufReader::new(client);
        peer.write_all(b"{\"kind\":\"ok\",\"message\":\"ready\"}\n\0\0\0\0")
            .await
            .unwrap();
        assert!(matches!(
            exchange(&mut client, &HelperReq::Ping).await,
            Ok(HelperResp::Ok { .. })
        ));
        assert!(wire::next_frame(&mut client).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn local_stop_unblocks_an_idle_reader() {
        let (reader, _silent_peer) = duplex(128);
        let cancel = CancellationToken::new();
        let mut stream = HelperNicStream::spawn(reader, cancel.clone());
        let blocked = tokio::task::spawn_blocking(move || stream.next_frame());
        tokio::task::yield_now().await;
        cancel.cancel();
        assert!(
            timeout(Duration::from_secs(1), blocked)
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn saturated_queue_does_not_block_stop_or_status() {
        let (queue, _rx) = mpsc::channel(1);
        let (_, finished) = sync_channel(1);
        let state = Arc::new(WorkerState::default());
        state.connected.store(true, Ordering::Release);
        let cancel = CancellationToken::new();
        *state.stream.lock() = Some(cancel.clone());
        let (reply, _result) = sync_channel(1);
        assert!(
            queue
                .try_send(Job {
                    request: HelperReq::Ping,
                    cancel: CancellationToken::new(),
                    start_claim: None,
                    deadline: Instant::now(),
                    reply
                })
                .is_ok()
        );
        let client = HelperClient {
            worker: Mutex::new(Some(Worker {
                queue,
                state: state.clone(),
                finished,
            })),
        };
        assert!(client.is_connected());
        assert!(client.get_nic_devices_if_connected().is_none());
        client.stop_nic_capture();
        assert!(!client.is_connected());
        assert!(state.close.is_cancelled() && cancel.is_cancelled());
    }
}
