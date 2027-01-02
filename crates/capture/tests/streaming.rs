//! Real HTTP on loopback. Both sides gate their last write on the peer having
//! received the first, so a buffering implementation fails by timeout.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use flate2::{Compression, write::GzEncoder};
use mercury_capture::CaptureService;
use mercury_capture::rules::{Rule, RuleEdit};
use mercury_capture::settings::SniffSettings;
use mercury_core::Context;
use serde_json::json;
use std::io::Write;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(8);

struct Fixture {
    service: CaptureService,
    origin: TcpListener,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = CaptureService::isolated(Context::new(dir.path().to_path_buf()));
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rewrite = |path: &str, edits| Rule {
            id: path.into(),
            enabled: true,
            match_expr: path.into(),
            action: "rewrite".into(),
            edits,
            ..Default::default()
        };
        let replace = |target: &str| RuleEdit {
            target: target.into(),
            op: "replace".into(),
            find: "old".into(),
            value: "new".into(),
            ..Default::default()
        };
        service
            .proxy
            .save_settings(SniffSettings {
                rules: vec![
                    rewrite(
                        "/stream",
                        vec![RuleEdit {
                            target: "responseHeader".into(),
                            op: "set".into(),
                            name: "X-Edited".into(),
                            value: "yes".into(),
                            ..Default::default()
                        }],
                    ),
                    // An enabled body rule must only force buffering for matching URLs.
                    rewrite(
                        "/edit",
                        vec![replace("responseBody"), replace("requestBody")],
                    ),
                ],
                ..Default::default()
            })
            .unwrap();
        let port = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        service
            .proxy
            .start("127.0.0.1", port, false, true)
            .await
            .unwrap();
        Self {
            service,
            origin,
            _dir: dir,
        }
    }

    fn client(&self) -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .proxy(
                reqwest::Proxy::all(format!("http://127.0.0.1:{}", self.service.proxy.port()))
                    .unwrap(),
            )
            .no_gzip()
            .timeout(LIMIT)
            .build()
            .unwrap()
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.origin.local_addr().unwrap())
    }

    async fn accept(&self) -> (BufReader<TcpStream>, String) {
        let mut conn = BufReader::new(self.origin.accept().await.unwrap().0);
        let headers = read_head(&mut conn).await;
        (conn, headers)
    }
}

async fn read_head(conn: &mut BufReader<TcpStream>) -> String {
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert!(
            conn.read_line(&mut head).await.unwrap() > 0,
            "early EOF: {head}"
        );
    }
    head.to_ascii_lowercase()
}

#[tokio::test]
async fn monitor_tracks_client_bytes_and_activity_until_stream_cancellation() {
    let f = Fixture::new().await;
    timeout(LIMIT, async {
        let address = f.origin.local_addr().unwrap();
        let stream = TcpStream::connect(("127.0.0.1", f.service.proxy.port())).await.unwrap();
        let mut client = BufReader::new(stream);
        let head = format!("GET http://{address}/events HTTP/1.1\r\nHost: {address}\r\n\r\n");
        client.write_all(head.as_bytes()).await.unwrap();
        let (mut origin, _) = f.accept().await;
        let before = f.service.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_eq!(before["running"], true);
        assert_eq!(before["activeConnections"], 1);
        assert_eq!(before["activeRequests"], 1);
        assert_eq!(before["uploadBytes"], head.len());
        assert_eq!(before["downloadBytes"], 0);
        assert_eq!(before["requestCount"], 0);

        origin.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 1024\r\n\r\ndata: ping\n\n").await.unwrap();
        let response = read_head(&mut client).await;
        let mut message = [0; 12];
        client.read_exact(&mut message).await.unwrap();
        assert_eq!(&message, b"data: ping\n\n");
        let stream = f.service.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_eq!(stream["downloadBytes"], response.len() + message.len());
        assert_eq!(stream["requestCount"], 1);
        assert_eq!(stream["activeRequests"], 1);
        // The live sampler reserves at least 1 KiB, even for a tiny event.
        assert_eq!(stream["bodyBufferBytes"], 1024);

        f.service.proxy.stop_and_wait().await.unwrap();
        let stopped = f.service.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_ne!(stopped["epoch"], before["epoch"]);
        assert_eq!(stopped["activeConnections"], 0);
        assert_eq!(stopped["activeRequests"], 0);
        assert_eq!(stopped["bodyBufferBytes"], 0);
    }).await.expect("monitor stalled a loopback transfer");
}

#[tokio::test]
async fn chunked_download_keeps_both_cookies_and_does_not_revive_cleared_history() {
    let f = Fixture::new().await;
    let (resume, wait) = oneshot::channel();
    let backend = async {
        let (mut conn, _) = f.accept().await;
        conn.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nSet-Cookie: a=1; Path=/\r\nSet-Cookie: b=2; Path=/\r\nConnection: close\r\n\r\n3\r\nold\r\n").await.unwrap();
        wait.await.unwrap();
        conn.write_all(b"4\r\ntail\r\n0\r\n\r\n").await.unwrap();
    };
    let consumer = async {
        let mut response = f.client().get(f.url("/stream")).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["x-edited"], "yes");
        let cookies: Vec<_> = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(cookies, ["a=1; Path=/", "b=2; Path=/"]);
        let mut prefix = Vec::new();
        while prefix.len() < 3 {
            prefix.extend_from_slice(&response.chunk().await.unwrap().expect("missing prefix"));
        }
        assert_eq!(prefix, b"old");
        assert_eq!(f.service.proxy.get_captures().len(), 1);
        f.service.proxy.clear_captures().unwrap();
        resume.send(()).unwrap();
        assert_eq!(response.bytes().await.unwrap(), "tail");
        assert!(f.service.proxy.get_captures().is_empty());
    };
    timeout(LIMIT, async { tokio::join!(backend, consumer) })
        .await
        .expect("download stalled before the first chunk");
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn large_upload_reaches_origin_before_the_tail_is_sent() {
    let f = Fixture::new().await;
    const SIZE: usize = (1 << 20) + 8192;
    timeout(LIMIT, async {
        let address = f.origin.local_addr().unwrap();
        let stream = TcpStream::connect(("127.0.0.1", f.service.proxy.port())).await.unwrap();
        let mut client = BufReader::new(stream);
        let head = format!("POST http://{address}/stream HTTP/1.1\r\nHost: {address}\r\nContent-Length: {SIZE}\r\nConnection: close\r\n\r\n");
        client.write_all(head.as_bytes()).await.unwrap();
        client.write_all(&[b'a'; 8192]).await.unwrap();
        let (mut origin, headers) = f.accept().await;
        assert!(headers.contains(&format!("\r\ncontent-length: {SIZE}\r\n")), "{headers}");
        let mut data = vec![0; SIZE];
        origin.read_exact(&mut data[..8192]).await.unwrap();
        assert!(data[..8192].iter().all(|&byte| byte == b'a'));
        // The upload is already in flight. Its delayed suffix must count
        // towards send time rather than time waiting for response headers.
        tokio::time::sleep(Duration::from_millis(80)).await;
        let tail = vec![b'z'; SIZE - 8192];
        let (sent, received) = tokio::join!(client.write_all(&tail), origin.read_exact(&mut data[8192..]));
        sent.unwrap();
        received.unwrap();
        assert_eq!(&data[8192..], &tail);
        origin.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").await.unwrap();
        assert!(read_head(&mut client).await.starts_with("http/1.1 204"));
        let captures = f.service.proxy.get_captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].request_size, SIZE);
        let detail = f.service.proxy.get_detail(&captures[0].id).unwrap();
        assert!(detail.timings.unwrap().send >= 65);
    }).await.expect("upload stalled before the origin received the first bytes");
    f.service.proxy.stop_and_wait().await.unwrap();
}

fn gzip(plain: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(plain).unwrap();
    encoder.finish().unwrap()
}

async fn serve_gzip(f: &Fixture, wire: &[u8]) {
    let (mut conn, _) = f.accept().await;
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        wire.len()
    );
    conn.write_all(head.as_bytes()).await.unwrap();
    conn.write_all(wire).await.unwrap();
}

#[tokio::test]
async fn compressed_preview_reads_all_members_without_changing_the_wire() {
    let f = Fixture::new().await;
    let mut wire = gzip(b"first-");
    wire.extend(gzip(b"second"));
    let response = async {
        let response = f.client().get(f.url("/gzip")).send().await.unwrap();
        assert_eq!(response.headers()["content-encoding"], "gzip");
        assert_eq!(response.bytes().await.unwrap(), wire);
    };
    timeout(LIMIT, async {
        tokio::join!(serve_gzip(&f, &wire), response)
    })
    .await
    .unwrap();
    let summary = &f.service.proxy.get_captures()[0];
    let saved = f.service.proxy.get_detail(&summary.id).unwrap();
    assert_eq!(saved.response_size, wire.len());
    assert_eq!(saved.response_body, "first-second");
    assert!(saved.response_body_decoded);
    assert!(!saved.response_body_truncated);
    for redacted in [false, true] {
        let path = f._dir.path().join("compressed.har");
        f.service.proxy.export_har(&path, redacted).unwrap();
        let har: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let response = &har["log"]["entries"][0]["response"];
        assert_eq!(response["bodySize"], wire.len());
        assert_eq!(response["content"]["size"], "first-second".len());
        assert_eq!(response["content"]["text"].is_null(), redacted);
    }
    assert_eq!(f.service.proxy.status().request_count, 1);
    let port = f.service.proxy.port();
    f.service.proxy.stop_and_wait().await.unwrap();
    f.service
        .proxy
        .start("127.0.0.1", port, false, true)
        .await
        .unwrap();
    let status = f.service.proxy.status();
    assert_eq!(status.request_count, 0);
    assert!(status.last_request.is_empty());
    assert_eq!(f.service.proxy.get_captures().len(), 1);
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn chunked_gzip_finalizes_with_all_members_or_the_original_damaged_bytes() {
    let f = Fixture::new().await;
    for corrupt in [false, true] {
        let first = gzip(b"first");
        let mut second = gzip(b"-second");
        if corrupt {
            second.pop();
        }
        let wire = [first.as_slice(), second.as_slice()].concat();
        let backend = async {
            let (mut conn, _) = f.accept().await;
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").await.unwrap();
            for member in [&first, &second] {
                conn.write_all(format!("{:x}\r\n", member.len()).as_bytes())
                    .await
                    .unwrap();
                conn.write_all(member).await.unwrap();
                conn.write_all(b"\r\n").await.unwrap();
            }
            conn.write_all(b"0\r\n\r\n").await.unwrap();
        };
        let consumer = async {
            let response = f.client().get(f.url("/chunked-gzip")).send().await.unwrap();
            assert_eq!(response.headers()["content-encoding"], "gzip");
            assert_eq!(response.bytes().await.unwrap(), wire);
        };
        timeout(LIMIT, async { tokio::join!(backend, consumer) })
            .await
            .unwrap();
        let row = f
            .service
            .proxy
            .get_captures()
            .into_iter()
            .max_by_key(|row| row.seq)
            .unwrap();
        let saved = f.service.proxy.store.get_raw_session(&row.id).unwrap();
        assert!(!saved.streaming && !saved.response_body_truncated);
        assert_eq!(saved.response_size, wire.len());
        assert_eq!(saved.response_body_decoded, !corrupt);
        assert_eq!(saved.response_body_decode_failed, corrupt);
        assert_eq!(
            saved.resp_body_raw,
            if corrupt {
                wire
            } else {
                b"first-second".to_vec()
            }
        );
    }
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn encoded_upload_is_forwarded_intact_and_reopened_exactly_once() {
    let f = Fixture::new().await;
    // A gzipped file can itself be sent with HTTP Content-Encoding: gzip.
    let file = gzip(b"the inner file");
    for valid in [true, false] {
        let wire = if valid {
            gzip(&file)
        } else {
            b"broken gzip".to_vec()
        };
        let backend = async {
            let (mut conn, headers) = f.accept().await;
            assert!(headers.to_lowercase().contains("content-encoding: gzip"));
            let mut body = vec![0; wire.len()];
            conn.read_exact(&mut body).await.unwrap();
            assert_eq!(body, wire);
            conn.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        };
        let consumer = f
            .client()
            .post(f.url("/compressed-file"))
            .header("content-encoding", "gzip")
            .body(wire.clone())
            .send();
        let (_, response) = timeout(LIMIT, async { tokio::join!(backend, consumer) })
            .await
            .unwrap();
        assert_eq!(response.unwrap().status(), 204);
        let row = f
            .service
            .proxy
            .get_captures()
            .into_iter()
            .max_by_key(|row| row.seq)
            .unwrap();
        let saved = f.service.proxy.get_detail(&row.id).unwrap();
        assert_eq!(saved.request_size, wire.len());
        assert_eq!(saved.request_body_decoded, valid);
        assert_eq!(saved.request_body_decode_failed, !valid);
        let body = f
            .service
            .dispatch("GetSniffRequestBody", &[json!(row.id)])
            .await;
        if valid {
            assert_eq!(body.unwrap(), B64.encode(&file));
        } else {
            assert!(body.unwrap_err().contains("解压"));
        }
    }
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn switching_off_body_persistence_during_sse_preserves_the_live_upload_and_final_response() {
    let f = Fixture::new().await;
    // A small encoded upload whose decoded copy spills to a history file.
    let decoded = vec![b'x'; 600 << 10];
    let wire = gzip(&decoded);
    let (resume, wait) = oneshot::channel();
    let backend = async {
        let (mut origin, _) = f.accept().await;
        let mut request = vec![0; wire.len()];
        origin.read_exact(&mut request).await.unwrap();
        assert_eq!(request, wire);
        origin.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n9\r\ndata: a\n\n\r\n").await.unwrap();
        wait.await.unwrap();
        origin
            .write_all(b"9\r\ndata: b\n\n\r\n0\r\n\r\n")
            .await
            .unwrap();
    };
    let consumer = async {
        let mut response = f
            .client()
            .post(f.url("/stream"))
            .header("content-encoding", "gzip")
            .body(wire.clone())
            .send()
            .await
            .unwrap();
        let mut event = Vec::new();
        while event.len() < 9 {
            event.extend_from_slice(&response.chunk().await.unwrap().unwrap());
        }
        assert_eq!(event, b"data: a\n\n");
        let id = f.service.proxy.get_captures().pop().unwrap().id;
        let store = &f.service.proxy.store;
        assert!(store.get_raw_session(&id).unwrap().req_body_file.is_some());
        let trace = json!(store.get_detail(&id).unwrap())["ruleTrace"].clone();
        assert_eq!(trace["request"]["rows"][0]["result"], "notApplicable");
        assert_eq!(trace["response"]["rows"][0]["result"], "matched");
        assert_eq!(trace["response"]["rows"][1]["result"], "missed");
        f.service
            .dispatch("SetSniffPersistBodies", &[json!(false)])
            .await
            .unwrap();
        resume.send(()).unwrap();
        assert_eq!(response.bytes().await.unwrap(), "data: b\n\n");
        let row = store.get_raw_session(&id).unwrap();
        assert!(row.memory_only_bodies && !row.streaming && row.error.is_empty());
        assert!(row.request_body_decoded && !row.response_body_truncated);
        assert_eq!(row.request_size, wire.len());
        assert_eq!(row.req_body_raw, decoded);
        assert_eq!(row.resp_body_raw, b"data: a\n\ndata: b\n\n");
        assert_eq!(json!(row)["ruleTrace"], trace);
        (id, trace)
    };
    let (_, (id, trace)) = timeout(LIMIT, async { tokio::join!(backend, consumer) })
        .await
        .unwrap();
    f.service.proxy.stop_and_wait().await.unwrap();
    let reopened = CaptureService::isolated(Context::new(f._dir.path().into()));
    let row = reopened.proxy.store.get_raw_session(&id).unwrap();
    assert_eq!(json!(row)["ruleTrace"], trace);
    assert!(!row.streaming && row.req_body_raw.is_empty() && row.resp_body_raw.is_empty());
    assert_eq!(row.response_size, 18);
}

#[tokio::test]
async fn har_separates_waiting_for_headers_from_receiving_a_stream() {
    let f = Fixture::new().await;
    let client = f.client();
    let (release, resume) = oneshot::channel();
    let backend = async {
        let (mut conn, _) = f.accept().await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nyes")
            .await
            .unwrap();
        read_head(&mut conn).await;
        conn.write_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n1\r\na\r\n",
        )
        .await
        .unwrap();
        resume.await.unwrap();
        conn.write_all(b"1\r\nb\r\n0\r\n\r\n").await.unwrap();
    };
    let consumer =
        async {
            let response = client.get(f.url("/slow-headers")).send().await.unwrap();
            assert_eq!(response.bytes().await.unwrap(), "yes");
            let mut response = client.get(f.url("/slow-body")).send().await.unwrap();
            assert_eq!(response.chunk().await.unwrap().unwrap(), "a");
            // Hold the rest of this ordinary (non-SSE) response until the first
            // progress update. Its initial body timestamp must already be visible.
            let partial =
                loop {
                    if let Some(entry) = f.service.proxy.get_captures().iter().find(|row| {
                        row.path == "/slow-body" && row.streaming && row.response_size == 1
                    }) {
                        break f.service.proxy.get_detail(&entry.id).unwrap();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                };
            let observed = partial.timings.unwrap();
            let first = observed
                .first_body
                .expect("no first-body observation in live HTTP detail");
            assert!((partial.duration - observed.receive..=partial.duration).contains(&first));
            release.send(()).unwrap();
            assert_eq!(response.bytes().await.unwrap(), "b");
            let finished = f.service.proxy.get_detail(&partial.id).unwrap();
            assert_eq!(finished.timings.unwrap().first_body, Some(first));
        };
    timeout(LIMIT, async { tokio::join!(backend, consumer) })
        .await
        .unwrap();
    f.service.proxy.stop_and_wait().await.unwrap();
    let sessions = f.service.proxy.get_captures();
    assert_eq!(sessions.len(), 2);
    for summary in sessions {
        let row = f.service.proxy.get_detail(&summary.id).unwrap();
        let t = row.timings.unwrap();
        assert_eq!(t.dns, None, "literal loopback address");
        assert_eq!(t.reused, Some(row.path == "/slow-body"));
        assert_eq!(t.tcp.is_some(), row.path == "/slow-headers");
        assert_eq!(
            serde_json::to_value(t.upstream_version).unwrap(),
            "HTTP/1.1"
        );
        assert!((row.duration - t.receive..=row.duration).contains(&t.first_body.unwrap()));
        if row.path == "/slow-body" {
            assert!(row.duration - t.first_body.unwrap() >= 65);
        }
    }
    for redacted in [false, true] {
        let path = f._dir.path().join("phases.har");
        assert_eq!(f.service.proxy.export_har(&path, redacted).unwrap(), 2);
        let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let entries = doc["log"]["entries"].as_array().unwrap();
        for entry in entries {
            let parts = &entry["timings"];
            let total: i64 = ["blocked", "dns", "connect", "send", "wait", "receive"]
                .iter()
                .filter_map(|key| parts[*key].as_i64())
                .filter(|v| *v >= 0)
                .sum();
            assert_eq!(entry["time"], total);
            match entry["response"]["bodySize"].as_u64() {
                Some(3) => {
                    assert!(parts["connect"].is_number());
                    assert!(parts["wait"].as_i64().unwrap() >= 65, "{parts}");
                }
                Some(2) => {
                    assert!(parts.get("connect").is_none());
                    assert!(parts["receive"].as_i64().unwrap() >= 65, "{parts}");
                }
                size => panic!("unexpected response size {size:?}"),
            }
        }
        assert_eq!(
            entries
                .iter()
                .filter(|e| e["timings"]["connect"].is_number())
                .count(),
            1
        );
        if redacted {
            assert!(!doc.to_string().contains("/slow-"));
        }
    }
}

#[tokio::test]
async fn edit_all_gzip_members_or_forward_the_original_encoded_bytes() {
    let f = Fixture::new().await;
    let client = f.client();
    for corrupt in [false, true] {
        let mut wire = gzip(b"old first, ");
        wire.extend(gzip(b"old second"));
        if corrupt {
            // Even when decoding produced text, a bad trailer invalidates the edit.
            *wire.last_mut().unwrap() ^= 1;
        }
        let backend = serve_gzip(&f, &wire);
        let consumer = async {
            let response = client.get(f.url("/edit")).send().await.unwrap();
            assert_eq!(response.status(), 200);
            if corrupt {
                assert_eq!(response.headers()["content-encoding"], "gzip");
                assert_eq!(response.bytes().await.unwrap(), wire);
            } else {
                assert!(!response.headers().contains_key("content-encoding"));
                assert_eq!(response.bytes().await.unwrap(), "new first, new second");
            }
        };
        timeout(LIMIT, async { tokio::join!(backend, consumer) })
            .await
            .unwrap();
    }
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn oversized_decoded_body_preserves_gzip_bytes_including_tail() {
    let f = Fixture::new().await;
    // The first match is in the preview. The last one is beyond even 32 MiB.
    // Generate exactly 33 MiB without holding a decoded copy in this test.
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    let block = [b'.'; 16 * 1024];
    encoder.write_all(b"old").unwrap();
    for _ in 0..(33 << 20) / block.len() - 1 {
        encoder.write_all(&block).unwrap();
    }
    encoder.write_all(&block[6..]).unwrap();
    encoder.write_all(b"old").unwrap();
    let wire = encoder.finish().unwrap();
    let consumer = async {
        let mut response = f.client().get(f.url("/edit")).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-encoding"], "gzip");
        let mut remaining = wire.as_slice();
        while let Some(chunk) = response.chunk().await.unwrap() {
            remaining = remaining
                .strip_prefix(chunk.as_ref())
                .expect("encoded body changed");
        }
        assert!(
            remaining.is_empty(),
            "lost {} compressed bytes",
            remaining.len()
        );
    };
    timeout(LIMIT, async {
        tokio::join!(serve_gzip(&f, &wire), consumer)
    })
    .await
    .unwrap();
    let summary = &f.service.proxy.get_captures()[0];
    let saved = f.service.proxy.get_detail(&summary.id).unwrap();
    assert_eq!(saved.response_size, wire.len());
    assert!(saved.response_body_truncated);
    assert!(saved.response_body_decoded);
    assert_eq!(json!(saved.rule_trace)["response"]["body"], "skipped");
    let (_, bytes) = f
        .service
        .proxy
        .store
        .read_body_bytes(&summary.id, true, 0, 1)
        .unwrap();
    assert_eq!(bytes, 32 << 20);
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn sse_measures_received_events_across_progress_and_completion() {
    let f = Fixture::new().await;
    let first = ": ping\r\ndata:\r\n\r\ndata: ";
    let end = "你好\r\n\r\n";
    let (resume, ready) = oneshot::channel();
    let backend = async {
        let (mut origin, _) = f.accept().await;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nContent-Length: {}\r\n\r\n",
            first.len() + end.len()
        );
        origin.write_all(head.as_bytes()).await.unwrap();
        origin.write_all(first.as_bytes()).await.unwrap();
        origin.write_all(&end.as_bytes()[..1]).await.unwrap();
        ready.await.unwrap();
        origin.write_all(&end.as_bytes()[1..]).await.unwrap();
    };
    let consumer = async {
        let mut response = f.client().get(f.url("/stream")).send().await.unwrap();
        let mut bytes = Vec::new();
        while bytes.len() <= first.len() {
            bytes.extend_from_slice(&response.chunk().await.unwrap().unwrap());
        }
        let id = loop {
            if let [entry] = f.service.proxy.get_captures().as_slice()
                && entry.response_size == first.len() + 1
            {
                assert!(entry.streaming);
                break entry.id.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let prefix = f
            .service
            .proxy
            .store
            .get_part_chunk(&id, "resp-body", 0, 0, 1024)
            .unwrap();
        assert_eq!(prefix.data, first);
        assert_eq!(prefix.total, first.len() as i64);
        assert!(prefix.eof && prefix.byte_offset == prefix.total);
        let store = &f.service.proxy.store;
        let (raw, total) = store.read_body_bytes(&id, true, 0, 1024).unwrap();
        assert_eq!(raw.len(), first.len() + 1);
        assert_eq!(raw, bytes);
        assert_eq!(total, bytes.len() as u64);
        let hex = store.get_part_chunk(&id, "resp-hex", 0, 0, 1024).unwrap();
        assert_eq!(hex.data, hex::encode(&bytes));
        assert!(hex.eof && hex.total == bytes.len() as i64);
        let live = prefix.sse_stats.unwrap();
        assert_eq!(live.heartbeat_count, 1);
        assert_eq!(live.event_count, 1);
        assert_eq!(live.first_data_ms, None);
        assert!(live.first_byte_ms.unwrap() >= live.headers_ms);
        assert!(live.first_event_ms >= live.first_byte_ms);
        let streaming = f.service.proxy.get_detail(&id).unwrap();
        assert_eq!(streaming.response_body, first);
        assert_eq!(streaming.response_body_hex, hex.data);
        let progress = streaming.timings.unwrap();
        assert_eq!(progress.first_body, live.first_byte_ms.map(|ms| ms as i64));
        assert_eq!(
            streaming.duration - progress.receive,
            live.headers_ms as i64
        );
        resume.send(()).unwrap();
        while let Some(chunk) = response.chunk().await.unwrap() {
            bytes.extend_from_slice(&chunk);
        }
        assert_eq!(bytes, format!("{first}{end}").as_bytes());
        // Content-Length lets the client finish as soon as the last frame is
        // forwarded. Wait for this session's final write within the test timeout.
        while f.service.proxy.get_summary(&id).unwrap().streaming {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let tail = f
            .service
            .proxy
            .store
            .get_part_chunk(&id, "resp-body", 0, prefix.byte_offset, 1024)
            .unwrap();
        assert_eq!(tail.data, end);
        assert!(tail.eof && tail.total == bytes.len() as i64);
        assert_eq!(store.read_body_bytes(&id, true, 0, 1024).unwrap().0, bytes);
        let detail = f.service.proxy.get_detail(&id).unwrap();
        assert!(!detail.streaming);
        assert!(detail.error.is_empty() && !detail.response_body_truncated);
        assert_eq!(detail.response_size, bytes.len());
        assert_eq!(tail.sse_stats, detail.sse_stats);
        let stats = detail.sse_stats.unwrap();
        let timing = detail.timings.unwrap();
        assert_eq!(timing.first_body, progress.first_body);
        assert_eq!(detail.duration - timing.receive, stats.headers_ms as i64);
        assert_eq!(stats.event_count, 2);
        assert_eq!(stats.first_event_ms, live.first_event_ms);
        assert_eq!(stats.first_data_ms, stats.last_event_ms);
        assert_eq!(stats.max_gap_event, Some(2));
        assert!(stats.max_gap_ms.unwrap() > 0);
    };
    timeout(LIMIT, async { tokio::join!(backend, consumer) })
        .await
        .unwrap();
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn idle_sse_publishes_first_event_and_stop_releases_both_connections() {
    let f = Fixture::new().await;
    let port = f.service.proxy.port();
    let client = f.client();
    const EVENT: &[u8] = b"data: first\n\n";
    let backend = async {
        let (mut origin, _) = f.accept().await;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
            EVENT.len()
        );
        origin.write_all(head.as_bytes()).await.unwrap();
        origin.write_all(EVENT).await.unwrap();
        origin.write_all(b"\r\n").await.unwrap();
        origin
    };
    let consumer = async {
        let mut response = client.get(f.url("/stream")).send().await.unwrap();
        let mut bytes = Vec::new();
        while bytes.len() < EVENT.len() {
            bytes.extend_from_slice(&response.chunk().await.unwrap().expect("missing event"));
        }
        assert_eq!(bytes, EVENT);
        response
    };
    let (mut origin, mut response) = timeout(LIMIT, async { tokio::join!(backend, consumer) })
        .await
        .unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let summaries = f.service.proxy.get_captures();
            if let [entry] = summaries.as_slice()
                && entry.response_size > 0
            {
                assert_eq!(entry.protocol, "SSE");
                assert!(entry.streaming);
                assert_eq!(entry.response_size, EVENT.len());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("idle SSE progress required a second event");
    assert_eq!(
        origin.get_ref().try_read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    // Hold both endpoints open. Only the stop operation may end the stream.
    timeout(LIMIT, f.service.dispatch("StopCapture", &[]))
        .await
        .unwrap()
        .unwrap();
    let final_entries = f.service.proxy.get_captures();
    assert_eq!(final_entries.len(), 1);
    assert!(!final_entries[0].streaming);
    assert_eq!(final_entries[0].response_size, EVENT.len());
    let ended = f.service.proxy.get_detail(&final_entries[0].id).unwrap();
    assert_eq!(ended.sse_stats.unwrap().event_count, 1);
    assert!(!ended.error.is_empty());
    let read = timeout(Duration::from_secs(2), origin.read(&mut [0]))
        .await
        .expect("origin remained connected");
    match read {
        Ok(0) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset
            ) => {}
        other => panic!("unexpected read after stop: {other:?}"),
    }
    let rest = timeout(Duration::from_secs(2), response.chunk())
        .await
        .expect("client remained connected");
    assert!(!matches!(rest, Ok(Some(_))), "extra data after stop");
    f.service
        .proxy
        .start("127.0.0.1", port, false, true)
        .await
        .unwrap();
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn disabled_rule_does_not_block_or_report_phantom_measurements() {
    let f = Fixture::new().await;
    f.service
        .proxy
        .save_settings(SniffSettings {
            rules_enabled: false,
            rules: vec![Rule {
                enabled: true,
                match_expr: "/disabled".into(),
                action: "block".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
    let backend = async {
        let (mut origin, _) = f.accept().await;
        origin
            .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
    };
    let consumer = f.client().get(f.url("/disabled")).send();
    let (_, response) = timeout(LIMIT, async { tokio::join!(backend, consumer) })
        .await
        .unwrap();
    assert_eq!(response.unwrap().status(), 204);
    let row = f.service.proxy.get_captures().pop().unwrap();
    assert!(json!(row).get("ruleTrace").is_none());
    let detail = f.service.proxy.get_detail(&row.id).unwrap();
    assert_eq!(
        json!(detail.rule_trace),
        json!({"enabled":false,"ruleCount":1,"upgrade":false})
    );
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn local_rule_keeps_large_upload_size_and_bounded_body() {
    let f = Fixture::new().await;
    f.service
        .proxy
        .save_settings(SniffSettings {
            rules: vec![Rule {
                id: "local".into(),
                enabled: true,
                match_expr: "/mock".into(),
                action: "mapLocal".into(),
                body: "mocked".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
    let size = (1 << 20) + 2048;
    let response = f
        .client()
        .post(f.url("/mock"))
        .body(vec![b'x'; size])
        .send()
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), "mocked");
    let rows = f.service.proxy.get_captures();
    let detail = f.service.proxy.store.get_detail(&rows[0].id).unwrap();
    assert_eq!(detail.request_size, size);
    assert!(!detail.request_body_truncated);
    assert!(detail.request_body_lazy);
    let trace = &json!(detail)["ruleTrace"];
    assert_eq!(
        trace["request"]["rows"],
        json!([
            {"line":1, "action":"mapLocal", "result":"matched"}
        ])
    );
    assert!(trace["response"].is_null());
    assert!(!trace.to_string().contains("mock"));
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn edited_compressed_request_uses_decoded_body_and_new_length() {
    let f = Fixture::new().await;
    let backend = async {
        let (mut origin, headers) = f.accept().await;
        let headers = headers.to_lowercase();
        assert!(!headers.contains("content-encoding:"));
        assert!(headers.contains("content-length: 9\r\n"));
        let mut data = [0; 9];
        origin.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"new value");
        origin
            .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
    };
    let client = f.client();
    let consumer = client
        .post(f.url("/edit"))
        .header("content-encoding", "gzip")
        .body(gzip(b"old value"))
        .send();
    let (_, resp) = timeout(LIMIT, async { tokio::join!(backend, consumer) })
        .await
        .unwrap();
    assert_eq!(resp.unwrap().status(), 204);
    let row = f.service.proxy.get_captures().pop().unwrap();
    let trace = &json!(f.service.proxy.store.get_detail(&row.id).unwrap())["ruleTrace"];
    assert_eq!(trace["request"]["body"], "changed");
    assert_eq!(trace["response"]["body"], "unchanged");
    assert!(trace["request"]["elapsedUs"].is_u64());
    assert!(trace["response"]["elapsedUs"].is_u64());
    f.service.proxy.stop_and_wait().await.unwrap();
}

#[tokio::test]
async fn host_header_override_reaches_origin_while_map_remote_updates_default_host() {
    let f = Fixture::new().await;
    let mapped_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mapped_addr = mapped_origin.local_addr().unwrap();
    f.service
        .proxy
        .save_settings(SniffSettings {
            rules: vec![
                Rule {
                    id: "vhost".into(),
                    enabled: true,
                    match_expr: "/vhost".into(),
                    action: "rewrite".into(),
                    edits: vec![RuleEdit {
                        target: "requestHeader".into(),
                        op: "set".into(),
                        name: "Host".into(),
                        value: "virtual.example.invalid".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                Rule {
                    id: "remap".into(),
                    enabled: true,
                    match_expr: "/remap".into(),
                    action: "mapRemote".into(),
                    target: format!("http://{mapped_addr}/remapped"),
                    ..Default::default()
                },
            ],
            ..Default::default()
        })
        .unwrap();

    // 1. Explicit Host rewrite rule sends the overridden Host on the wire.
    let backend_vhost = async {
        let (mut conn, headers) = f.accept().await;
        assert!(
            headers.contains("\r\nhost: virtual.example.invalid\r\n"),
            "{headers}"
        );
        conn.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
    };
    let (_, resp1) = timeout(LIMIT, async {
        tokio::join!(backend_vhost, f.client().get(f.url("/vhost")).send())
    })
    .await
    .unwrap();
    assert_eq!(resp1.unwrap().status(), 204);

    // 2. mapRemote without Host override updates Host on the wire and in captured headers.
    let backend_remap = async {
        let mut conn = BufReader::new(mapped_origin.accept().await.unwrap().0);
        let headers = read_head(&mut conn).await;
        assert!(
            headers.contains(&format!("\r\nhost: {mapped_addr}\r\n")),
            "{headers}"
        );
        conn.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
    };
    let (_, resp2) = timeout(LIMIT, async {
        tokio::join!(backend_remap, f.client().get(f.url("/remap")).send())
    })
    .await
    .unwrap();
    assert_eq!(resp2.unwrap().status(), 204);

    let captures = f.service.proxy.get_captures();
    let d1 = f.service.proxy.get_detail(&captures[0].id).unwrap();
    let d2 = f.service.proxy.get_detail(&captures[1].id).unwrap();
    assert_eq!(d1.headers["Host"], "virtual.example.invalid");
    assert_eq!(d2.headers["Host"], mapped_addr.to_string());
    f.service.proxy.stop_and_wait().await.unwrap();
}
