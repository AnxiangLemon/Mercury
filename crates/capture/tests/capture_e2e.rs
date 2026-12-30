use mercury_capture::CaptureService;
use mercury_capture::nic::layertree::build_frame_layers;
use mercury_capture::nic::pcap_io::{PcapExportPacket, PcapStreamWriter, read_pcap_packets};
use mercury_capture::rules::{Rule, RuleEdit};
use mercury_capture::settings::SniffSettings;
use mercury_capture::storage::search::SearchQuery;
use mercury_core::Context;
use serde_json::json;
use std::collections::HashSet;
use std::net::TcpListener as StdTcpListener;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn free_port() -> u16 {
    StdTcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn capture_service_constructs_outside_tokio_runtime() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = Context::new(tmp.path().to_path_buf());
    let svc = CaptureService::isolated(ctx);
    assert!(!svc.proxy.is_running());
    svc.shutdown();
}

#[tokio::test]
async fn end_to_end_http_proxy_rules_search_har_and_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = Context::new(tmp.path().to_path_buf());
    let svc = CaptureService::isolated(ctx);

    // 1. Start a tiny echo HTTP backend
    let backend_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backend_port = backend_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = backend_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let body = if req_str.contains("x-injected: rust-mitm") {
                    r#"{"ok":true,"injected":true}"#
                } else {
                    r#"{"ok":true,"injected":false}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    // 2. Configure rewrite + mapLocal + block rules
    let settings = SniffSettings {
        rules: vec![
            Rule {
                id: "r1".into(),
                name: "Inject header".into(),
                enabled: true,
                method: "GET".into(),
                match_expr: "/echo".into(),
                action: "rewrite".into(),
                edits: vec![RuleEdit {
                    target: "requestHeader".into(),
                    op: "set".into(),
                    name: "X-Injected".into(),
                    value: "rust-mitm".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            Rule {
                id: "r2".into(),
                name: "Map local".into(),
                enabled: true,
                match_expr: "/mocked".into(),
                action: "mapLocal".into(),
                status: 201,
                content_type: "application/json".into(),
                body: r#"{"mock":42}"#.into(),
                ..Default::default()
            },
            Rule {
                id: "r3".into(),
                name: "Block secret".into(),
                enabled: true,
                match_expr: "/blocked".into(),
                action: "block".into(),
                status: 451,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    svc.proxy.save_settings(settings).unwrap();

    // 3. Start proxy in transparent=true mode so tests never mutate Windows system proxy
    let proxy_port = free_port();
    svc.proxy
        .start("127.0.0.1", proxy_port, false, true)
        .await
        .unwrap();

    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{proxy_port}")).unwrap())
        .build()
        .unwrap();

    // Test rewrite rule hitting real backend
    let resp1 = client
        .get(format!("http://127.0.0.1:{backend_port}/echo?token=abc123"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp1.status(), 200);
    let body1 = resp1.text().await.unwrap();
    assert!(body1.contains(r#""injected":true"#), "got: {body1}");

    // Test mapLocal short-circuit
    let resp2 = client
        .get(format!("http://127.0.0.1:{backend_port}/mocked"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), 201);
    assert_eq!(resp2.text().await.unwrap(), r#"{"mock":42}"#);

    // Test block short-circuit
    let resp3 = client
        .get(format!("http://127.0.0.1:{backend_port}/blocked"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp3.status(), 451);

    // Verify all 3 requests captured and persisted
    let captures = svc.proxy.get_captures();
    assert_eq!(captures.len(), 3);

    // Verify global search across response body & URL
    let hits = svc
        .proxy
        .search(&SearchQuery {
            query: "mock".into(),
            mode: "text".into(),
            case_sensitive: false,
            scopes: vec![],
            limit: 50,
            skip_headers: HashSet::new(),
        })
        .unwrap();
    assert_eq!(hits.hits.len(), 1);
    assert!(hits.hits[0].url.contains("/mocked"));

    // Verify HAR + Redacted HAR export
    let har_path = tmp.path().join("out.har");
    let red_path = tmp.path().join("redacted.har");
    assert_eq!(svc.proxy.export_har(&har_path, false).unwrap(), 3);
    assert_eq!(svc.proxy.export_har(&red_path, true).unwrap(), 3);
    let red_text = std::fs::read_to_string(&red_path).unwrap();
    assert!(!red_text.contains("abc123"));
    assert!(red_text.contains("host-1.example.invalid"));

    // Verify Mercury v3 snapshot export -> clear -> import roundtrip
    let snap_path = tmp.path().join("sessions.json");
    assert_eq!(
        svc.proxy
            .store
            .write_snapshot_to_file(&snap_path, None)
            .unwrap(),
        3
    );
    svc.proxy.clear_captures().unwrap();
    assert_eq!(svc.proxy.get_captures().len(), 0);
    let (imported, truncated) = svc.proxy.store.read_snapshot_from_file(&snap_path).unwrap();
    assert_eq!(imported, 3);
    assert!(!truncated);
    assert_eq!(svc.proxy.get_captures().len(), 3);

    svc.shutdown();
}

#[tokio::test]
async fn end_to_end_breakpoint_pause_edit_and_resume() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = Context::new(tmp.path().to_path_buf());
    let svc = CaptureService::isolated(ctx);

    let backend_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backend_port = backend_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = backend_listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = "original-body";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let settings = SniffSettings {
        rules: vec![Rule {
            id: "bp1".into(),
            name: "Pause response".into(),
            enabled: true,
            match_expr: "/bp-test".into(),
            action: "breakpoint".into(),
            on_response: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    svc.proxy.save_settings(settings).unwrap();

    let proxy_port = free_port();
    svc.proxy
        .start("127.0.0.1", proxy_port, false, true)
        .await
        .unwrap();

    let svc_resolver = svc.clone();
    tokio::spawn(async move {
        for _ in 0..40 {
            let paused = svc_resolver.proxy.list_breakpoints();
            if let Some(mut flow) = paused.into_iter().next() {
                assert_eq!(flow.phase, "response");
                assert_eq!(flow.body, "original-body");
                flow.status_code = 202;
                flow.body = "edited-by-breakpoint".into();
                svc_resolver
                    .proxy
                    .resolve_breakpoint(&flow.id.clone(), false, true, flow)
                    .unwrap();
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    });

    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{proxy_port}")).unwrap())
        .build()
        .unwrap();
    let resp = client
        .get(format!("http://127.0.0.1:{backend_port}/bp-test"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 202);
    assert_eq!(resp.text().await.unwrap(), "edited-by-breakpoint");
    svc.shutdown();
}

#[tokio::test]
async fn end_to_end_pcap_roundtrip_and_layer_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = Context::new(tmp.path().to_path_buf());
    let svc = CaptureService::isolated(ctx);

    // Synthetic Ethernet + IPv4 + TCP + HTTP GET packet
    let http_payload = b"GET /api/v1/ping HTTP/1.1\r\nHost: demo.local\r\n\r\n";
    let ip_total_len = (20 + 20 + http_payload.len()) as u16;
    let mut frame = Vec::new();
    // Ethernet header (14 bytes)
    frame.extend_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]); // dst mac
    frame.extend_from_slice(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x66]); // src mac
    frame.extend_from_slice(&0x0800u16.to_be_bytes()); // IPv4
    // IPv4 header (20 bytes)
    frame.push(0x45);
    frame.push(0x00);
    frame.extend_from_slice(&ip_total_len.to_be_bytes());
    frame.extend_from_slice(&[0x00, 0x01, 0x40, 0x00, 64, 6, 0x00, 0x00]); // ttl=64, proto=TCP(6)
    frame.extend_from_slice(&[10, 0, 0, 1]); // src ip
    frame.extend_from_slice(&[10, 0, 0, 2]); // dst ip
    // TCP header (20 bytes)
    frame.extend_from_slice(&54321u16.to_be_bytes()); // src port
    frame.extend_from_slice(&80u16.to_be_bytes()); // dst port
    frame.extend_from_slice(&1000u32.to_be_bytes()); // seq
    frame.extend_from_slice(&1u32.to_be_bytes()); // ack
    frame.push(0x50); // data offset = 20 bytes
    frame.push(0x18); // PSH + ACK
    frame.extend_from_slice(&65535u16.to_be_bytes());
    frame.extend_from_slice(&[0, 0, 0, 0]);
    frame.extend_from_slice(http_payload);

    let pcap_path = tmp.path().join("sample.pcap");
    let mut writer = PcapStreamWriter::create(&pcap_path, 1).unwrap();
    writer
        .write_packet(PcapExportPacket {
            link_type: 1,
            timestamp: chrono::Utc::now(),
            orig_len: frame.len(),
            data: &frame,
        })
        .unwrap();
    assert_eq!(writer.finish().unwrap(), 1);

    // Import into NicManager
    let msg = svc.nic.import_pcap(&pcap_path).unwrap();
    assert!(msg.contains("导入 1 个包"), "got: {msg}");
    let conns = svc.nic.get_connections();
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0].protocol, "TCP");
    assert!(conns[0].last_http.contains("GET /api/v1/ping"));

    let page = svc.nic.get_connection_packets(&conns[0].key, 0, 50);
    assert_eq!(page.total, 1);
    let tree = svc.nic.get_packet_layer_tree(&page.packets[0].id).unwrap();
    let protos: Vec<&str> = tree.layers.iter().map(|l| l.proto.as_str()).collect();
    assert_eq!(protos, vec!["Ethernet", "IPv4", "TCP", "HTTP"]);

    // Verify layer offsets match raw frame
    let direct_layers = build_frame_layers(&frame, Some(1));
    assert_eq!(direct_layers.len(), 4);
    assert_eq!(direct_layers[3].offset, 54);
    assert_eq!(direct_layers[3].length, http_payload.len());

    // Verify export back to pcap
    let exported = tmp.path().join("exported.pcap");
    assert_eq!(
        svc.nic.export_pcap(&exported, Some(&conns[0].key)).unwrap(),
        1
    );
    let mut read_count = 0usize;
    read_pcap_packets(&exported, |_, _, _, _| read_count += 1, |_, _| {}).unwrap();
    assert_eq!(read_count, 1);

    // Verify dispatch JSON status works cleanly
    let st = svc.dispatch("GetPacketStatus", &[]).await.unwrap();
    assert_eq!(st["count"], json!(1));
}

#[tokio::test]
async fn end_to_end_https_mitm_alpn_pool_and_direct_transparent_listener() {
    use mercury_capture::cert::CertManager;
    use mercury_capture::redir::filter::RedirectFilter;
    use rustls::RootCertStore;
    use rustls::pki_types::{CertificateDer, ServerName};
    use std::sync::Arc;
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    let tmp = tempfile::tempdir().unwrap();
    let ctx = Context::new(tmp.path().to_path_buf());
    let svc = CaptureService::isolated(ctx);

    // 1. Start a local TLS 1.3 HTTPS origin server using an isolated ephemeral CertManager
    let origin_ca_dir = tmp.path().join("origin_ca");
    let origin_cm = CertManager::open_in(origin_ca_dir).unwrap();
    let origin_tls_cfg = origin_cm
        .server_config_for_host("localhost", false)
        .unwrap();
    let origin_acceptor = TlsAcceptor::from(origin_tls_cfg);

    let origin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = origin_listener.accept().await {
            let acc = origin_acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acc.accept(tcp).await {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = tls.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        let body = r#"{"https_mitm":true}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nKeep-Alive: timeout=30\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        if tls.write_all(resp.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                }
            });
        }
    });

    // 2. Build a local MITM CA and verify that a strict rustls client trusting ONLY Mercury Rust Root CA
    //    completes TLS handshake against dynamically signed leaf certificates with zero warnings!
    let mitm_ca_dir = tmp.path().join("mitm_ca");
    let mitm_cm = CertManager::open_in(mitm_ca_dir).unwrap();
    assert!(!mitm_cm.ca_der_bytes().is_empty());

    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(mitm_cm.ca_der_bytes()))
        .expect("Mercury Rust Root CA valid X.509");
    let strict_client_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let strict_connector = TlsConnector::from(Arc::new(strict_client_cfg));

    let leaf_server_cfg = mitm_cm.server_config_for_host("localhost", true).unwrap();
    let leaf_acceptor = TlsAcceptor::from(leaf_server_cfg);
    let pair_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pair_addr = pair_listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let (sock, _) = pair_listener.accept().await.unwrap();
        let mut tls = leaf_acceptor.accept(sock).await.unwrap();
        tls.write_all(b"verified").await.unwrap();
    });
    let client_sock = tokio::net::TcpStream::connect(pair_addr).await.unwrap();
    let mut client_tls = strict_connector
        .connect(ServerName::try_from("localhost").unwrap(), client_sock)
        .await
        .expect("strict client must trust dynamically signed ECDSA leaf cert");
    let mut out = [0u8; 8];
    client_tls.read_exact(&mut out).await.unwrap();
    assert_eq!(&out, b"verified");
    server_task.await.unwrap();

    // 3. Verify direct transparent listener handles plain HTTP directly with zero CONNECT shim double-hop
    let plain_backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let plain_port = plain_backend.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = plain_backend.accept().await {
            let mut b = [0u8; 2048];
            let _ = s.read(&mut b).await;
            let body = "transparent-direct-ok";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = s.write_all(resp.as_bytes()).await;
        }
    });

    let proxy_port = free_port();
    let tport = free_port();
    svc.proxy
        .start("127.0.0.1", proxy_port, false, true)
        .await
        .unwrap();
    svc.redir
        .start(svc.proxy.clone(), tport, false, RedirectFilter::default())
        .await
        .unwrap();

    // Send raw HTTP request directly to transparent listener port (simulating WinDivert NAT delivery)
    let mut raw_conn = tokio::net::TcpStream::connect(format!("127.0.0.1:{tport}"))
        .await
        .unwrap();
    let raw_http = format!(
        "GET /direct-transparent HTTP/1.1\r\nHost: 127.0.0.1:{plain_port}\r\nConnection: close\r\n\r\n"
    );
    raw_conn.write_all(raw_http.as_bytes()).await.unwrap();
    let mut resp_bytes = Vec::new();
    raw_conn.read_to_end(&mut resp_bytes).await.unwrap();
    let resp_str = String::from_utf8_lossy(&resp_bytes);
    assert!(resp_str.contains("200 OK"), "got: {resp_str}");
    assert!(
        resp_str.contains("transparent-direct-ok"),
        "got: {resp_str}"
    );

    // CONNECT passthrough uses a private trust store, never changes the system root store.
    let http_client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{proxy_port}")).unwrap())
        .add_root_certificate(reqwest::Certificate::from_der(&origin_cm.ca_der_bytes()).unwrap())
        .build()
        .unwrap();
    for _ in 0..2 {
        let r = http_client
            .get(format!("https://localhost:{origin_port}/pooled"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
    }

    let captures = svc.proxy.get_captures();
    assert!(
        captures
            .iter()
            .any(|c| c.url.contains("/direct-transparent")),
        "transparent HTTP request must be recorded in CaptureStore"
    );

    svc.shutdown();
}
