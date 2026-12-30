//! Real HTTP on loopback. Both sides gate their last write on the peer having
//! received the first, so a buffering implementation fails by timeout.
use flate2::{Compression, write::GzEncoder};
use mercury_capture::CaptureService;
use mercury_capture::rules::{Rule, RuleEdit};
use mercury_capture::settings::SniffSettings;
use mercury_core::Context;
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
    f.service.proxy.stop_and_wait().await.unwrap();
}
