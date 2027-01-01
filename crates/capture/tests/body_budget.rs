//! Real loopback transfers sharing a single, isolated proxy's capture budget.
use bytes::Bytes;
use flate2::{Compression, write::GzEncoder};
use futures_util::stream;
use http_body_util::StreamBody;
use hyper::body::Frame;
use mercury_capture::CaptureService;
use mercury_core::Context;
use std::io::Write;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

async fn respond(
    listener: &TcpListener,
    expected: &[u8],
    chunked: bool,
    reply: &[u8],
) -> TcpStream {
    let mut origin = BufReader::new(listener.accept().await.unwrap().0);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(origin.read_line(&mut headers).await.unwrap() > 0);
    }
    assert_eq!(
        headers
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked"),
        chunked
    );
    let mut upload = Vec::new();
    if chunked {
        loop {
            let mut line = String::new();
            origin.read_line(&mut line).await.unwrap();
            let n = usize::from_str_radix(line.trim(), 16).unwrap();
            let offset = upload.len();
            assert!(offset + n <= expected.len());
            upload.resize(offset + n, 0);
            origin.read_exact(&mut upload[offset..]).await.unwrap();
            let mut end = [0; 2];
            origin.read_exact(&mut end).await.unwrap();
            assert_eq!(&end, b"\r\n");
            if n == 0 {
                break;
            }
        }
    } else {
        upload.resize(expected.len(), 0);
        origin.read_exact(&mut upload).await.unwrap();
    }
    assert_eq!(upload, expected);
    origin.write_all(reply).await.unwrap();
    origin.into_inner()
}

#[tokio::test]
async fn idle_streams_do_not_starve_a_small_transfer() {
    exercise_streams("", false).await;
}

#[tokio::test]
async fn completed_encoded_uploads_do_not_hold_their_full_allowance_during_sse() {
    exercise_streams("request", false).await;
}

#[tokio::test]
async fn chunked_gzip_uploads_keep_wire_size_and_decoded_body_during_sse() {
    exercise_streams(&"request!".repeat(1024), true).await;
}

async fn exercise_streams(plain: &str, chunked: bool) {
    const STREAMS: usize = 20;
    let upload = if plain.is_empty() {
        Vec::new()
    } else {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(plain.as_bytes()).unwrap();
        encoder.finish().unwrap()
    };
    let dir = tempfile::tempdir().unwrap();
    let service = CaptureService::isolated(Context::new(dir.path().to_owned()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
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
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).unwrap())
        .build()
        .unwrap();
    timeout(Duration::from_secs(15), async {
        let mut open = Vec::new();
        for i in 0..STREAMS {
            let url = format!("{base}/events/{i}");
            let request = if upload.is_empty() {
                client.get(url)
            } else {
                let body = if chunked {
                    let frames = upload.chunks(16)
                        .map(|b| Ok::<_, std::io::Error>(Frame::data(Bytes::copy_from_slice(b))))
                        .collect::<Vec<_>>();
                    reqwest::Body::wrap(StreamBody::new(stream::iter(frames)))
                } else {
                    reqwest::Body::from(upload.clone())
                };
                client.post(url).header("content-encoding", "gzip").body(body)
            };
            let (socket, response) = tokio::join!(
                respond(&listener, &upload, chunked, b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n9\r\ndata: x\n\n\r\n"),
                request.send()
            );
            let mut response = response.unwrap();
            let mut first_event = Vec::new();
            while first_event.len() < 9 {
                first_event.extend_from_slice(&response.chunk().await.unwrap().unwrap());
            }
            assert_eq!(first_event, b"data: x\n\n");
            open.push((socket, response));
        }
        let (_, response) = tokio::join!(
            respond(&listener, b"hi", false, b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"),
            client.post(format!("{base}/small")).body("hi").send()
        );
        assert_eq!(response.unwrap().bytes().await.unwrap(), "ok");
        // Keep both endpoints alive until the proxy has finalized the streams.
        service.proxy.stop_and_wait().await.unwrap();
        drop(open);
    }).await.expect("forwarding stalled while holding open idle streams");
    let rows = service.proxy.get_captures();
    assert_eq!(rows.len(), STREAMS + 1);
    let small = rows.iter().find(|row| row.path == "/small").unwrap();
    let detail = service.proxy.get_detail(&small.id).unwrap();
    assert_eq!(detail.request_body, "hi");
    assert_eq!(detail.response_body, "ok");
    assert!(!detail.request_body_truncated && !detail.response_body_truncated);
    assert_eq!(
        rows.iter().filter(|row| row.protocol == "SSE").count(),
        STREAMS
    );
    for row in rows.iter().filter(|row| row.protocol == "SSE") {
        assert!(!row.streaming);
        assert_eq!(row.response_size, 9);
        let detail = service.proxy.get_detail(&row.id).unwrap();
        if !upload.is_empty() {
            assert_eq!(detail.request_size, upload.len());
            assert_eq!(detail.request_body, plain);
            assert!(detail.request_body_decoded && !detail.request_body_truncated);
        }
        assert_eq!(detail.response_body, "data: x\n\n");
        assert!(detail.response_body_truncated);
    }
}
