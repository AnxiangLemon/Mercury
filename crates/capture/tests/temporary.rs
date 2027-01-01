//! All traffic in these tests is generated on loopback. No desktop proxy,
//! installed CA, real history directory or redirect driver is involved.
use mercury_capture::{CaptureService, types::CaptureRequest};
use mercury_core::Context;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(8);

async fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn start(service: &CaptureService, options: Value) -> Value {
    service
        .dispatch("StartCaptureTask", &[options])
        .await
        .unwrap()
}

async fn list(service: &CaptureService) -> Vec<Value> {
    service
        .dispatch("ListCaptureTasks", &[])
        .await
        .unwrap()
        .as_array()
        .unwrap()
        .to_vec()
}

async fn page(service: &CaptureService, task: &Value, before: i64, limit: usize) -> Value {
    service
        .dispatch(
            "GetCaptureTaskPage",
            &[task["id"].clone(), json!(before), json!(limit)],
        )
        .await
        .unwrap()
}

async fn stop(service: &CaptureService, task: &Value) {
    let ok = service
        .dispatch("StopCaptureTask", std::slice::from_ref(&task["id"]))
        .await
        .unwrap();
    assert_eq!(ok, true);
}

async fn read_header(socket: &mut TcpStream) -> String {
    let mut data = Vec::new();
    while !data.ends_with(b"\r\n\r\n") {
        assert!(data.len() < 16384);
        data.push(socket.read_u8().await.unwrap());
    }
    String::from_utf8(data).unwrap()
}

async fn send_http(port: u16, path: &str, body: &[u8]) {
    timeout(LIMIT, async {
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = origin.local_addr().unwrap();
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!(
            "POST http://{address}/{path}?private-query=1 HTTP/1.1\r\nHost: {address}\r\nX-Example: private-header\r\nContent-Length: 8\r\nConnection: close\r\n\r\nraw-body"
        );
        client.write_all(request.as_bytes()).await.unwrap();
        let (mut server, _) = origin.accept().await.unwrap();
        assert!(read_header(&mut server).await.starts_with(&format!("POST /{path}?private-query=1 ")));
        let mut upload = [0; 8];
        server.read_exact(&mut upload).await.unwrap();
        assert_eq!(&upload, b"raw-body");
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()
        );
        let respond = async {
            server.write_all(response.as_bytes()).await.unwrap();
            server.write_all(body).await.unwrap();
        };
        let receive = async {
            assert!(read_header(&mut client).await.starts_with("HTTP/1.1 200"));
            let mut actual = vec![0; body.len()];
            client.read_exact(&mut actual).await.unwrap();
            assert_eq!(actual.len(), body.len());
            assert!(actual == body);
        };
        tokio::join!(respond, receive);
    }).await.expect("local request completed");
}

async fn wait_for_count(service: &CaptureService, task: &Value, count: usize) {
    timeout(LIMIT, async {
        loop {
            if let Some(info) = list(service).await.iter().find(|t| t["id"] == task["id"])
                && info["count"] == count
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected committed sessions");
}

#[tokio::test]
async fn job_history_body_policy_and_listener_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let log = events.clone();
    let ctx = Context::new(dir.path().into()).with_emitter(move |name, data| {
        log.lock().unwrap().push((name.to_owned(), data));
    });
    let service = CaptureService::isolated(ctx.clone());
    let ordinary = free_port().await;
    service
        .proxy
        .start("127.0.0.1", ordinary, false, false)
        .await
        .unwrap();
    assert!(service.proxy.store.persist_bodies());
    service
        .proxy
        .store
        .upsert(CaptureRequest {
            id: "keep".into(),
            host: "ordinary.invalid".into(),
            url: "http://ordinary.invalid/".into(),
            req_body_raw: b"ordinary sample".to_vec(),
            ..Default::default()
        })
        .unwrap();
    let original = service.proxy.status().revision;
    let bytes = service.proxy.store.store_bytes();
    let port = free_port().await;
    let job = start(
        &service,
        json!({"name":" 临时观察 ", "port": port, "hostFilter":"127.0.0.1"}),
    )
    .await;
    assert_eq!(job["name"], "临时观察");
    assert_eq!(job["phase"], "running");
    assert_eq!(
        service.active_proxy_url(),
        Some(format!("http://127.0.0.1:{ordinary}"))
    );
    assert!(
        service
            .dispatch("DeleteCaptureTask", &[job["id"].clone()])
            .await
            .is_err()
    );
    assert!(
        service
            .dispatch(
                "StartCaptureTask",
                &[json!({"name":"second","port": free_port().await})]
            )
            .await
            .is_err()
    );

    let large = "私".repeat(400_000);
    send_http(port, "large", large.as_bytes()).await;
    send_http(port, "second", b"private-response").await;
    wait_for_count(&service, &job, 2).await;
    let newest = page(&service, &job, 0, 1).await;
    assert!(
        newest["items"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with("/second")
    );
    assert_eq!(newest["hasMore"], true);
    let older = page(&service, &job, newest["nextBefore"].as_i64().unwrap(), 1).await;
    assert_eq!(older["hasMore"], false);
    let first = &older["items"][0];
    let preview_args = [job["id"].clone(), first["id"].clone()];
    let preview = service
        .dispatch("GetCaptureTaskPreview", &preview_args)
        .await
        .unwrap();
    assert_eq!(preview["request"], "raw-body");
    assert_eq!(preview["responseTruncated"], true);
    let text = preview["response"].as_str().unwrap();
    assert!(text.len() <= 16 * 1024 && text.len() >= 16 * 1024 - 3 && large.starts_with(text));
    assert!(!dir.path().join("temporary-jobs").exists());
    assert_eq!(
        std::fs::read_dir(service.proxy.store.body_dir())
            .unwrap()
            .count(),
        0
    );
    assert_eq!(service.proxy.store.session_count(), 1);
    assert_eq!(service.proxy.store.store_bytes(), bytes);
    assert_eq!(service.proxy.status().revision, original);
    assert!(
        service
            .dispatch("GetCaptureSummary", &[first["id"].clone()])
            .await
            .is_err()
    );
    stop(&service, &job).await;
    assert!(service.proxy.is_running());
    assert_port_released(port).await;
    assert!(
        service
            .dispatch("GetCaptureTaskPreview", &preview_args)
            .await
            .is_err()
    );
    let rows = page(&service, &job, 0, 500).await;
    assert_eq!(rows["items"].as_array().unwrap().len(), 2);
    assert_eq!(rows["items"][1]["responseSize"], large.len());
    let summary = rows.to_string();
    for marker in [
        "private-query",
        "private-header",
        "raw-body",
        "private-response",
        "私",
        "ordinary.invalid",
    ] {
        assert!(!summary.contains(marker));
    }
    assert_eq!(list(&service).await[0]["reason"], "manual");
    assert!(events.lock().unwrap().is_empty());
    send_http(ordinary, "normal", b"ordinary reply").await;
    service.proxy.stop_and_wait().await.unwrap();
    assert_eq!(service.proxy.store.session_count(), 2);
    assert!(service.proxy.store.persist_bodies());
    assert_eq!(
        service.proxy.store.get_detail("keep").unwrap().req_body_raw,
        b"ordinary sample"
    );
    drop(service);
    let reopened = CaptureService::isolated(ctx);
    assert!(list(&reopened).await.is_empty());
    assert_eq!(reopened.proxy.store.session_count(), 2);
    assert_eq!(
        reopened
            .proxy
            .store
            .get_detail("keep")
            .unwrap()
            .req_body_raw,
        b"ordinary sample"
    );
}

#[tokio::test]
async fn tasks_reject_invalid_or_stale_actions_without_touching_the_next_run() {
    let dir = tempfile::tempdir().unwrap();
    let service = CaptureService::isolated(Context::new(dir.path().into()));
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = reserved.local_addr().unwrap().port();
    for options in [
        json!({"name":"  ", "port":1}),
        json!({"name":"x", "port":0}),
        json!({"name":"x", "port":65536}),
        json!({"name":"x", "port":port}),
        json!({"name":"x", "port":1, "hostFilter":"https://a.invalid/private"}),
        json!({"name":"x", "port":1, "hostFilter":"*.invalid"}),
        json!({"name":"x", "port":1, "hostFilter":"localhost:9090"}),
        json!({"name":"x", "port":1, "enableMitm":true}),
    ] {
        assert!(
            service
                .dispatch("StartCaptureTask", &[options])
                .await
                .is_err()
        );
    }
    assert!(list(&service).await.is_empty());
    drop(reserved);
    let first = start(
        &service,
        json!({"name":"同名", "port":port, "hostFilter":"NO-MATCH.invalid."}),
    )
    .await;
    assert_eq!(first["hostFilter"], "no-match.invalid");
    send_http(port, "not-saved", b"normal response").await;
    stop(&service, &first).await;
    assert_eq!(list(&service).await[0]["count"], 0);
    let next = start(&service, json!({"name":"同名", "port":port})).await;
    assert_ne!(next["id"], first["id"]);
    assert!(
        service
            .dispatch("StopCaptureTask", &[first["id"].clone()])
            .await
            .is_err()
    );
    service
        .dispatch("DeleteCaptureTask", &[first["id"].clone()])
        .await
        .unwrap();
    assert!(
        service
            .dispatch("GetCaptureTaskPage", &[first["id"].clone()])
            .await
            .is_err()
    );
    assert_eq!(list(&service).await[0]["id"], next["id"]);
    send_http(port, "live", b"visible").await;
    wait_for_count(&service, &next, 1).await;
    service.shutdown();
    assert!(list(&service).await.is_empty());
    assert!(
        service
            .dispatch("StartCaptureTask", &[json!({"name":"after","port":port})])
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_streams_finalize_privately_and_manual_stop_survives_a_dropped_caller() {
    timeout(LIMIT, async {
        let tmp = tempfile::tempdir().unwrap();
        let service = CaptureService::isolated(Context::new(tmp.path().into()));
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = origin.local_addr().unwrap();
        let port = free_port().await;
        let job = start(&service, json!({"name":"streams", "port":port})).await;
        let mut ws = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!(
            "GET http://{address}/socket HTTP/1.1\r\nHost: {address}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        ws.write_all(request.as_bytes()).await.unwrap();
        let (mut upstream, _) = origin.accept().await.unwrap();
        assert!(read_header(&mut upstream).await.starts_with("GET /socket "));
        upstream.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n").await.unwrap();
        assert!(read_header(&mut ws).await.starts_with("HTTP/1.1 101"));
        let frames = b"\x81\x07private".repeat(130);
        upstream.write_all(&frames).await.unwrap();
        let mut read = vec![0; frames.len()];
        ws.read_exact(&mut read).await.unwrap();
        assert_eq!(read, frames);

        let mut sse = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        sse.write_all(format!("GET http://{address}/stream HTTP/1.1\r\nHost: {address}\r\nAccept: text/event-stream\r\n\r\n").as_bytes()).await.unwrap();
        let (mut stream, _) = origin.accept().await.unwrap();
        assert!(read_header(&mut stream).await.starts_with("GET /stream "));
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 1000\r\n\r\ndata: private\n\n").await.unwrap();
        assert!(read_header(&mut sse).await.starts_with("HTTP/1.1 200"));
        let mut event = [0; 15];
        sse.read_exact(&mut event).await.unwrap();
        assert_eq!(&event, b"data: private\n\n");
        wait_for_count(&service, &job, 2).await;
        let args = [job["id"].clone()];
        let mut stop_request = Box::pin(service.dispatch("StopCaptureTask", &args));
        // Poll exactly once. Cleanup is owned by the task, not the IPC future.
        let _ = futures_util::poll!(&mut stop_request);
        drop(stop_request);
        loop {
            if list(&service).await[0]["phase"] == "finished" {
                break;
            }
            tokio::task::yield_now().await;
        }
        let result = page(&service, &job, 0, 50).await;
        let rows = result["items"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["protocol"], "SSE");
        assert_eq!(rows[0]["streaming"], false);
        assert_eq!(rows[0]["responseSize"], 15);
        assert_eq!(rows[1]["protocol"], "WebSocket");
        assert_eq!(rows[1]["wsMessageCount"], 130);
        assert!(!result.to_string().contains("private"));
        assert_eq!(service.proxy.store.session_count(), 0);
        assert!(!tmp.path().join("temporary-jobs").exists());
    }).await.expect("the job drained both live streams");
}

#[tokio::test]
async fn simultaneous_starts_have_one_owner_and_finished_jobs_are_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let service = CaptureService::isolated(Context::new(tmp.path().into()));
    let port = free_port().await;
    let args = [json!({"name":"#1","port":port})];
    let (left, right) = tokio::join!(
        service.dispatch("StartCaptureTask", &args),
        service.dispatch("StartCaptureTask", &args)
    );
    assert_ne!(left.is_ok(), right.is_ok());
    let first = left.or(right).unwrap();
    stop(&service, &first).await;
    for n in 2..=9 {
        let next = start(&service, json!({"name":format!("#{n}"),"port":port})).await;
        stop(&service, &next).await;
    }
    let tasks = list(&service).await;
    assert_eq!(tasks.len(), 8);
    assert_eq!(tasks[0]["name"], "#9");
    assert_eq!(tasks[7]["name"], "#2");
    assert!(
        service
            .dispatch("GetCaptureTaskPage", &[first["id"].clone()])
            .await
            .is_err()
    );
}

async fn assert_port_released(port: u16) {
    // A connect to a closed port may retry for seconds on Windows. Rebinding
    // also verifies the port can be reused immediately by a subsequent job.
    drop(
        TcpListener::bind(("127.0.0.1", port))
            .await
            .expect("listener released"),
    );
}

async fn finished(service: &CaptureService, job: &Value) -> Value {
    timeout(LIMIT, async {
        loop {
            if let Some(info) = list(service)
                .await
                .into_iter()
                .find(|row| row["id"] == job["id"] && row["phase"] == "finished")
            {
                return info;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("job did not stop")
}

#[tokio::test]
async fn idle_deadline_and_expiry_run_without_the_ui_and_never_stop_a_successor() {
    let tmp = tempfile::tempdir().unwrap();
    let service = CaptureService::isolated(Context::new(tmp.path().into()));
    let port = free_port().await;
    let job = start(
        &service,
        json!({
            "name":"idle", "port":port, "durationSeconds":1, "cleanupSeconds":2
        }),
    )
    .await;
    assert!(job["expiresAt"].is_string());
    assert_eq!(job["maxSessions"], 1000);
    // Do not poll while waiting. The listener must be closed by the backend.
    tokio::time::sleep(Duration::from_secs(1)).await;
    timeout(LIMIT, async {
        while TcpListener::bind(("127.0.0.1", port)).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("deadline did not release the listener");
    let ended = finished(&service, &job).await;
    assert_eq!(ended["reason"], "timeout");
    assert_eq!(ended["count"], 0);
    assert!(ended["cleanupAt"].is_string());
    let manual = start(
        &service,
        json!({
            "name":"manual", "port":port, "durationSeconds":1, "cleanupSeconds":0
        }),
    )
    .await;
    send_http(port, "ephemeral", b"temporary").await;
    stop(&service, &manual).await;
    assert!(
        list(&service)
            .await
            .iter()
            .all(|row| row["id"] != manual["id"])
    );
    let next = start(&service, json!({"name":"next","port":port})).await;
    assert_eq!(next["durationSeconds"], 300);
    assert_eq!(next["cleanupSeconds"], 1800);
    tokio::time::sleep(Duration::from_millis(1050)).await;
    let remaining = timeout(LIMIT, async {
        loop {
            let rows = list(&service).await;
            if rows.iter().all(|row| row["id"] != job["id"]) {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("summary did not expire");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["id"], next["id"]);
    assert!(
        service
            .dispatch("GetCaptureTaskPage", &[job["id"].clone()])
            .await
            .is_err()
    );
    send_http(port, "successor", b"still here").await;
    stop(&service, &next).await;
    assert_eq!(list(&service).await[0]["reason"], "manual");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn reaching_the_limit_finishes_both_concurrent_responses_including_the_last_body() {
    let tmp = tempfile::tempdir().unwrap();
    let service = CaptureService::isolated(Context::new(tmp.path().into()));
    let port = free_port().await;
    for n in 0..3 {
        let task = start(
            &service,
            json!({
                "name":format!("quota-{n}"), "port":port, "maxSessions":2
            }),
        )
        .await;
        let large = vec![b'L'; 2 * 1024 * 1024 + n];
        tokio::join!(
            send_http(port, "short", b"ok"),
            send_http(port, "large", &large)
        );
        let info = finished(&service, &task).await;
        assert_eq!(info["reason"], "limit");
        assert_eq!(info["count"], 2);
        let result = page(&service, &task, 0, 500).await;
        let rows = result["items"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row["streaming"] == false && row["failed"] == false)
        );
        assert!(rows.iter().any(|row| row["responseSize"] == large.len()));
        assert_port_released(port).await;
    }
    assert_eq!(service.proxy.store.session_count(), 0);
}

#[tokio::test]
async fn a_pipelined_request_after_the_last_admission_never_reaches_the_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let service = CaptureService::isolated(Context::new(tmp.path().into()));
    let port = free_port().await;
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = origin.local_addr().unwrap();
    let job = start(&service, json!({"name":"last","port":port,"maxSessions":1})).await;
    timeout(LIMIT, async {
        let mut client = TcpStream::connect(("127.0.0.1",port)).await.unwrap();
        let request = format!("GET http://{addr}/last HTTP/1.1\r\nHost: {addr}\r\n\r\nGET http://{addr}/later HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        let (mut first, _) = origin.accept().await.unwrap();
        assert!(read_header(&mut first).await.starts_with("GET /last "));
        first.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone").await.unwrap();
        drop(first);
        assert!(read_header(&mut client).await.starts_with("HTTP/1.1 200"));
        let mut text = [0; 4];
        client.read_exact(&mut text).await.unwrap();
        assert_eq!(&text, b"done");
        let info = finished(&service,&job).await;
        assert_eq!(info["reason"], "limit");
        assert_eq!(info["count"], 1);
        assert!(timeout(Duration::from_millis(100), origin.accept()).await.is_err(),
            "the already open client started another upstream request after quota");
    }).await.expect("last response completed");
}

#[tokio::test]
async fn rejects_invalid_limits_and_cleans_long_lived_streams_without_counting_updates_as_sessions()
{
    let tmp = tempfile::tempdir().unwrap();
    let service = CaptureService::isolated(Context::new(tmp.path().into()));
    let port = free_port().await;
    for (field, invalid) in [
        ("durationSeconds", 0),
        ("durationSeconds", 86401),
        ("maxSessions", 0),
        ("maxSessions", 5001),
        ("cleanupSeconds", -1),
        ("cleanupSeconds", 86401),
    ] {
        let mut options = json!({"name":"invalid","port":port});
        options[field] = json!(invalid);
        assert!(
            service
                .dispatch("StartCaptureTask", &[options])
                .await
                .is_err()
        );
    }
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = origin.local_addr().unwrap();
    let task = start(
        &service,
        json!({
            "name":"one-stream", "port":port, "maxSessions":1, "durationSeconds":30
        }),
    )
    .await;
    let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    client.write_all(format!("GET http://{address}/stream HTTP/1.1\r\nHost: {address}\r\nAccept: text/event-stream\r\n\r\n").as_bytes()).await.unwrap();
    let (mut server, _) = timeout(LIMIT, origin.accept()).await.unwrap().unwrap();
    read_header(&mut server).await;
    server.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 400\r\n\r\ndata: a\n\ndata: b\n\n").await.unwrap();
    assert!(read_header(&mut client).await.starts_with("HTTP/1.1 200"));
    let mut first = [0; 18];
    client.read_exact(&mut first).await.unwrap();
    assert_eq!(&first, b"data: a\n\ndata: b\n\n");
    let info = finished(&service, &task).await;
    assert_eq!(info["reason"], "limit");
    assert_eq!(info["count"], 1);
    let rows = page(&service, &task, 0, 10).await;
    assert_eq!(rows["items"][0]["streaming"], false);
    assert_eq!(rows["items"][0]["responseSize"], first.len());
    assert!(
        service
            .dispatch(
                "GetCaptureTaskPreview",
                &[task["id"].clone(), rows["items"][0]["id"].clone()]
            )
            .await
            .is_err()
    );
}
