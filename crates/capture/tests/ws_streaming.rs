//! Exercise the real HTTP upgrade, byte relay, batched writes and IPC without
//! changing the system proxy or contacting a remote host.
use mercury_capture::CaptureService;
use mercury_core::Context;
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

async fn read_header(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        assert!(bytes.len() < 16 * 1024);
        bytes.push(stream.read_u8().await.unwrap());
    }
    String::from_utf8(bytes).unwrap()
}

async fn upgraded(service: &CaptureService) -> (TcpStream, TcpStream) {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = origin.local_addr().unwrap();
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
    let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "GET http://{addr}/feed HTTP/1.1\r\nHost: {addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    client.write_all(request.as_bytes()).await.unwrap();
    let (mut server, _) = origin.accept().await.unwrap();
    assert!(
        read_header(&mut server)
            .await
            .starts_with("GET /feed HTTP/1.1")
    );
    server.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n").await.unwrap();
    assert!(read_header(&mut client).await.starts_with("HTTP/1.1 101"));
    (client, server)
}

async fn send(from: &mut TcpStream, to: &mut TcpStream, wire: &[u8]) {
    from.write_all(wire).await.unwrap();
    let mut received = vec![0; wire.len()];
    to.read_exact(&mut received).await.unwrap();
    assert_eq!(received, wire);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket_burst_keeps_wire_bytes_and_cursor_through_stop_and_reopen() {
    timeout(Duration::from_secs(12), async {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let service = CaptureService::isolated(ctx.clone());
        let (mut client, mut server) = upgraded(&service).await;
        let handshake = service.proxy.get_captures().pop().unwrap();
        assert_eq!(handshake.protocol, "WebSocket");
        let id = &handshake.id;
        // Fixed small frames let one TCP read carry more than a full batch.
        send(&mut server, &mut client, &[0x81, 1, b'x'].repeat(2_123)).await;
        // A masked binary upload and a final message in the opposite direction.
        send(
            &mut client,
            &mut server,
            &[0x82, 0x82, 1, 2, 3, 4, 1 ^ 0xde, 2 ^ 0xad],
        )
        .await;
        send(&mut server, &mut client, b"\x81\x03end").await;
        let live = service.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_eq!(live["activeConnections"], 1);
        assert_eq!(live["activeRequests"], 1);
        service.proxy.stop_and_wait().await.unwrap();
        let stopped = service.dispatch("GetCaptureMonitor", &[]).await.unwrap();
        assert_eq!(stopped["activeConnections"], 0);
        assert_eq!(stopped["activeRequests"], 0);
        assert_eq!(stopped["wsQueueDropped"], 0);
        assert_eq!(stopped["wsQueueBytes"], 0);
        let row = service.proxy.get_summary(id).unwrap();
        assert_eq!(
            (
                row.ws_message_count,
                row.ws_retained_count,
                row.ws_dropped_count
            ),
            (2125, 2000, 0)
        );
        assert_eq!((row.request_size, row.response_size), (2, 2126));
        assert!(row.revision - handshake.revision < 100);
        let changes = service
            .dispatch(
                "GetCaptureChanges",
                &[json!(handshake.revision), json!(512)],
            )
            .await
            .unwrap();
        assert_eq!(changes["items"].as_array().unwrap().len(), 1);
        assert_eq!(changes["items"][0]["wsMessageCount"], 2125);
        let detail = service
            .dispatch("GetCaptureDetail", &[json!(id), json!(false)])
            .await
            .unwrap();
        assert!(detail.get("wsMessages").is_none());
        let stale = service
            .dispatch("GetCaptureWsPage", &[json!(id), json!(1), json!(2)])
            .await
            .unwrap();
        assert_eq!(stale["reset"], true);
        assert_eq!(stale["firstIndex"], 126);
        assert_eq!(stale["lastIndex"], 2125);
        assert_eq!(stale["frames"][0]["index"], 126);
        assert_eq!(stale["hasMore"], true);
        let tail = service
            .dispatch("GetCaptureWsPage", &[json!(id), json!(2123), json!(128)])
            .await
            .unwrap();
        assert_eq!(tail["frames"][0]["fromClient"], true);
        assert_eq!(tail["frames"][0]["contentHex"], "dead");
        assert_eq!(tail["frames"][1]["text"], "end");
        assert_eq!(tail["hasMore"], false);
        drop(service);
        let reopened = CaptureService::isolated(ctx);
        let saved = reopened.proxy.get_detail(id).unwrap();
        assert_eq!(saved.ws_messages.len(), 2000);
        assert_eq!(saved.ws_message_count, 2125);
        assert_eq!(saved.ws_messages[1998].content_hex, "dead");
        assert_eq!(saved.ws_messages.back().unwrap().text, "end");
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn synchronous_desktop_shutdown_flushes_the_last_partial_batch() {
    timeout(Duration::from_secs(10), async {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let service = CaptureService::isolated(ctx.clone());
        let (mut client, mut server) = upgraded(&service).await;
        send(&mut server, &mut client, b"\x81\x04last").await;
        service.shutdown();
        let row = service.proxy.get_captures().pop().unwrap();
        assert_eq!(row.ws_retained_count, 1);
        drop(service);
        let reopened = CaptureService::isolated(ctx);
        assert_eq!(
            reopened.proxy.get_detail(&row.id).unwrap().ws_messages[0].text,
            "last"
        );
    })
    .await
    .unwrap();
}

fn deflate_msg(comp: &mut flate2::Compress, text: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; text.len() + 64];
    let before = comp.total_out();
    comp.compress(text, &mut out, flate2::FlushCompress::Sync)
        .unwrap();
    let len = (comp.total_out() - before) as usize;
    out.truncate(len);
    assert!(out.ends_with(&[0x00, 0x00, 0xff, 0xff]));
    out.truncate(out.len() - 4);
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permessage_deflate_decodes_sliding_window_messages_without_changing_the_wire() {
    timeout(Duration::from_secs(10), async {
        let dir = tempfile::tempdir().unwrap();
        let service = CaptureService::isolated(Context::new(dir.path().into()));
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = origin.local_addr().unwrap();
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
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!(
            "GET http://{addr}/deflate HTTP/1.1\r\nHost: {addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Extensions: permessage-deflate\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await.unwrap();
        let (mut server, _) = origin.accept().await.unwrap();
        assert!(
            read_header(&mut server)
                .await
                .contains("permessage-deflate")
        );
        server
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\nSec-WebSocket-Extensions: permessage-deflate\r\n\r\n",
            )
            .await
            .unwrap();
        assert!(
            read_header(&mut client)
                .await
                .contains("permessage-deflate")
        );

        // Two server messages sharing one LZ77 sliding window (context takeover).
        let mut s_comp = flate2::Compress::new(flate2::Compression::fast(), false);
        let msg1 = deflate_msg(&mut s_comp, b"{\"event\":\"greeting\",\"payload\":\"hellohello\"}");
        let msg2 = deflate_msg(&mut s_comp, b"{\"event\":\"greeting\",\"payload\":\"hellohello!\"}");
        let mut frame1 = vec![0xc1, msg1.len() as u8]; // FIN + RSV1 + Text
        frame1.extend_from_slice(&msg1);
        send(&mut server, &mut client, &frame1).await;

        // Second server message split across two fragments (RSV1 only on first fragment).
        let split = msg2.len() / 2;
        let mut frag_a = vec![0x41, split as u8]; // RSV1 + Text, FIN=0
        frag_a.extend_from_slice(&msg2[..split]);
        let mut frag_b = vec![0x80, (msg2.len() - split) as u8]; // FIN + Continuation
        frag_b.extend_from_slice(&msg2[split..]);
        send(&mut server, &mut client, &frag_a).await;
        send(&mut server, &mut client, &frag_b).await;

        // Masked client compressed message.
        let mut c_comp = flate2::Compress::new(flate2::Compression::fast(), false);
        let c_raw = deflate_msg(&mut c_comp, b"client-compressed-search-needle");
        let mask = [0x12, 0x34, 0x56, 0x78];
        let mut c_frame = vec![0xc1, 0x80 | (c_raw.len() as u8)];
        c_frame.extend_from_slice(&mask);
        c_frame.extend(
            c_raw
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ mask[i & 3]),
        );
        send(&mut client, &mut server, &c_frame).await;

        service.proxy.stop_and_wait().await.unwrap();
        let summary = service.proxy.get_captures().pop().unwrap();
        assert_eq!(summary.request_size, c_raw.len());
        assert_eq!(summary.response_size, msg1.len() + msg2.len());
        let detail = service.proxy.get_detail(&summary.id).unwrap();
        assert_eq!(detail.ws_messages.len(), 3);
        assert_eq!(
            detail.ws_messages[0].text,
            "{\"event\":\"greeting\",\"payload\":\"hellohello\"}"
        );
        assert!(!detail.ws_messages[0].binary && !detail.ws_messages[0].truncated);
        assert_eq!(
            detail.ws_messages[1].text,
            "{\"event\":\"greeting\",\"payload\":\"hellohello!\"}"
        );
        assert_eq!(
            detail.ws_messages[2].text,
            "client-compressed-search-needle"
        );

        let search = service
            .dispatch(
                "SearchSniffSessions",
                &[json!({"query": "search-needle", "scopes": ["ws"]})],
            )
            .await
            .unwrap();
        assert_eq!(search["hits"].as_array().unwrap().len(), 1);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transparent_shim_blocks_import_while_live_and_flushes_ws_on_desktop_shutdown() {
    timeout(Duration::from_secs(10), async {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().into());
        let service = CaptureService::isolated(ctx.clone());
        let snap_path = dir.path().join("empty.json");
        service
            .proxy
            .store
            .write_snapshot_to_file(&snap_path, None)
            .unwrap();

        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = origin.local_addr().unwrap();
        let shim_port = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        service
            .redir
            .start(
                service.proxy.clone(),
                shim_port,
                false,
                mercury_capture::redir::filter::RedirectFilter::default(),
            )
            .await
            .unwrap();

        // Import must refuse to run while transparent shim is active, even if main proxy listener is stopped.
        assert!(
            service
                .dispatch("ImportSniffSessionsPath", &[json!(snap_path)])
                .await
                .is_err()
        );

        let mut client = TcpStream::connect(("127.0.0.1", shim_port)).await.unwrap();
        let req = format!(
            "GET /ws HTTP/1.1\r\nHost: {addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await.unwrap();
        let (mut server, _) = origin.accept().await.unwrap();
        assert!(read_header(&mut server).await.starts_with("GET /ws HTTP/1.1"));
        server
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n",
            )
            .await
            .unwrap();
        assert!(read_header(&mut client).await.starts_with("HTTP/1.1 101"));
        send(&mut server, &mut client, b"\x81\x0btransparent").await;

        // Synchronous desktop window close must drain redir's session finalizers too.
        service.shutdown();
        let row = service.proxy.get_captures().pop().unwrap();
        assert_eq!(row.ws_retained_count, 1);
        drop(service);
        let reopened = CaptureService::isolated(ctx);
        assert_eq!(
            reopened.proxy.get_detail(&row.id).unwrap().ws_messages[0].text,
            "transparent"
        );
    })
    .await
    .unwrap();
}
